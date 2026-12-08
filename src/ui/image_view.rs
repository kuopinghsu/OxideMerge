//! Image compare view.

use crate::config::{Config, ImageBackground, ImageViewPrefs};
use crate::core::image_cmp::{self, ImageDiff};
use crate::i18n::{tr, trf};
use crate::ui::commands::Cmd;
use crate::ui::theme::Colors;
use crate::ui::widgets::{self, Icon, Outcome};
use egui::{
    pos2, vec2, Color32, ColorImage, FontId, Rect, Sense, Stroke, StrokeKind, TextureFilter,
    TextureHandle, TextureOptions, TextureWrapMode, Ui, Vec2,
};
use image::RgbaImage;
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ImgMode {
    SideBySide,
    Overlay,
    /// The first image left of a draggable divider, the last one right of it.
    Swipe,
    /// The first and last images in turn.
    Blink,
    Difference,
}

const BLINK_SECS: f64 = 0.6;
/// A block whose pixels are off by less than this in every channel is one the eye may not
/// tell apart in the two images: its mark blinks with them.
const FAINT: u8 = 24;
/// How strongly a pixel that differs is marked, and one of a block that differs faintly
/// while the blink view shows the last image.
const MARK: f32 = 0.4;
const FLASH: f32 = 0.65;
/// Room kept around an image fitted to its view, so its edges are not lost against the pane's.
const FIT_MARGIN: f32 = 16.0;
/// The most a fitted image is enlarged: enough for an icon to fill a pane.
const FIT_MAX: f32 = 16.0;
/// Side of one square of the checkerboard behind transparent pixels, in points.
const CHECKER_CELL: f32 = 8.0;
/// The tallest a region's thumbnail is drawn, and the most pixels one is made of.
const THUMB_H: f32 = 72.0;
const THUMB_PX: u32 = 160;
/// How many thumbnails are made in a frame at most, so a long list does not stall the view.
const THUMBS_PER_FRAME: usize = 6;
/// Pixels the images are drawn with: crisp when enlarged, smoothed (with mipmaps) when shrunk
/// so a fitted image does not shimmer. The comparison itself is always of the pixels.
const IMAGE_TEXTURE: TextureOptions = TextureOptions {
    magnification: TextureFilter::Nearest,
    minification: TextureFilter::Linear,
    wrap_mode: TextureWrapMode::ClampToEdge,
    mipmap_mode: Some(TextureFilter::Linear),
};

/// What a difference region is, from the first image to the last.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RegionKind {
    /// Shown in both, in other colors.
    Changed,
    /// Transparent or missing in the first image, shown in the last.
    Added,
    /// Shown in the first image, transparent or missing in the last.
    Removed,
}

impl RegionKind {
    fn label(self) -> &'static str {
        match self {
            RegionKind::Changed => tr("img.region_changed"),
            RegionKind::Added => tr("img.region_added"),
            RegionKind::Removed => tr("img.region_removed"),
        }
    }
}

struct RegionInfo {
    kind: RegionKind,
    /// The pixels inside the region's bounds that differ.
    pixels: u64,
}

pub struct ImageView {
    pub paths: Vec<PathBuf>,
    /// Shown instead of the file names in the pane headers.
    pub descriptions: Vec<Option<String>>,
    images: Vec<RgbaImage>,
    textures: Vec<Option<TextureHandle>>,
    diff_tex: Option<TextureHandle>,
    /// The pixels that differ, white on nothing, to be drawn over the images in the color of
    /// the marks: those of blocks that differ plainly, and those of blocks that differ
    /// faintly. `None` where there are no such pixels.
    mask_tex: [Option<TextureHandle>; 2],
    textures_dirty: bool,
    diff_dirty: bool,
    diff: ImageDiff,
    mode: ImgMode,
    /// How large the images are drawn. Only the display: the images are compared pixel for
    /// pixel whatever it is.
    zoom: f32,
    /// Where each side-by-side pane draws its image, from the pane's top left; the views with
    /// one pane use the first. All the same while the panes are linked.
    offsets: Vec<Vec2>,
    /// Asks the next frame to fit the images to the view.
    fit: bool,
    /// The images are fitted and stay so as the view changes size, until zoomed or moved.
    fitted: bool,
    /// The view size the images were last laid out for.
    last_view: Vec2,
    /// A zoom asked for by a button, made about the middle of the view by the next frame.
    zoom_to: Option<f32>,
    center: bool,
    /// Linked panes, the inspector, the region list and its thumbnails, and the background.
    prefs: ImageViewPrefs,
    /// The settings last taken from the configuration, to notice another view changing them.
    prefs_seen: ImageViewPrefs,
    /// Settings changed here, for the app to keep in the configuration.
    pub prefs_choice: Option<ImageViewPrefs>,
    /// The pane a drag began in.
    drag_pane: usize,
    checker_tex: Option<(TextureHandle, [Color32; 2])>,
    region_info: Vec<RegionInfo>,
    /// The thumbnails made so far, of the first and the last image, by region.
    thumbs: HashMap<usize, [Option<TextureHandle>; 2]>,
    /// The region the list last scrolled to.
    listed: Option<usize>,
    pub show_blocks: bool,
    overlay_alpha: f32,
    /// Divider position of the swipe mode, as a fraction of the view width.
    swipe: f32,
    threshold: u8,
    block: u32,
    cur: Option<usize>,
    pub modified: Vec<bool>,
    pub read_only: Vec<bool>,
    undo: Vec<(Vec<RgbaImage>, Vec<bool>)>,
    pub status: String,
    /// Set when difference navigation ran past the last (true) or first (false) difference,
    /// so the app can move on to the next or previous file of the folder compare.
    pub step_file: Option<bool>,
    /// The pixel under the pointer, which the status line tells the place and colors of.
    probe: Option<(u32, u32)>,
    id: egui::Id,
}

impl ImageView {
    pub fn load(paths: Vec<PathBuf>, cfg: &Config) -> anyhow::Result<Self> {
        let mut images = Vec::new();
        for p in &paths {
            let img = image::open(p).map_err(|e| anyhow::anyhow!("{}: {e}", p.display()))?;
            images.push(img.to_rgba8());
        }
        let refs: Vec<&RgbaImage> = images.iter().collect();
        let diff = image_cmp::compare(&refs, cfg.image_threshold, cfg.image_block);
        let region_info = region_info(&images, &diff);
        let n = paths.len();
        Ok(ImageView {
            paths,
            descriptions: vec![None; n],
            images,
            textures: vec![None; n],
            diff_tex: None,
            mask_tex: [None, None],
            textures_dirty: true,
            diff_dirty: true,
            diff,
            mode: ImgMode::SideBySide,
            swipe: 0.5,
            zoom: 1.0,
            offsets: vec![Vec2::ZERO; n.max(1)],
            fit: true,
            fitted: false,
            last_view: Vec2::ZERO,
            zoom_to: None,
            center: false,
            prefs: cfg.image_view,
            prefs_seen: cfg.image_view,
            prefs_choice: None,
            drag_pane: 0,
            checker_tex: None,
            region_info,
            thumbs: HashMap::new(),
            listed: None,
            show_blocks: false,
            overlay_alpha: 0.5,
            threshold: cfg.image_threshold,
            block: cfg.image_block.max(1),
            cur: None,
            modified: vec![false; n],
            read_only: vec![false; n],
            undo: Vec::new(),
            status: String::new(),
            id: egui::Id::unique(("imgview", std::time::Instant::now())),
            step_file: None,
            probe: None,
        })
    }

    pub fn n(&self) -> usize {
        self.images.len()
    }

    pub fn title(&self) -> String {
        self.paths
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let name = p
                    .file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if self.modified[i] {
                    format!("{name}*")
                } else {
                    name
                }
            })
            .collect::<Vec<_>>()
            .join(" ↔ ")
    }

    pub fn is_modified(&self) -> bool {
        self.modified.iter().any(|&m| m)
    }

    fn recompute(&mut self) {
        let refs: Vec<&RgbaImage> = self.images.iter().collect();
        self.diff = image_cmp::compare(&refs, self.threshold, self.block);
        self.region_info = region_info(&self.images, &self.diff);
        self.diff_dirty = true;
        if self.cur.is_some_and(|c| c >= self.diff.regions.len()) {
            self.cur = None;
        }
    }

    /// Selects the next difference; false when the last one is already selected.
    pub fn next_diff(&mut self) -> bool {
        let i = self.cur.map_or(0, |c| c + 1);
        if i >= self.diff.regions.len() {
            return false;
        }
        self.cur = Some(i);
        self.center_on_current();
        true
    }

    /// Selects the previous difference; false when the first one is already selected.
    pub fn prev_diff(&mut self) -> bool {
        let i = match self.cur {
            Some(0) => return false,
            Some(c) => c - 1,
            None => match self.diff.regions.len() {
                0 => return false,
                n => n - 1,
            },
        };
        self.cur = Some(i);
        self.center_on_current();
        true
    }

    pub fn first_diff(&mut self) {
        if !self.diff.regions.is_empty() {
            self.cur = Some(0);
            self.center_on_current();
        }
    }

    pub fn last_diff(&mut self) {
        if !self.diff.regions.is_empty() {
            self.cur = Some(self.diff.regions.len() - 1);
            self.center_on_current();
        }
    }

    fn center_on_current(&mut self) {
        self.center = true;
    }

    /// Moves the images by `d`: in every pane while they are linked, else in `pane` alone.
    fn pan(&mut self, pane: usize, d: Vec2, panes: usize) {
        if d == Vec2::ZERO {
            return;
        }
        self.fitted = false;
        if self.prefs.link_panes || panes == 1 {
            self.offsets.iter_mut().for_each(|o| *o += d);
        } else if let Some(o) = self.offsets.get_mut(pane) {
            *o += d;
        }
    }

    /// Zooms to `zoom`, keeping the place at `local` (from a pane's top left) where it is.
    fn zoom_about(&mut self, zoom: f32, local: Vec2) {
        let new = zoom.clamp(0.02, 64.0);
        let factor = new / self.zoom;
        for o in &mut self.offsets {
            *o = local - (local - *o) * factor;
        }
        self.zoom = new;
        self.fitted = false;
    }

    pub fn copy_current(&mut self, to_right: bool) {
        let Some(i) = self.cur else { return };
        let n = self.n();
        let (from, to) = match (n, to_right) {
            (2, true) => (0, 1),
            (2, false) => (1, 0),
            (_, true) => (0, 1),
            (_, false) => (2, 1),
        };
        if self.read_only[to] {
            self.status = tr("msg.readonly").into();
            return;
        }
        let [x, y, w, h] = self.diff.regions[i];
        self.undo.push((self.images.clone(), self.modified.clone()));
        let (src, dst) = if from < to {
            let (a, b) = self.images.split_at_mut(to);
            (&a[from], &mut b[0])
        } else {
            let (a, b) = self.images.split_at_mut(from);
            (&b[0], &mut a[to])
        };
        for yy in y..y + h {
            for xx in x..x + w {
                if xx < src.width() && yy < src.height() && xx < dst.width() && yy < dst.height() {
                    dst.put_pixel(xx, yy, *src.get_pixel(xx, yy));
                }
            }
        }
        self.modified[to] = true;
        self.textures_dirty = true;
        self.recompute();
    }

    pub fn undo(&mut self) {
        if let Some((imgs, m)) = self.undo.pop() {
            self.images = imgs;
            self.modified = m;
            self.textures_dirty = true;
            self.recompute();
        }
    }

    pub fn save(&mut self) -> anyhow::Result<()> {
        let mut saved = Vec::new();
        for i in 0..self.n() {
            if self.modified[i] {
                anyhow::ensure!(!self.read_only[i], "{}", tr("msg.readonly"));
                let format = image::ImageFormat::from_path(&self.paths[i])?;
                let mut bytes = std::io::Cursor::new(Vec::new());
                self.images[i].write_to(&mut bytes, format)?;
                let warning = crate::core::fsutil::write_atomic(&self.paths[i], bytes.get_ref())?;
                // Undo snapshots must describe dirtiness relative to this save, not the
                // disk contents that existed when the snapshot was taken.
                for (images, modified) in &mut self.undo {
                    modified[i] = images[i] != self.images[i];
                }
                self.modified[i] = false;
                saved.push(crate::core::fsutil::saved_status(
                    self.paths[i].display().to_string(),
                    warning,
                ));
                self.status = saved.join(" · ");
            }
        }
        Ok(())
    }

    pub fn outcome(&self) -> Outcome {
        if self.diff.diff_pixels == 0 {
            Outcome::Identical
        } else {
            Outcome::Different
        }
    }

    pub fn status_line(&self) -> String {
        let total = (self.diff.width as u64 * self.diff.height as u64).max(1);
        let pct = self.diff.diff_pixels as f64 * 100.0 / total as f64;
        let mut s = if self.diff.diff_pixels == 0 {
            tr("msg.images_identical").to_string()
        } else {
            trf(
                "msg.image_diff",
                &[
                    ("pixels", self.diff.diff_pixels.to_string()),
                    ("pct", format!("{pct:.3}")),
                    ("regions", self.diff.regions.len().to_string()),
                ],
            )
        };
        if let Some(c) = self.cur {
            s.push_str(&format!(
                "  |  {}",
                trf(
                    "msg.diff_of",
                    &[
                        ("n", (c + 1).to_string()),
                        ("total", self.diff.regions.len().to_string())
                    ]
                )
            ));
        }
        s.push_str(&format!(
            "  |  {}: {:.0}%",
            tr("label.zoom"),
            self.zoom * 100.0
        ));
        if !self.status.is_empty() {
            s.push_str("  |  ");
            s.push_str(&self.status);
        }
        s
    }

    /// The status line for the status bar: with the pixel under the pointer, its place, its
    /// color in each image and the most these are apart in a channel. Not part of
    /// [`Self::status_line`], which is also what a run without a user reports and must not
    /// depend on where the pointer happens to be.
    pub fn status_bar_line(&self) -> String {
        let mut s = self.status_line();
        let Some((x, y)) = self.probe else {
            return s;
        };
        // The same place in every image: they are shown at one zoom and offset. These are the
        // colors of the images whatever the view draws there, a blend or the difference.
        let pixels = self.pixels_at(x, y);
        let colors: Vec<String> = pixels.iter().map(|p| pixel_text(*p)).collect();
        s.push_str(&format!("  |  X: {x}, Y: {y}  |  {}", colors.join("  ↔  ")));
        if let Some(apart) = pixels_apart(&pixels) {
            s.push_str(&format!("  |  Δ {apart}"));
        }
        s
    }

    /// The colors of every image at `(x, y)`; `None` where an image is smaller.
    fn pixels_at(&self, x: u32, y: u32) -> Vec<Option<[u8; 4]>> {
        self.images
            .iter()
            .map(|img| img.get_pixel_checked(x, y).map(|p| p.0))
            .collect()
    }

    fn ensure_textures(&mut self, ctx: &egui::Context) {
        if self.textures_dirty {
            self.textures_dirty = false;
            for (i, img) in self.images.iter().enumerate() {
                let ci = ColorImage::from_rgba_unmultiplied(
                    [img.width() as usize, img.height() as usize],
                    img.as_raw(),
                );
                self.textures[i] =
                    Some(ctx.load_texture(format!("{:?}img{i}", self.id), ci, IMAGE_TEXTURE));
            }
            self.thumbs.clear();
        }
        if !self.diff_dirty {
            return;
        }
        self.diff_dirty = false;
        let d = &self.diff.diff_image;
        let ci = ColorImage::from_rgba_unmultiplied(
            [d.width() as usize, d.height() as usize],
            d.as_raw(),
        );
        self.diff_tex = Some(ctx.load_texture(format!("{:?}diff", self.id), ci, IMAGE_TEXTURE));
        self.thumbs.clear();
        let (w, h) = (self.diff.width as usize, self.diff.height as usize);
        let (bs, bw) = (self.diff.block_size as usize, self.diff.blocks_x as usize);
        for (class, tex) in self.mask_tex.iter_mut().enumerate() {
            let mut any = false;
            let pixels: Vec<Color32> = (self.diff.mask.iter().enumerate())
                .map(|(i, &differs)| {
                    let block = (i / w / bs) * bw + (i % w) / bs;
                    if differs && is_faint(self.diff.strength[block]) == (class == 1) {
                        any = true;
                        Color32::WHITE
                    } else {
                        Color32::TRANSPARENT
                    }
                })
                .collect();
            *tex = any.then(|| {
                ctx.load_texture(
                    format!("{:?}mask{class}", self.id),
                    ColorImage::new([w, h], pixels),
                    IMAGE_TEXTURE,
                )
            });
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, cfg: &Config, c: &Colors) {
        // Settings another image compare changed since this one last looked.
        if cfg.image_view != self.prefs_seen {
            self.prefs_seen = cfg.image_view;
            self.set_prefs(cfg.image_view);
        }
        self.ensure_textures(ui.ctx());
        let mut recompute = false;
        widgets::toolbar(ui, |ui| {
            let pal = widgets::pal(ui);
            let compact = ui.available_width() < 1180.0;
            // Grouped as the text view's toolbar is; captioned only where there is room, as
            // the mode switch and the highlight settings already take much of the row.
            let roomy = ui.available_width() > 1500.0;
            let group_caption = |k: &'static str| roomy.then(|| tr(k));
            widgets::segmented(
                ui,
                &mut self.mode,
                &[
                    (ImgMode::SideBySide, tr("img.side_by_side")),
                    (ImgMode::Overlay, tr("img.overlay")),
                    (ImgMode::Swipe, tr("img.swipe")),
                    (ImgMode::Blink, tr("img.blink")),
                    (ImgMode::Difference, tr("img.difference")),
                ],
            );
            widgets::tool_group(ui, group_caption("menu.view"), |ui| {
                if widgets::icon_button(ui, Icon::ZoomOut, tr("cmd.zoom_out")).clicked() {
                    self.zoom_to = Some(self.zoom / 1.25);
                }
                // The zoom is only how large the images are drawn: say so, and at which size
                // they are compared, so a fitted view is not taken for a resampled compare.
                let zoom = format!("{:.0}%", self.zoom * 100.0);
                let zoom = if self.fitted && !compact {
                    format!("{} · {zoom}", tr("img.fit"))
                } else {
                    zoom
                };
                widgets::chip(ui, &zoom, pal.text, pal.control).on_hover_text(trf(
                    "img.native",
                    &[
                        ("w", self.diff.width.to_string()),
                        ("h", self.diff.height.to_string()),
                    ],
                ));
                if widgets::icon_button(ui, Icon::ZoomIn, tr("cmd.zoom_in")).clicked() {
                    self.zoom_to = Some(self.zoom * 1.25);
                }
                let mut fitted = self.fitted;
                let label = if compact { "" } else { tr("img.fit") };
                if widgets::toggle_icon_button(
                    ui,
                    &mut fitted,
                    Some(Icon::Fit),
                    label,
                    tr("img.fit"),
                )
                .clicked()
                {
                    self.fit = true;
                }
                if widgets::ghost_button(ui, "1:1").clicked() {
                    self.zoom_to = Some(1.0);
                }
            });
            widgets::toolbar_sep(ui);
            widgets::toggle_icon_button(
                ui,
                &mut self.show_blocks,
                Some(Icon::Table),
                if compact { "" } else { tr("img.show_blocks") },
                tr("img.show_blocks"),
            );
            if self.mode == ImgMode::Overlay {
                ui.add_space(6.0);
                ui.label(egui::RichText::new(tr("img.alpha")).color(pal.text_dim));
                ui.add(egui::Slider::new(&mut self.overlay_alpha, 0.0..=1.0).show_value(false));
            }
            let r = widgets::icon_button(ui, Icon::Settings, tr("img.advanced"));
            let shown = egui::Popup::from_toggle_button_response(&r)
                .id(self.id.with("advanced"))
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                .frame(widgets::pick_frame(ui))
                .show(|ui| recompute |= self.advanced_ui(ui));
            widgets::chip_open(ui, &r, shown.is_some());
            widgets::tool_group(ui, group_caption("toolbar.differences"), |ui| {
                if widgets::icon_button_hint(
                    ui,
                    Icon::Prev,
                    &Cmd::PrevDiff.tip(),
                    tr("tip.nav_diff"),
                )
                .clicked()
                    && !self.prev_diff()
                {
                    self.step_file = Some(false);
                }
                if widgets::icon_button_hint(
                    ui,
                    Icon::Next,
                    &Cmd::NextDiff.tip(),
                    tr("tip.nav_diff"),
                )
                .clicked()
                    && !self.next_diff()
                {
                    self.step_file = Some(true);
                }
            });
            widgets::tool_group(ui, group_caption("toolbar.copy"), |ui| {
                if widgets::icon_button(ui, Icon::CopyRight, &Cmd::CopyRight.tip()).clicked() {
                    self.copy_current(true);
                }
                if widgets::icon_button(ui, Icon::CopyLeft, &Cmd::CopyLeft.tip()).clicked() {
                    self.copy_current(false);
                }
            });
            widgets::tool_group(ui, group_caption("menu.edit"), |ui| {
                if widgets::icon_button_enabled(
                    ui,
                    !self.undo.is_empty(),
                    Icon::Undo,
                    &Cmd::Undo.tip(),
                )
                .clicked()
                {
                    self.undo();
                }
            });
        });
        if self.outcome() == Outcome::Identical {
            let color = widgets::pal(ui).success;
            widgets::info_bar(ui, Icon::Check, tr("msg.images_identical"), color);
        }
        if recompute {
            self.recompute();
        }

        let avail = ui.available_rect_before_wrap();
        // The list of regions takes the bottom of the view, when there are regions.
        let header_h = 36.0;
        // The list gives way to the images in a short view: first its thumbnails, then all of it.
        let (list_h, list_thumbs) = region_list_fit(
            self.prefs.regions && !self.diff.regions.is_empty(),
            self.prefs.thumbnails,
            avail.height() - header_h,
        );
        let canvas = Rect::from_min_max(avail.min, pos2(avail.right(), avail.bottom() - list_h));
        let panes = if self.mode == ImgMode::SideBySide {
            self.n()
        } else {
            1
        };
        if self.offsets.len() < panes {
            self.offsets.resize(panes, self.offsets[0]);
        }
        let pane_w = canvas.width() / panes as f32;
        let img_size = vec2(self.diff.width as f32, self.diff.height as f32);
        let view_size = vec2(pane_w - 4.0, canvas.height() - header_h).max(Vec2::splat(1.0));
        // Fitted images follow the view as it changes size: the window, the list below, or
        // the number of panes.
        if self.fit || (self.fitted && view_size != self.last_view) {
            self.zoom = fit_zoom(view_size, img_size);
            let offset = ((view_size - img_size * self.zoom) / 2.0).round();
            self.offsets.iter_mut().for_each(|o| *o = offset);
            self.fit = false;
            self.fitted = true;
        }
        self.last_view = view_size;
        if let Some(zoom) = self.zoom_to.take() {
            self.zoom_about(zoom, view_size / 2.0);
        }
        if self.center {
            self.center = false;
            if let Some(i) = self.cur {
                let [x, y, w, h] = self.diff.regions[i];
                // Moved only when the region is not in full view already, so a fitted view
                // stays fitted while stepping through regions it shows.
                let shown = Rect::from_min_size(Vec2::ZERO.to_pos2(), view_size).shrink(4.0);
                let visible = self.offsets.iter().all(|o| {
                    let at = o.to_pos2() + vec2(x as f32, y as f32) * self.zoom;
                    shown.contains_rect(Rect::from_min_size(
                        at,
                        vec2(w as f32, h as f32) * self.zoom,
                    ))
                });
                if !visible {
                    let center = vec2(x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0);
                    let offset = view_size / 2.0 - center * self.zoom;
                    self.offsets.iter_mut().for_each(|o| *o = offset);
                    self.fitted = false;
                }
            }
        }

        // The pane a place across the view is in, and where a pane shows its image.
        let pane_at =
            |x: f32| (((x - canvas.left()) / pane_w).floor().max(0.0) as usize).min(panes - 1);
        let view_of = |pane: usize| {
            Rect::from_min_size(
                pos2(
                    canvas.left() + pane as f32 * pane_w + 2.0,
                    canvas.top() + header_h,
                ),
                view_size,
            )
        };
        let all_rect = Rect::from_min_max(pos2(canvas.left(), canvas.top() + header_h), canvas.max);
        let resp = ui.interact(all_rect, self.id.with("drag"), Sense::click_and_drag());
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Image, true, tr("help.image_compare"))
        });
        if resp.drag_started() {
            if let Some(pos) = resp.interact_pointer_pos() {
                self.drag_pane = pane_at(pos.x);
            }
        }
        if resp.dragged() {
            self.pan(self.drag_pane, resp.drag_delta(), panes);
        }
        if let Some(hover) = resp.hover_pos() {
            // Trackpads scroll in points and pan; mouse wheels scroll in lines and zoom.
            // Pinching and Ctrl/Cmd+scroll arrive as zoom_delta.
            let (factor, pan) = ui.input(|i| {
                let mut factor = i.zoom_delta();
                let mut pan = Vec2::ZERO;
                for e in &i.events {
                    let egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } = e
                    else {
                        continue;
                    };
                    if modifiers.command || modifiers.ctrl {
                        continue;
                    }
                    match unit {
                        egui::MouseWheelUnit::Point => pan += *delta,
                        _ if modifiers.shift => pan.x += delta.y * 40.0,
                        _ => factor *= 1.1_f32.powf(delta.y),
                    }
                }
                (factor, pan)
            });
            let pane = pane_at(hover.x);
            self.pan(pane, pan, panes);
            if factor != 1.0 {
                self.zoom_about(self.zoom * factor, hover - view_of(pane).min);
            }
        }
        let offset_of = |offsets: &[Vec2], pane: usize| offsets[pane.min(offsets.len() - 1)];

        // The pixel under the pointer, for the status bar and the inspector: none while the
        // images are dragged about, nor under the handle of the swipe view, which is not a
        // place in an image.
        let probe = resp
            .hover_pos()
            .filter(|_| !resp.dragged())
            .and_then(|hover| {
                let pane = pane_at(hover.x);
                let view = view_of(pane);
                let handle = view.left() + view.width() * self.swipe;
                if self.mode == ImgMode::Swipe && (hover.x - handle).abs() <= 8.0 {
                    return None;
                }
                let at = (hover - view.min - offset_of(&self.offsets, pane)) / self.zoom;
                let inside = view.contains(hover)
                    && (0.0..img_size.x).contains(&at.x)
                    && (0.0..img_size.y).contains(&at.y);
                inside.then_some((at.x as u32, at.y as u32))
            });
        if probe != self.probe {
            self.probe = probe;
            // The status bar was drawn before this view. A pointer on the move draws the next
            // frame itself; this one is for the pixel it comes to rest on.
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }

        let dims: Vec<String> = self
            .images
            .iter()
            .map(|i| format!("{}×{}", i.width(), i.height()))
            .collect();
        let pal = widgets::pal(ui);
        let header_rect =
            Rect::from_min_max(canvas.min, pos2(canvas.right(), canvas.top() + header_h));
        ui.painter()
            .rect_filled(header_rect, 0.0, pal.frame_background);
        ui.painter().hline(
            header_rect.x_range(),
            header_rect.bottom() - 0.5,
            Stroke::new(1.0_f32, pal.border),
        );
        let checker = self.checker_texture(ui.ctx(), pal.transparency_checker);
        for p in 0..panes {
            let x0 = canvas.left() + p as f32 * pane_w;
            if p > 0 {
                ui.painter()
                    .vline(x0, canvas.y_range(), Stroke::new(1.0_f32, pal.border));
            }
            let header =
                Rect::from_min_size(pos2(x0 + 8.0, canvas.top()), vec2(pane_w - 16.0, header_h));
            let n = self.n();
            ui.scope_builder(egui::UiBuilder::new().max_rect(header), |ui| {
                ui.horizontal_centered(|ui| match self.mode {
                    ImgMode::SideBySide => {
                        widgets::side_chip(ui, p, n);
                        let path = match self.descriptions.get(p) {
                            Some(Some(d)) => d.clone(),
                            _ => self.paths[p].display().to_string(),
                        };
                        let mut name = match self.descriptions.get(p) {
                            Some(Some(d)) => d.clone(),
                            _ => self.paths[p]
                                .file_name()
                                .map(|f| f.to_string_lossy().into_owned())
                                .unwrap_or_else(|| path.clone()),
                        };
                        if self.modified[p] {
                            name.push_str("  ●");
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            widgets::chip(ui, &dims[p], pal.text_dim, pal.control);
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(egui::RichText::new(name).font(
                                            crate::ui::theme::semibold(
                                                crate::ui::theme::size::control(),
                                            ),
                                        ))
                                        .truncate(),
                                    )
                                    .on_hover_text(path);
                                },
                            );
                        });
                    }
                    mode => {
                        let title = match mode {
                            ImgMode::Overlay => tr("img.overlay"),
                            ImgMode::Swipe => tr("img.swipe"),
                            ImgMode::Blink => tr("img.blink"),
                            _ => tr("img.difference"),
                        };
                        ui.label(
                            egui::RichText::new(title).font(crate::ui::theme::semibold(
                                crate::ui::theme::size::control(),
                            )),
                        );
                        widgets::chip(ui, &dims.join(" / "), pal.text_dim, pal.control);
                        if mode == ImgMode::Blink {
                            widgets::side_chip(ui, self.blink_side(ui), n);
                        }
                    }
                });
            });
            let view = view_of(p);
            let painter = ui.painter_at(view);
            painter.rect_filled(view, 0.0, c.missing_line);
            let origin = view.min + offset_of(&self.offsets, p);
            let whole = Rect::from_min_size(origin, img_size * self.zoom);
            // Behind the images, where they are transparent: the checkerboard moves with them.
            let backdrop = whole.intersect(view);
            if backdrop.is_positive() {
                match self.prefs.background {
                    ImageBackground::Checker => {
                        let unit = 2.0 * CHECKER_CELL;
                        let uv = Rect::from_min_max(
                            ((backdrop.min - origin) / unit).to_pos2(),
                            ((backdrop.max - origin) / unit).to_pos2(),
                        );
                        painter.image(checker, backdrop, uv, Color32::WHITE);
                    }
                    ImageBackground::Light => {
                        painter.rect_filled(backdrop, 0.0, Color32::WHITE);
                    }
                    ImageBackground::Dark => {
                        painter.rect_filled(backdrop, 0.0, Color32::from_gray(24));
                    }
                }
            }
            let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
            let draw = |tex: &Option<TextureHandle>, img_w: u32, img_h: u32, tint: Color32| {
                if let Some(t) = tex {
                    let r =
                        Rect::from_min_size(origin, vec2(img_w as f32, img_h as f32) * self.zoom);
                    painter.image(t.id(), r, uv, tint);
                }
            };
            match self.mode {
                ImgMode::SideBySide => draw(
                    &self.textures[p],
                    self.images[p].width(),
                    self.images[p].height(),
                    Color32::WHITE,
                ),
                ImgMode::Overlay => {
                    draw(
                        &self.textures[0],
                        self.images[0].width(),
                        self.images[0].height(),
                        Color32::WHITE,
                    );
                    let last = self.n() - 1;
                    let a = (self.overlay_alpha * 255.0) as u8;
                    draw(
                        &self.textures[last],
                        self.images[last].width(),
                        self.images[last].height(),
                        Color32::from_white_alpha(a),
                    );
                }
                ImgMode::Swipe => {
                    let last = self.n() - 1;
                    let split = view.left() + view.width() * self.swipe;
                    let handle = Rect::from_center_size(
                        pos2(split, view.center().y),
                        vec2(16.0, view.height()),
                    );
                    let h = ui
                        .interact(handle, self.id.with("swipe"), Sense::drag())
                        .on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
                    if let Some(pos) = h.interact_pointer_pos().filter(|_| h.dragged()) {
                        self.swipe = ((pos.x - view.left()) / view.width()).clamp(0.0, 1.0);
                    }
                    let split = view.left() + view.width() * self.swipe;
                    for (i, clip) in [
                        (0, Rect::from_min_max(view.min, pos2(split, view.bottom()))),
                        (last, Rect::from_min_max(pos2(split, view.top()), view.max)),
                    ] {
                        if let Some(t) = &self.textures[i] {
                            let size = vec2(
                                self.images[i].width() as f32,
                                self.images[i].height() as f32,
                            );
                            let r = Rect::from_min_size(origin, size * self.zoom);
                            painter
                                .with_clip_rect(clip)
                                .image(t.id(), r, uv, Color32::WHITE);
                        }
                    }
                    let stroke = if h.hovered() || h.dragged() {
                        Stroke::new(3.0_f32, c.ui.accent)
                    } else {
                        Stroke::new(2.0_f32, Color32::WHITE)
                    };
                    painter.vline(
                        split,
                        view.y_range(),
                        Stroke::new(4.0_f32, Color32::BLACK.gamma_multiply(0.35)),
                    );
                    painter.vline(split, view.y_range(), stroke);
                    painter.circle(
                        pos2(split, view.center().y),
                        9.0,
                        c.ui.accent,
                        Stroke::new(2.0_f32, Color32::WHITE),
                    );
                }
                ImgMode::Blink => {
                    let i = self.blink_side(ui);
                    draw(
                        &self.textures[i],
                        self.images[i].width(),
                        self.images[i].height(),
                        Color32::WHITE,
                    );
                    let t = ui.input(|i| i.time);
                    let left = BLINK_SECS - t % BLINK_SECS;
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs_f64(left));
                }
                ImgMode::Difference => draw(
                    &self.diff_tex,
                    self.diff.diff_image.width(),
                    self.diff.diff_image.height(),
                    Color32::WHITE,
                ),
            }
            // While the images blink, the marks of what differs faintly blink with them, on the
            // last image only and stronger: a pixel one shade off looks the same in both
            // images, and under a mark that stayed it could not be told to differ at all. What
            // differs plainly is seen to blink by itself, under the mark it always has.
            let blink = (self.mode == ImgMode::Blink).then(|| self.blink_side(ui) != 0);
            for (faint, strength) in block_marks(self.show_blocks, blink) {
                let tint = c.conflict_marker.gamma_multiply(strength);
                for (class, tex) in self.mask_tex.iter().enumerate() {
                    if let (Some(t), true) = (tex, faint.is_none_or(|f| f == (class == 1))) {
                        painter.image(t.id(), whole, uv, tint);
                    }
                }
            }
            // A dashed frame round each region that differs, in the theme's change color, and
            // a bolder one in its current-line color round the region selected. Only those in
            // view are drawn: an image can have thousands.
            let frame_of = |[x, y, w, h]: [u32; 4]| {
                Rect::from_min_size(
                    origin + vec2(x as f32, y as f32) * self.zoom,
                    vec2(w as f32, h as f32) * self.zoom,
                )
                .expand(3.0)
            };
            for (i, &region) in self.diff.regions.iter().enumerate() {
                let r = frame_of(region);
                if self.cur != Some(i) && r.intersects(view) {
                    paint_dashed_rect(&painter, r, Stroke::new(1.5_f32, c.change_marker));
                }
            }
            if let Some(i) = self.cur {
                let r = frame_of(self.diff.regions[i]);
                paint_dashed_rect(&painter, r, Stroke::new(2.5_f32, c.current_line));
            }
            // The pixel under the pointer, at the same place in every pane.
            if let Some((x, y)) = self.probe.filter(|_| self.prefs.inspector) {
                let px = Rect::from_min_size(
                    origin + vec2(x as f32, y as f32) * self.zoom,
                    Vec2::splat(self.zoom),
                );
                paint_crosshair(&painter, px, pal.accent);
            }
            if resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    if view.contains(pos) {
                        let px = (pos - origin) / self.zoom;
                        self.cur = self.diff.regions.iter().position(|[x, y, w, h]| {
                            px.x >= *x as f32
                                && px.y >= *y as f32
                                && px.x < (*x + *w) as f32
                                && px.y < (*y + *h) as f32
                        });
                    }
                }
            }
        }
        if let Some((x, y)) = self.probe.filter(|_| self.prefs.inspector) {
            let hover = resp.hover_pos().unwrap_or(canvas.center());
            self.paint_inspector(ui, all_rect, hover, x, y);
        }
        if list_h > 0.0 {
            let list = Rect::from_min_max(pos2(avail.left(), canvas.bottom()), avail.max);
            self.region_list(ui, list, list_thumbs, c);
        }
        ui.allocate_rect(avail, Sense::hover());
    }

    /// Takes on `prefs`; panes linked again line up with the first.
    fn set_prefs(&mut self, prefs: ImageViewPrefs) {
        if prefs.link_panes && !self.prefs.link_panes {
            let first = self.offsets[0];
            self.offsets.iter_mut().for_each(|o| *o = first);
        }
        self.prefs = prefs;
    }

    /// The contents of the advanced options popover; true when the comparison is to be redone.
    /// View settings changed there are handed to the app to keep, in [`Self::prefs_choice`].
    fn advanced_ui(&mut self, ui: &mut Ui) -> bool {
        let before = self.prefs;
        let recompute = self.advanced_contents(ui);
        if self.prefs != before {
            let changed = self.prefs;
            self.prefs = before;
            self.set_prefs(changed);
            self.prefs_seen = changed;
            self.prefs_choice = Some(changed);
        }
        recompute
    }

    fn advanced_contents(&mut self, ui: &mut Ui) -> bool {
        let pal = widgets::pal(ui);
        let mut recompute = false;
        let width = widgets::pick_width(
            ui,
            [
                tr("img.threshold"),
                tr("img.link_views"),
                tr("img.inspector"),
                tr("img.regions"),
                tr("img.thumbnails"),
            ],
            280.0,
            420.0,
        );
        widgets::pick_list(ui, width, |ui| {
            widgets::pick_caption(ui, tr("img.compare_options"));
            // Comparing every pixel is too slow to repeat on each frame of a drag.
            let settled = |r: egui::Response| (r.changed() && !r.dragged()) || r.drag_stopped();
            let field = [
                56.0 * crate::ui::theme::ui_scale().max(1.0),
                24.0 + crate::ui::theme::grow(),
            ];
            egui::Grid::new(self.id.with("advanced_grid"))
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.add_space(4.0);
                    ui.label(tr("img.threshold"));
                    let r = ui
                        .add_sized(
                            field,
                            egui::DragValue::new(&mut self.threshold).range(0..=255),
                        )
                        .on_hover_text(tr("img.threshold"));
                    recompute |= settled(r);
                    ui.end_row();
                    ui.add_space(4.0);
                    ui.label(tr("img.block_size"));
                    let r = ui
                        .add_sized(field, egui::DragValue::new(&mut self.block).range(1..=256))
                        .on_hover_text(tr("img.block_size"));
                    recompute |= settled(r);
                    ui.end_row();
                });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(tr("img.native_note"))
                            .size(crate::ui::theme::size::small())
                            .color(pal.text_dim),
                    )
                    .wrap(),
                );
            });
            ui.add_space(4.0);
            widgets::pick_sep(ui);
            widgets::pick_caption(ui, tr("menu.view"));
            if widgets::pick_switch(ui, self.prefs.link_panes, None, tr("img.link_views")).clicked()
            {
                self.prefs.link_panes = !self.prefs.link_panes;
            }
            if widgets::pick_switch(ui, self.prefs.inspector, None, tr("img.inspector")).clicked() {
                self.prefs.inspector = !self.prefs.inspector;
            }
            if widgets::pick_switch(ui, self.prefs.regions, None, tr("img.regions")).clicked() {
                self.prefs.regions = !self.prefs.regions;
            }
            if self.prefs.regions
                && widgets::pick_switch(ui, self.prefs.thumbnails, None, tr("img.thumbnails"))
                    .clicked()
            {
                self.prefs.thumbnails = !self.prefs.thumbnails;
            }
            widgets::pick_sep(ui);
            widgets::pick_caption(ui, tr("img.background"));
            for (b, key) in [
                (ImageBackground::Checker, "img.bg_checker"),
                (ImageBackground::Light, "img.bg_light"),
                (ImageBackground::Dark, "img.bg_dark"),
            ] {
                if widgets::pick_radio(ui, self.prefs.background == b, tr(key)).clicked() {
                    self.prefs.background = b;
                }
            }
        });
        recompute
    }

    /// The two-square texture the checkerboard repeats, made again when the theme's colors
    /// change.
    fn checker_texture(&mut self, ctx: &egui::Context, colors: [Color32; 2]) -> egui::TextureId {
        if self.checker_tex.as_ref().is_none_or(|(_, c)| *c != colors) {
            let [a, b] = colors;
            let tex = ctx.load_texture(
                format!("{:?}checker", self.id),
                ColorImage::new([2, 2], vec![a, b, b, a]),
                TextureOptions::NEAREST_REPEAT,
            );
            self.checker_tex = Some((tex, colors));
        }
        self.checker_tex
            .as_ref()
            .map(|(t, _)| t.id())
            .unwrap_or_default()
    }

    /// The place and colors of the pixel `(x, y)` in a card at a corner of `area`, the one
    /// away from the pointer at `hover`.
    fn paint_inspector(&self, ui: &Ui, area: Rect, hover: egui::Pos2, x: u32, y: u32) {
        let pal = widgets::pal(ui);
        let painter = ui.painter_at(area);
        let font = FontId::monospace(crate::ui::theme::size::small());
        let pixels = self.pixels_at(x, y);
        let n = self.n();
        let mut lines = vec![(
            None,
            None,
            painter.layout_no_wrap(format!("X {x}  Y {y}"), font.clone(), pal.text),
        )];
        for (i, p) in pixels.iter().enumerate() {
            let text = format!(
                "{}  {}",
                crate::core::report::side_name(i, n),
                pixel_text(*p)
            );
            lines.push((
                Some(widgets::side_color(ui, i, n)),
                Some(*p),
                painter.layout_no_wrap(text, font.clone(), pal.text),
            ));
        }
        if let Some(apart) = pixels_apart(&pixels) {
            let text = format!("Δ {apart}");
            lines.push((None, None, painter.layout_no_wrap(text, font, pal.text_dim)));
        }
        let swatch = 12.0;
        let row_h = lines
            .iter()
            .map(|(_, _, g)| g.size().y)
            .fold(swatch, f32::max)
            + 4.0;
        let text_w = lines.iter().map(|(_, _, g)| g.size().x).fold(0.0, f32::max);
        let size = vec2(
            text_w + swatch + 8.0 + 20.0,
            row_h * lines.len() as f32 + 12.0,
        );
        let margin = 10.0;
        let left = pos2(area.left() + margin, area.bottom() - margin - size.y);
        let right = pos2(area.right() - margin - size.x, left.y);
        let mut card = Rect::from_min_size(left, size);
        if card.expand(16.0).contains(hover) {
            card = Rect::from_min_size(right, size);
        }
        painter.rect(
            card,
            crate::ui::theme::radius::MD,
            pal.frame_background.gamma_multiply(0.94),
            Stroke::new(1.0_f32, pal.border),
            StrokeKind::Inside,
        );
        let mut y0 = card.top() + 6.0;
        for (side, pixel, galley) in lines {
            let mut x0 = card.left() + 10.0;
            if let Some(side) = side {
                let r =
                    Rect::from_min_size(pos2(x0, y0 + (row_h - swatch) / 2.0), Vec2::splat(swatch));
                match pixel.flatten() {
                    Some([r_, g, b, a]) => {
                        painter.rect_filled(r, 2.0, pal.transparency_checker[1]);
                        painter.rect_filled(r, 2.0, Color32::from_rgba_unmultiplied(r_, g, b, a));
                    }
                    None => {
                        painter.line_segment(
                            [r.left_bottom(), r.right_top()],
                            Stroke::new(1.0_f32, pal.text_dim),
                        );
                    }
                }
                painter.rect_stroke(r, 2.0, Stroke::new(1.5_f32, side), StrokeKind::Outside);
            }
            x0 += swatch + 8.0;
            let gy = y0 + (row_h - galley.size().y) / 2.0;
            painter.galley(pos2(x0, gy), galley, pal.text);
            y0 += row_h;
        }
    }

    /// The list of difference regions in `rect`: a card for each, clicking one goes to it.
    fn region_list(&mut self, ui: &mut Ui, rect: Rect, thumbs: bool, c: &Colors) {
        let pal = widgets::pal(ui);
        ui.painter().rect_filled(rect, 0.0, pal.frame_background);
        ui.painter().hline(
            rect.x_range(),
            rect.top() + 0.5,
            Stroke::new(1.0_f32, pal.border),
        );
        let inner = rect.shrink2(vec2(10.0, 6.0));
        let total = (self.diff.width as u64 * self.diff.height as u64).max(1);
        let pct = self.diff.diff_pixels as f64 * 100.0 / total as f64;
        let changed = trf("img.pct_changed", &[("pct", format!("{pct:.3}"))]);
        ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} ({})",
                        tr("img.regions"),
                        self.diff.regions.len()
                    ))
                    .font(crate::ui::theme::semibold(crate::ui::theme::size::control())),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(changed).color(pal.text_dim));
                });
            });
            ui.add_space(4.0);
            let card_w = if thumbs { 220.0 } else { 180.0 };
            let card_h = region_card_height(thumbs);
            let step = card_w + 8.0;
            let count = self.diff.regions.len();
            let scroll_to = (self.cur != self.listed).then_some(self.cur).flatten();
            self.listed = self.cur;
            let mut made = 0;
            egui::ScrollArea::horizontal()
                .id_salt(self.id.with("regions"))
                .auto_shrink([false, true])
                .show_viewport(ui, |ui, viewport| {
                    let (all, _) = ui.allocate_exact_size(
                        vec2(count as f32 * step - 8.0, card_h),
                        Sense::hover(),
                    );
                    let card_of = |i: usize| {
                        Rect::from_min_size(
                            pos2(all.left() + i as f32 * step, all.top()),
                            vec2(card_w, card_h),
                        )
                    };
                    if let Some(i) = scroll_to {
                        ui.scroll_to_rect(card_of(i), Some(egui::Align::Center));
                    }
                    let first = ((viewport.left() / step).floor().max(0.0) as usize).min(count);
                    let last = ((viewport.right() / step).ceil().max(0.0) as usize + 1).min(count);
                    for i in first..last {
                        let r = card_of(i);
                        let info = &self.region_info[i];
                        let [x, y, w, h] = self.diff.regions[i];
                        let title = format!("{:02} · {}", i + 1, info.kind.label());
                        let detail = format!("{w}×{h} @ {x}, {y} · {} px", info.pixels);
                        let selected = self.cur == Some(i);
                        let resp = ui.interact(r, self.id.with(("region", i)), Sense::click());
                        let name = format!("{title}, {detail}");
                        resp.widget_info(|| {
                            egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name)
                        });
                        let border = if selected {
                            Stroke::new(2.0_f32, c.current_line)
                        } else if resp.hovered() {
                            Stroke::new(1.0_f32, pal.accent)
                        } else {
                            Stroke::new(1.0_f32, pal.border)
                        };
                        let painter = ui.painter();
                        painter.rect(
                            r,
                            crate::ui::theme::radius::MD,
                            pal.control,
                            border,
                            StrokeKind::Inside,
                        );
                        let text = r.shrink2(vec2(10.0, 6.0));
                        painter.with_clip_rect(text).text(
                            text.left_top(),
                            egui::Align2::LEFT_TOP,
                            &title,
                            crate::ui::theme::semibold(crate::ui::theme::size::control()),
                            pal.text,
                        );
                        painter.with_clip_rect(text).text(
                            text.left_top() + vec2(0.0, 22.0),
                            egui::Align2::LEFT_TOP,
                            &detail,
                            FontId::proportional(crate::ui::theme::size::small()),
                            pal.text_dim,
                        );
                        if thumbs {
                            let area = Rect::from_min_max(
                                pos2(text.left(), text.bottom() - THUMB_H),
                                text.max,
                            );
                            self.paint_thumbs(ui, area, i, &mut made);
                        }
                        if resp.clicked() {
                            self.cur = Some(i);
                            self.listed = self.cur;
                            self.center_on_current();
                        }
                    }
                });
        });
    }

    /// The thumbnails of region `i` in the first and the last image, side by side in `area`,
    /// made when first shown: `made` counts those made this frame.
    fn paint_thumbs(&mut self, ui: &Ui, area: Rect, i: usize, made: &mut usize) {
        if !self.thumbs.contains_key(&i) {
            if *made >= THUMBS_PER_FRAME {
                ui.ctx().request_repaint();
                return;
            }
            *made += 1;
            let region = self.diff.regions[i];
            let last = self.n() - 1;
            let pair = [0, last].map(|side| {
                thumbnail(&self.images[side], region).map(|ci| {
                    ui.ctx().load_texture(
                        format!("{:?}thumb{i}_{side}", self.id),
                        ci,
                        IMAGE_TEXTURE,
                    )
                })
            });
            self.thumbs.insert(i, pair);
        }
        let pal = widgets::pal(ui);
        let checker = self
            .checker_tex
            .as_ref()
            .map(|(t, _)| t.id())
            .unwrap_or_default();
        let half = (area.width() - 6.0) / 2.0;
        let n = self.n();
        for (k, tex) in self.thumbs[&i].iter().enumerate() {
            let slot = Rect::from_min_size(
                pos2(area.left() + k as f32 * (half + 6.0), area.top()),
                vec2(half, area.height()),
            );
            let painter = ui.painter_at(slot);
            painter.rect_filled(slot, 4.0, pal.control_group);
            let Some(tex) = tex else { continue };
            let size = tex.size_vec2();
            let scale = (slot.width() / size.x).min(slot.height() / size.y);
            let r = Rect::from_center_size(slot.center(), size * scale);
            let unit = 2.0 * CHECKER_CELL * 0.5;
            let uv = Rect::from_min_max(pos2(0.0, 0.0), (r.size() / unit).to_pos2());
            painter.image(checker, r, uv, Color32::WHITE);
            painter.image(
                tex.id(),
                r,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
            let side = widgets::side_color(ui, if k == 0 { 0 } else { n - 1 }, n);
            painter.rect_stroke(slot, 4.0, Stroke::new(1.0_f32, side), StrokeKind::Inside);
        }
    }

    /// The image shown by the blink mode now: the first one or the last one.
    fn blink_side(&self, ui: &Ui) -> usize {
        if ((ui.input(|i| i.time) / BLINK_SECS) as u64).is_multiple_of(2) {
            0
        } else {
            self.n() - 1
        }
    }
}

/// The zoom that fits an image of `img` into a view of `view`, with a margin, filling the view.
/// Past twice the size the image is enlarged by whole steps only, so its pixels stay square and
/// crisp where they are large enough to be seen.
fn fit_zoom(view: Vec2, img: Vec2) -> f32 {
    let room = (view - Vec2::splat(2.0 * FIT_MARGIN)).max(Vec2::splat(1.0));
    let z = (room.x / img.x.max(1.0)).min(room.y / img.y.max(1.0));
    if z >= 2.0 {
        z.floor().min(FIT_MAX)
    } else {
        z.max(0.02)
    }
}

fn region_card_height(thumbnails: bool) -> f32 {
    if thumbnails {
        52.0 + THUMB_H + 6.0
    } else {
        52.0
    }
}

/// The height of the list of regions below the images: its caption and a row of cards.
fn region_list_height(thumbnails: bool) -> f32 {
    12.0 + 24.0 + 4.0 + region_card_height(thumbnails) + 6.0
}

/// The least height kept for the images under their pane headers when the list of regions
/// is shown below them.
const MIN_IMAGE_H: f32 = 160.0;

/// How tall the list of regions is, and whether it has thumbnails, below images given `room`
/// in all: without its thumbnails, then not at all, where the images would get less than
/// [`MIN_IMAGE_H`].
fn region_list_fit(shown: bool, thumbnails: bool, room: f32) -> (f32, bool) {
    if !shown {
        return (0.0, false);
    }
    [thumbnails, false]
        .into_iter()
        .map(|t| (region_list_height(t), t))
        .find(|&(h, _)| room - h >= MIN_IMAGE_H)
        .unwrap_or((0.0, false))
}

/// The outline of `r` in dashes of `stroke`, drawn round the rectangle without a break at
/// the corners.
fn paint_dashed_rect(painter: &egui::Painter, r: Rect, stroke: Stroke) {
    let path = dashed_rect_path(r);
    let dash = (4.0 * stroke.width).max(5.0);
    painter.extend(egui::Shape::dashed_line(&path, stroke, dash, dash * 0.6));
}

/// The corners of `r` in order round it, back to the first.
fn dashed_rect_path(r: Rect) -> [egui::Pos2; 5] {
    [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ]
}

/// The four arms of a crosshair round `c`, each `width` wide, starting `gap` from it in
/// `color` and fading to nothing [`CROSSHAIR_REACH`] further out.
fn crosshair_arms(c: egui::Pos2, gap: f32, width: f32, color: Color32) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    for dir in [
        vec2(1.0, 0.0),
        vec2(-1.0, 0.0),
        vec2(0.0, 1.0),
        vec2(0.0, -1.0),
    ] {
        let across = vec2(-dir.y, dir.x) * (width / 2.0);
        let start = c + dir * gap;
        let end = c + dir * (gap + CROSSHAIR_REACH);
        let at = mesh.vertices.len() as u32;
        mesh.colored_vertex(start - across, color);
        mesh.colored_vertex(start + across, color);
        mesh.colored_vertex(end + across, Color32::TRANSPARENT);
        mesh.colored_vertex(end - across, Color32::TRANSPARENT);
        mesh.add_triangle(at, at + 1, at + 2);
        mesh.add_triangle(at, at + 2, at + 3);
    }
    mesh
}

/// How far each arm of the crosshair reaches past its gap before it has faded out, in points.
const CROSSHAIR_REACH: f32 = 140.0;

/// A crosshair on the pixel `px`: four arms that stop short of it and fade out as they go,
/// so it marks the place without covering the image, and a box round the pixel once it is
/// large enough to see. The painter's clip keeps it within its pane.
fn paint_crosshair(painter: &egui::Painter, px: Rect, color: Color32) {
    let gap = (px.width() / 2.0).max(6.0);
    let c = px.center();
    // A dark halo under the line keeps it visible on light and dark images alike.
    for (width, strong) in [
        (3.0, Color32::BLACK.gamma_multiply(0.3)),
        (1.0, color.gamma_multiply(0.9)),
    ] {
        painter.add(egui::Shape::mesh(crosshair_arms(c, gap, width, strong)));
    }
    if px.width() >= 4.0 {
        painter.rect_stroke(
            px,
            0.0,
            Stroke::new(2.0_f32, Color32::BLACK),
            StrokeKind::Outside,
        );
        painter.rect_stroke(
            px,
            0.0,
            Stroke::new(1.0_f32, Color32::WHITE),
            StrokeKind::Outside,
        );
    }
}

/// A pixel's color as the status bar and the inspector tell it.
fn pixel_text(p: Option<[u8; 4]>) -> String {
    match p {
        Some([r, g, b, 255]) => format!("RGB({r}, {g}, {b})"),
        Some([r, g, b, a]) => format!("RGBA({r}, {g}, {b}, {a})"),
        // A smaller image has nothing there.
        None => "–".to_string(),
    }
}

/// The most a channel of the other images' pixels is apart from the first's, of those that
/// have one there.
fn pixels_apart(pixels: &[Option<[u8; 4]>]) -> Option<u8> {
    let Some(Some(first)) = pixels.first() else {
        return None;
    };
    pixels[1..]
        .iter()
        .flatten()
        .flat_map(|p| (0..4).map(|i| p[i].abs_diff(first[i])))
        .max()
}

/// What each region of `diff` is and how many of its pixels differ, from the first image to
/// the last.
fn region_info(images: &[RgbaImage], diff: &ImageDiff) -> Vec<RegionInfo> {
    let (Some(first), Some(last)) = (images.first(), images.last()) else {
        return Vec::new();
    };
    let shows = |img: &RgbaImage, x, y| img.get_pixel_checked(x, y).is_some_and(|p| p.0[3] > 0);
    let (w, h) = (diff.width, diff.height);
    diff.regions
        .iter()
        .map(|&[x, y, rw, rh]| {
            let (mut pixels, mut added, mut removed) = (0u64, 0u64, 0u64);
            for yy in y..(y + rh).min(h) {
                for xx in x..(x + rw).min(w) {
                    if !diff.mask[(yy as usize) * (w as usize) + xx as usize] {
                        continue;
                    }
                    pixels += 1;
                    match (shows(first, xx, yy), shows(last, xx, yy)) {
                        (false, true) => added += 1,
                        (true, false) => removed += 1,
                        _ => {}
                    }
                }
            }
            let kind = if pixels > 0 && added == pixels {
                RegionKind::Added
            } else if pixels > 0 && removed == pixels {
                RegionKind::Removed
            } else {
                RegionKind::Changed
            };
            RegionInfo { kind, pixels }
        })
        .collect()
}

/// A small picture of `region` of `img` with a little room around it, at most [`THUMB_PX`]
/// across; `None` where the image has nothing there.
fn thumbnail(img: &RgbaImage, [x, y, w, h]: [u32; 4]) -> Option<ColorImage> {
    let pad = (w.max(h) / 8).max(2);
    let (x0, y0) = (x.saturating_sub(pad), y.saturating_sub(pad));
    let x1 = (x + w + pad).min(img.width());
    let y1 = (y + h + pad).min(img.height());
    if x0 >= x1 || y0 >= y1 {
        return None;
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    let sub = image::imageops::crop_imm(img, x0, y0, cw, ch);
    let out = if cw.max(ch) > THUMB_PX {
        let s = THUMB_PX as f32 / cw.max(ch) as f32;
        let tw = ((cw as f32 * s).round() as u32).max(1);
        let th = ((ch as f32 * s).round() as u32).max(1);
        image::imageops::thumbnail(&*sub, tw, th)
    } else {
        sub.to_image()
    };
    Some(ColorImage::from_rgba_unmultiplied(
        [out.width() as usize, out.height() as usize],
        out.as_raw(),
    ))
}

/// Whether a block whose first and last image are `strength` apart at most differs so little
/// between them that the eye may not see it change.
fn is_faint(strength: u8) -> bool {
    (1..FAINT).contains(&strength)
}

/// The marks drawn over the pixels that differ: those of which blocks, by whether the blocks
/// differ faintly (`None` for all of them), and how strongly. `blink` is whether the blink view shows the
/// last image now, and `None` in the other views.
fn block_marks(shown: bool, blink: Option<bool>) -> Vec<(Option<bool>, f32)> {
    match (shown, blink) {
        (false, _) => Vec::new(),
        (true, None) => vec![(None, MARK)],
        (true, Some(false)) => vec![(Some(false), MARK)],
        (true, Some(true)) => vec![(Some(false), MARK), (Some(true), FLASH)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// In the blink view the marks of blocks that differ faintly are there with the last
    /// image only, so they blink; every other mark stays, as in the other views.
    #[test]
    fn faint_blocks_blink_with_the_images() {
        assert!(block_marks(false, Some(true)).is_empty());
        assert_eq!(block_marks(true, None), [(None, MARK)]);
        assert_eq!(block_marks(true, Some(false)), [(Some(false), MARK)]);
        assert_eq!(
            block_marks(true, Some(true)),
            [(Some(false), MARK), (Some(true), FLASH)]
        );
        // A shade apart is faint; the same, or far apart, is not.
        assert!(is_faint(1) && is_faint(FAINT - 1));
        assert!(!is_faint(0) && !is_faint(FAINT) && !is_faint(255));
    }

    /// Fitting shrinks a large image to the view and enlarges a small one, by whole steps past 2×;
    /// either way it is the display alone: the comparison keeps every pixel.
    #[test]
    fn fitting_changes_the_display_not_the_comparison() {
        let view = vec2(800.0 + 2.0 * FIT_MARGIN, 600.0 + 2.0 * FIT_MARGIN);
        assert_eq!(fit_zoom(view, vec2(1600.0, 600.0)), 0.5);
        assert_eq!(fit_zoom(view, vec2(800.0, 400.0)), 1.0);
        assert_eq!(fit_zoom(view, vec2(640.0, 400.0)), 1.25);
        // 800 / 32 = 25 and 600 / 32 = 18.75: enlarged as far as allowed, in a whole step.
        assert_eq!(fit_zoom(view, vec2(32.0, 32.0)), FIT_MAX);
        assert_eq!(fit_zoom(view, vec2(300.0, 250.0)), 2.0);

        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..2)
            .map(|i| dir.path().join(format!("{i}.png")))
            .collect();
        RgbaImage::from_pixel(3000, 2000, image::Rgba([0, 0, 0, 255]))
            .save(&paths[0])
            .unwrap();
        let mut b = RgbaImage::from_pixel(3000, 2000, image::Rgba([0, 0, 0, 255]));
        b.put_pixel(2999, 1999, image::Rgba([1, 0, 0, 255]));
        b.save(&paths[1]).unwrap();
        let v = ImageView::load(paths, &Config::default()).unwrap();
        assert_eq!((v.diff.width, v.diff.height), (3000, 2000));
        assert_eq!(v.diff.diff_pixels, 1);
    }

    /// A region is added where the first image is transparent and the last shows something,
    /// removed the other way round, and changed where both show something.
    #[test]
    fn regions_are_told_apart_as_added_removed_or_changed() {
        let clear = image::Rgba([0, 0, 0, 0]);
        let red = image::Rgba([255, 0, 0, 255]);
        let blue = image::Rgba([0, 0, 255, 255]);
        let mut a = RgbaImage::from_pixel(40, 8, clear);
        let mut b = RgbaImage::from_pixel(40, 8, clear);
        for (x, before, after) in [(1, clear, red), (17, red, clear), (33, red, blue)] {
            for dx in 0..3 {
                a.put_pixel(x + dx, 2, before);
                b.put_pixel(x + dx, 2, after);
            }
        }
        let images = vec![a, b];
        let diff = image_cmp::compare(&images.iter().collect::<Vec<_>>(), 0, 8);
        let kinds: Vec<_> = region_info(&images, &diff)
            .iter()
            .map(|r| (r.kind, r.pixels))
            .collect();
        assert_eq!(
            kinds,
            [
                (RegionKind::Added, 3),
                (RegionKind::Removed, 3),
                (RegionKind::Changed, 3)
            ]
        );
        // A thumbnail keeps a little room around its region, within the image.
        let t = thumbnail(&images[1], diff.regions[0]).unwrap();
        assert!(t.size[0] <= THUMB_PX as usize && t.size[1] <= THUMB_PX as usize);
        assert!(thumbnail(&images[1], [100, 100, 4, 4]).is_none());
    }

    /// A view starts with the saved settings, hands its own changes to the app, and lines its
    /// panes up again when they are linked again.
    #[test]
    fn view_settings_come_from_and_go_back_to_the_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..2)
            .map(|i| {
                let path = dir.path().join(format!("{i}.png"));
                RgbaImage::from_pixel(4, 4, image::Rgba([i * 200, 0, 0, 255]))
                    .save(&path)
                    .unwrap();
                path
            })
            .collect();
        let mut cfg = Config::default();
        cfg.image_view.thumbnails = true;
        cfg.image_view.link_panes = false;
        let mut v = ImageView::load(paths, &cfg).unwrap();
        assert_eq!(v.prefs, cfg.image_view);
        assert!(v.prefs_choice.is_none());

        v.offsets = vec![vec2(1.0, 2.0), vec2(30.0, 40.0)];
        let linked = ImageViewPrefs {
            link_panes: true,
            ..cfg.image_view
        };
        v.set_prefs(linked);
        assert_eq!(v.offsets, [vec2(1.0, 2.0); 2]);
        assert_eq!(v.prefs, linked);
    }

    /// In a short view the list of regions drops its thumbnails, then itself, so the images
    /// always keep room.
    #[test]
    fn the_region_list_gives_way_to_the_images() {
        let tall = region_list_height(true) + MIN_IMAGE_H;
        let short = region_list_height(false) + MIN_IMAGE_H;
        assert_eq!(region_list_fit(false, true, 1000.0), (0.0, false));
        assert_eq!(
            region_list_fit(true, true, tall),
            (region_list_height(true), true)
        );
        assert_eq!(
            region_list_fit(true, true, tall - 1.0),
            (region_list_height(false), false)
        );
        assert_eq!(
            region_list_fit(true, false, short),
            (region_list_height(false), false)
        );
        assert_eq!(region_list_fit(true, true, short - 1.0), (0.0, false));
        assert_eq!(region_list_fit(true, true, -50.0), (0.0, false));
    }

    /// Each arm of the crosshair starts short of the pixel in full color and fades to
    /// nothing as it goes out.
    #[test]
    fn crosshair_arms_fade_out_from_the_pixel() {
        let c = pos2(100.0, 100.0);
        let color = Color32::from_rgb(10, 120, 240);
        let mesh = crosshair_arms(c, 6.0, 1.0, color);
        assert_eq!(mesh.vertices.len(), 16);
        assert_eq!(mesh.indices.len(), 24);
        for v in &mesh.vertices {
            let distance = (v.pos - c).length();
            if v.color == color {
                assert!((6.0..7.0).contains(&distance), "{distance}");
            } else {
                assert_eq!(v.color, Color32::TRANSPARENT);
                assert!(distance >= 6.0 + CROSSHAIR_REACH, "{distance}");
            }
        }
    }

    /// A region's frame is dashed: broken into many pieces all round it, none of them inside.
    #[test]
    fn region_frames_are_dashed_all_round() {
        let r = Rect::from_min_size(pos2(10.0, 10.0), vec2(100.0, 40.0));
        let path = dashed_rect_path(r);
        assert_eq!(path.first(), path.last());
        let dashes = egui::Shape::dashed_line(&path, Stroke::new(1.5_f32, Color32::RED), 6.0, 3.6);
        assert!(dashes.len() > 20, "{}", dashes.len());
        let bounds = dashes
            .iter()
            .map(egui::Shape::visual_bounding_rect)
            .reduce(|a, b| a.union(b))
            .unwrap();
        assert!(bounds.expand(0.01).contains_rect(r.shrink(1.0)));
    }

    #[test]
    fn the_status_line_tells_the_pixel_under_the_pointer() {
        let dir = tempfile::tempdir().unwrap();
        let pixels = [
            (2, image::Rgba([10, 20, 30, 255])),
            (1, image::Rgba([1, 2, 3, 128])),
        ];
        let paths: Vec<_> = pixels
            .iter()
            .enumerate()
            .map(|(i, (width, color))| {
                let path = dir.path().join(format!("{i}.png"));
                RgbaImage::from_pixel(*width, 1, *color)
                    .save(&path)
                    .unwrap();
                path
            })
            .collect();
        let mut v = ImageView::load(paths, &Config::default()).unwrap();
        assert_eq!(v.status_bar_line(), v.status_line());
        v.probe = Some((0, 0));
        let status = v.status_bar_line();
        assert!(
            status.ends_with("X: 0, Y: 0  |  RGB(10, 20, 30)  ↔  RGBA(1, 2, 3, 128)  |  Δ 127"),
            "{status}"
        );
        // What a run without a user reports does not depend on the pointer.
        assert!(!v.status_line().contains("X:"), "{}", v.status_line());
        // The second image is one pixel wide: it has nothing at the second.
        v.probe = Some((1, 0));
        let status = v.status_bar_line();
        assert!(
            status.ends_with("X: 1, Y: 0  |  RGB(10, 20, 30)  ↔  –"),
            "{status}"
        );
    }

    #[test]
    fn image_locks_and_undo_after_save_protect_disk_contents() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = ["a.png", "b.png"]
            .iter()
            .map(|n| dir.path().join(n))
            .collect();
        for (i, path) in paths.iter().enumerate() {
            RgbaImage::from_pixel(1, 1, image::Rgba([i as u8 * 255, 0, 0, 255]))
                .save(path)
                .unwrap();
        }
        let original = std::fs::read(&paths[1]).unwrap();
        let mut v = ImageView::load(paths.clone(), &Config::default()).unwrap();
        v.first_diff();
        v.read_only[1] = true;
        v.copy_current(true);
        assert!(!v.is_modified());
        v.save().unwrap();
        assert_eq!(std::fs::read(&paths[1]).unwrap(), original);
        v.read_only[1] = false;
        v.copy_current(true);
        v.save().unwrap();
        v.undo();
        assert!(v.is_modified());
        v.read_only[1] = true;
        assert!(v.save().is_err());
        v.read_only[1] = false;
        v.save().unwrap();
        assert_eq!(
            image::open(&paths[1]).unwrap().to_rgba8().get_pixel(0, 0).0,
            [255, 0, 0, 255]
        );
    }
}
