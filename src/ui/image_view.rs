//! Image compare view.

mod outline;
mod tiles;

use crate::config::{Config, ImageBackground, ImageViewPrefs};
use crate::core::image_cmp::{self, ImageDiff};
use crate::core::image_open::{self, Drawn};
use crate::core::{image_save, svg, text::FileKind};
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
use std::sync::Arc;
use tiles::{Mask, Picture, Pixels};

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
/// Room left between the pixels that differ and the dashed frame round them, in points.
const FRAME_MARGIN: f32 = 5.0;
/// Width of the frame round the region selected, in points.
const CURRENT_FRAME_WIDTH: f32 = 2.5;
/// The fewest pixels across a thumbnail shows, so a region of a pixel or two is seen with
/// what is round it.
const THUMB_MIN_CROP: u32 = 16;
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
    /// The smallest rectangle holding every pixel of the region that differs, `[x, y, w, h]`:
    /// the region itself is whole blocks, and may be much larger.
    bounds: [u32; 4],
    /// On each image, the tight bounds of differing pixels that are not that image's
    /// background. Side-by-side frames use these so a layout shift does not paint a ghost
    /// box on empty panel where the other side's control sits.
    pane_bounds: Vec<Option<[u32; 4]>>,
    /// The pixels inside the region's bounds that differ.
    pixels: u64,
}

impl RegionInfo {
    /// The size and place of the region, and how many of its pixels differ.
    fn detail(&self) -> String {
        let [x, y, w, h] = self.bounds;
        format!("{w}×{h} @ {x}, {y} · {} px", self.pixels)
    }
}

/// The picture of how far the images are apart.
struct Difference<'a> {
    diff: &'a ImageDiff,
    images: &'a [&'a RgbaImage],
}

impl Pixels for Difference<'_> {
    fn size(&self) -> [usize; 2] {
        [self.diff.width as usize, self.diff.height as usize]
    }

    fn row(&self, y: usize, columns: std::ops::Range<usize>, out: &mut Vec<Color32>) {
        let columns = columns.start as u32..columns.end as u32;
        self.diff
            .colors(self.images, y as u32, columns, |[r, g, b, _]| {
                out.push(Color32::from_rgb(r, g, b));
            });
    }
}

/// What a copy of a region changes: the images shown, their original pixels, and which of them
/// are modified.
type Edited = (Vec<Arc<RgbaImage>>, Vec<Arc<RgbaImage>>, Vec<bool>);

pub struct ImageView {
    pub paths: Vec<PathBuf>,
    /// Shown instead of the file names in the pane headers.
    pub descriptions: Vec<Option<String>>,
    images: Vec<Arc<RgbaImage>>,
    /// Original pixels, kept when [`scale_shared_aspect`] shrinks `images` for compare.
    /// Saving writes these, so a mergetool result is not downscaled. Where nothing was scaled
    /// these are the pixels of `images`, not a copy of them.
    originals: Vec<Arc<RgbaImage>>,
    /// What else saving keeps of the file each image was read from.
    forms: Vec<image_save::Form>,
    /// Of the images that are SVG files, how they were drawn.
    drawn: Vec<Option<Drawn>>,
    pictures: Vec<Picture>,
    diff_picture: Picture,
    /// The pixels that differ, white on nothing, tinted over the images where frames would
    /// not show them (see [`Self::uses_diff_mask`]): one for every image, or one for each
    /// when their rows are lined up and a pixel is in another place in each. Empty when
    /// nothing is tinted.
    mask_pictures: Vec<Picture>,
    /// The rows of the images are lined up before their pixels are compared (see
    /// [`image_cmp::compare_aligned`]): the setting.
    align: bool,
    /// Each image's differing pixels where the rows are lined up; empty where they are not
    /// (the setting is off, there are not two images, or their widths differ).
    pane_masks: Vec<Vec<bool>>,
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
    /// Asks the app to compare the same files as text: SVG files are.
    pub as_text: bool,
    /// The pane a drag began in.
    drag_pane: usize,
    checker_tex: Option<(TextureHandle, [Color32; 2])>,
    region_info: Vec<RegionInfo>,
    /// The thumbnails made so far, of the first and the last image, by region.
    thumbs: HashMap<usize, [Option<TextureHandle>; 2]>,
    /// The region the list last scrolled to.
    listed: Option<usize>,
    /// Whether every region that differs is framed, not only the one selected.
    pub show_blocks: bool,
    overlay_alpha: f32,
    /// Divider position of the swipe mode, as a fraction of the view width.
    swipe: f32,
    threshold: u8,
    block: u32,
    cur: Option<usize>,
    pub modified: Vec<bool>,
    pub read_only: Vec<bool>,
    /// A merge whose result path is an output file (`git mergetool`): saving it may finalize.
    pub merge_output: bool,
    /// Inputs of that merge, so a save is not finalized after they change.
    pub merge_sources: Option<crate::core::merge_session::Sources>,
    /// The result of a 3-way merge goes to a file of its own, which the first save asks for.
    pub ask_result: bool,
    /// The mergetool output path is not the file the result was opened from, and has not
    /// been written yet. Undo back to the opened pixels must not clear that.
    pub output_pending: bool,
    /// The mergetool result has been written at least once in this view, so a later save
    /// that only finishes a remaining input can still finalize.
    result_written: bool,
    /// Digest of the result bytes this view last wrote, so a later save does not finalize
    /// a file that was replaced on disk.
    result_digest: Option<[u8; 32]>,
    /// The result pane as it was opened, so saving the untouched base is a draft.
    opened_result: Option<Arc<RgbaImage>>,
    /// A folder docked preview: locked for the whole view.
    pub preview: bool,
    undo: Vec<Edited>,
    pub status: String,
    /// Set when difference navigation ran past the last (true) or first (false) difference,
    /// so the app can move on to the next or previous file of the folder compare.
    pub step_file: Option<bool>,
    /// The pixel under the pointer, which the status line tells the place and colors of.
    probe: Option<(u32, u32)>,
    /// Source images were not the same size (and were scaled to one size for compare). Layout
    /// then reflows, so "changed" frames sit on unrelated controls — those frames are skipped.
    sizes_differed: bool,
    id: egui::Id,
}

impl ImageView {
    pub fn load(paths: Vec<PathBuf>, cfg: &Config) -> anyhow::Result<Self> {
        let (images, drawn): (Vec<_>, Vec<_>) = image_open::open_all(&paths)?
            .into_iter()
            .map(|o| (Arc::new(o.image), o.drawn))
            .unzip();
        // The image is shown even where only this could not be read.
        let form = |p: &PathBuf| image_save::Form::of(p).unwrap_or_default();
        let forms = paths.iter().map(form).collect();
        let sizes_differed = images
            .windows(2)
            .any(|w| w[0].dimensions() != w[1].dimensions());
        // Same aspect at another resolution (a screenshot at another width) is scaled to one
        // size so blink/difference line up. Prefer the smaller size: downscaling the larger
        // side stays sharper than upscaling the smaller one. Region frames for "changed"
        // pixels are skipped when sizes differed — layout reflow makes those boxes wrong.
        let originals = images.clone();
        let images = scale_shared_aspect(images);
        let block = cfg.image_block;
        let (diff, region_info, pane_masks) =
            diff_images(&images, cfg.image_threshold, block, cfg.image_align_rows);
        let n = paths.len();
        let id = egui::Id::unique(("imgview", std::time::Instant::now()));
        Ok(ImageView {
            paths,
            descriptions: vec![None; n],
            images,
            originals,
            forms,
            drawn,
            pictures: (0..n)
                .map(|i| Picture::new(format!("{id:?}img{i}")))
                .collect(),
            diff_picture: Picture::new(format!("{id:?}diff")),
            mask_pictures: Vec::new(),
            align: cfg.image_align_rows,
            pane_masks,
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
            as_text: false,
            drag_pane: 0,
            checker_tex: None,
            region_info,
            thumbs: HashMap::new(),
            listed: None,
            show_blocks: true,
            overlay_alpha: 0.5,
            threshold: cfg.image_threshold,
            block,
            cur: None,
            modified: vec![false; n],
            read_only: vec![false; n],
            merge_output: false,
            merge_sources: None,
            ask_result: false,
            output_pending: false,
            result_written: false,
            result_digest: None,
            opened_result: None,
            preview: false,
            undo: Vec::new(),
            status: String::new(),
            id,
            step_file: None,
            probe: None,
            sizes_differed,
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
        self.output_pending || self.modified.iter().any(|&m| m)
    }

    fn result_pane(&self) -> usize {
        if self.n() == 3 {
            1
        } else {
            self.n().saturating_sub(1)
        }
    }

    /// Makes the merge result pane (the middle of three, else the right one) save to `out`.
    /// It counts as modified when `out` is another file, so saving always writes the result.
    pub fn redirect_output(&mut self, out: &std::path::Path) {
        let target = self.result_pane();
        self.merge_sources = Some(crate::core::merge_session::Sources::capture(
            self.paths.iter().map(|p| p.as_path()),
        ));
        self.opened_result = self.originals.get(target).cloned();
        if let Some(p) = self.paths.get_mut(target) {
            if p.as_path() != out {
                if let Some(m) = self.modified.get_mut(target) {
                    *m = true;
                }
                self.output_pending = true;
            }
            *p = out.to_path_buf();
        }
        self.merge_output = true;
    }

    /// Takes on the image settings of `cfg`, as OK in Options gives them, and compares again
    /// when one of them changed.
    pub fn apply_settings(&mut self, cfg: &Config) {
        let settings = (cfg.image_threshold, cfg.image_block, cfg.image_align_rows);
        if settings != (self.threshold, self.block, self.align) {
            (self.threshold, self.block, self.align) = settings;
            self.recompute();
        }
    }

    fn recompute(&mut self) {
        (self.diff, self.region_info, self.pane_masks) =
            diff_images(&self.images, self.threshold, self.block, self.align);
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

    /// Selects region `n`, when it exists.
    pub fn go_to_diff(&mut self, n: usize) {
        if n < self.diff.regions.len() {
            self.cur = Some(n);
            self.center_on_current();
        }
    }

    /// The current region and how many there are, for the status bar.
    pub fn diff_position(&self) -> (Option<usize>, usize) {
        (self.cur, self.diff.regions.len())
    }

    /// Selects region `i`, as its card in the list was clicked; a second click on the card of
    /// the region selected leaves no region selected.
    fn pick_card(&mut self, i: usize) {
        if self.cur == Some(i) {
            self.unselect();
        } else {
            self.cur = Some(i);
            self.listed = self.cur;
            self.center_on_current();
        }
    }

    fn unselect(&mut self) {
        self.cur = None;
        self.listed = None;
    }

    /// Whether Escape is the view's to take, before the app's close-tab shortcut: it leaves
    /// no region selected.
    pub fn handles_escape(&self) -> bool {
        self.cur.is_some()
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

    /// Keeps the images in the view of `view` points: an image larger than the view along an
    /// axis covers it there, leaving no empty space beside it, and a smaller one is centered,
    /// as fitting places it. So no drag, scroll or zoom moves an image out of the window, and
    /// a fitted image, which cannot move, stays fitted.
    fn clamp_offsets(&mut self, view: Vec2, img: Vec2) {
        let shown = img * self.zoom;
        let clamp = |o: f32, view: f32, shown: f32| {
            if shown > view {
                o.clamp(view - shown, 0.0)
            } else {
                ((view - shown) / 2.0).round()
            }
        };
        for o in &mut self.offsets {
            *o = vec2(clamp(o.x, view.x, shown.x), clamp(o.y, view.y, shown.y));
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

    /// Why the image of a pane can't be changed, when it can't.
    fn locked(&self, pane: usize) -> Option<String> {
        if self.preview {
            Some(tr("msg.preview_read_only").into())
        } else if self.read_only[pane] {
            Some(tr("msg.readonly").into())
        } else if svg::is_svg(&self.paths[pane]) {
            // Pixels are no drawing: the file is changed as the text it is.
            let command = ["menu.compare", "cmd.compare_as", "kind.text"];
            let command = command.map(|k| crate::ui::app::plain(tr(k))).join(" → ");
            Some(trf("msg.svg_not_edited", &[("command", command)]))
        } else {
            None
        }
    }

    /// Of a comparison with SVG files drawn at another size than their own, how many times
    /// that size they are.
    pub fn drawn_scale(&self) -> Option<f32> {
        let scale = self.drawn.iter().flatten().next()?.scale;
        (scale != 1.0).then_some(scale)
    }

    /// The pictures that SVG files link to and that are not drawn.
    pub fn left_out(&self) -> Vec<&str> {
        let mut names: Vec<&str> = (self.drawn.iter().flatten())
            .flat_map(|d| d.left_out.iter().map(String::as_str))
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }

    /// The width and height that an SVG file gives itself.
    fn own_size(&self, pane: usize) -> Option<String> {
        let [w, h] = self.drawn[pane].as_ref()?.size;
        let short = |n: f32| (f64::from(n) * 100.0).round() / 100.0;
        Some(format!("{}×{}", short(w), short(h)))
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
        if let Some(why) = self.locked(to) {
            self.status = why;
            return;
        }
        // The pixels framed, not the whole blocks: those past them, too little apart to count
        // as different, are left as they are. Where the rows are lined up, the region is in
        // another place on each image, and is copied only where it is as large on both.
        let ([x, y, w, h], [tx, ty]) = if self.aligned() {
            match (self.bounds_for_pane(i, from), self.bounds_for_pane(i, to)) {
                (Some(s), Some(d)) if s[2..] == d[2..] => (s, [d[0], d[1]]),
                _ => {
                    self.status = tr("img.copy_aligned").into();
                    return;
                }
            }
        } else {
            let b = self.bounds(i);
            (b, [b[0], b[1]])
        };
        self.undo.push((
            self.images.clone(),
            self.originals.clone(),
            self.modified.clone(),
        ));
        copy_between(&mut self.images, from, to, [x, y, w, h], [tx, ty]);
        let src_from = image_size(&self.images[from]);
        let src_to = image_size(&self.originals[from]);
        let dst_from = image_size(&self.images[to]);
        let dst_to = image_size(&self.originals[to]);
        let src_region = map_region([x, y, w, h], src_from, src_to);
        let dst_region = map_region([tx, ty, w, h], dst_from, dst_to);
        copy_mapped_between(&mut self.originals, from, to, src_region, dst_region);
        self.modified[to] = true;
        self.textures_dirty = true;
        self.recompute();
    }

    pub fn undo(&mut self) {
        if let Some((imgs, originals, m)) = self.undo.pop() {
            self.images = imgs;
            self.originals = originals;
            self.modified = m;
            self.textures_dirty = true;
            self.recompute();
        }
    }

    /// Drops GPU textures and thumbnails rebuilt when the tab is drawn again. Keeps the
    /// decoded images, diff regions, zoom, offsets and undo.
    pub(crate) fn release_recomputable_caches(&mut self) {
        self.pictures.iter_mut().for_each(Picture::clear);
        self.diff_picture.clear();
        self.mask_pictures.clear();
        self.thumbs.clear();
        self.checker_tex = None;
        self.textures_dirty = true;
        self.diff_dirty = true;
    }

    /// Whether the merge result is changed and no file has been chosen for it yet.
    pub fn result_unsaved(&self) -> bool {
        self.ask_result && self.n() == 3 && self.modified[1] && !self.read_only[1]
    }

    /// Saves what is changed, a merge result kept apart from its inputs to a file it asks for.
    pub fn save(&mut self) -> anyhow::Result<()> {
        if self.result_unsaved() {
            let Some(out) = crate::ui::file_dialog::ask_result(Some(&self.paths[1])) else {
                return Ok(());
            };
            let before = std::mem::replace(&mut self.paths[1], out);
            self.ask_result = false;
            let saved = self.save_changed();
            // Not written there: the next save asks again, rather than try the same file.
            if self.modified[1] {
                self.paths[1] = before;
                self.ask_result = true;
            }
            return saved;
        }
        self.save_changed()
    }

    fn save_changed(&mut self) -> anyhow::Result<()> {
        let mut saved = Vec::new();
        let result = self.result_pane();
        for i in 0..self.n() {
            if !self.modified[i] && !(self.output_pending && i == result) {
                continue;
            }
            if let Some(why) = self.locked(i) {
                anyhow::bail!(why);
            }
            let path = &self.paths[i];
            let bytes = image_save::encode(&self.originals[i], path, &self.forms[i])?;
            let warning = crate::core::fsutil::write_atomic(path, &bytes)?;
            // Undo snapshots must describe dirtiness relative to this save, not the
            // disk contents that existed when the snapshot was taken.
            for (images, originals, modified) in &mut self.undo {
                modified[i] = images[i] != self.images[i] || originals[i] != self.originals[i];
            }
            self.modified[i] = false;
            // Saving an edited input, or the result over a captured input, is
            // intentional: it is not a foreign change.
            if let Some(sources) = &mut self.merge_sources {
                sources.refresh_input(&self.paths[i]);
            }
            if i == result {
                self.output_pending = false;
                self.result_written = true;
                self.result_digest = crate::core::vcs::file_digest(&self.paths[i]);
            }
            saved.push(crate::core::fsutil::saved_status(
                self.paths[i].display().to_string(),
                warning,
            ));
            self.status = saved.join(" · ");
        }
        // A mergetool output: finalize only after the result has been written. A retry
        // that only writes a remaining input still finalizes a result this view already wrote.
        if self.merge_output
            && self.result_written
            && !self.modified[result]
            && !self.output_pending
            && self.result_digest == crate::core::vcs::file_digest(&self.paths[result])
        {
            let stale = self
                .merge_sources
                .as_ref()
                .is_some_and(|s| !s.stale().is_empty());
            let changed = self
                .opened_result
                .as_ref()
                .is_some_and(|opened| self.originals.get(result) != Some(opened));
            let finalized = changed && !stale;
            crate::core::merge_session::record_save(&self.paths[result], finalized);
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

    /// How many pixels and regions differ.
    fn summary(&self) -> String {
        if self.diff.diff_pixels == 0 {
            return tr("msg.images_identical").to_string();
        }
        let total = (self.diff.width as u64 * self.diff.height as u64).max(1);
        let pct = self.diff.diff_pixels as f64 * 100.0 / total as f64;
        trf(
            "msg.image_diff",
            &[
                ("pixels", self.diff.diff_pixels.to_string()),
                ("pct", format!("{pct:.3}")),
                ("regions", self.diff.regions.len().to_string()),
            ],
        )
    }

    /// What a compare without a window prints, a line each: the sizes where they differ, how
    /// much differs, and up to `regions` of the regions, as their list shows them. Nothing for
    /// images of one size with the same pixels: those of two sizes are not the same, though
    /// they are scaled to one to be compared.
    pub fn differences(&self, regions: usize) -> Vec<String> {
        let mut lines = Vec::new();
        if self.sizes_differed {
            let size = |(pane, i): (usize, &Arc<RgbaImage>)| {
                let own = self.own_size(pane);
                own.unwrap_or_else(|| format!("{}×{}", i.width(), i.height()))
            };
            let sizes: Vec<_> = self.originals.iter().enumerate().map(size).collect();
            lines.push(sizes.join(" ↔ "));
        }
        if self.diff.diff_pixels > 0 {
            lines.push(self.summary());
            let shown = self.region_info.iter().take(regions);
            lines.extend(shown.map(|r| format!("{}: {}", r.kind.label(), r.detail())));
        }
        lines
    }

    pub fn status_line(&self) -> String {
        let mut s = self.summary();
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

    /// The pixels of region `i` that differ, as tightly as they go: see [`RegionInfo::bounds`].
    fn bounds(&self, i: usize) -> [u32; 4] {
        self.region_info
            .get(i)
            .map_or(self.diff.regions[i], |info| info.bounds)
    }

    /// Bounds of region `i` to frame on pane `p`: round what the change shows on that image,
    /// where it shows something; else round the pixels that differ, at the same place, so
    /// that every pane frames every region. Where the rows are lined up, a region has no
    /// place on an image that has none of its rows: `None`.
    fn bounds_for_pane(&self, i: usize, p: usize) -> Option<[u32; 4]> {
        let Some(info) = self.region_info.get(i) else {
            return Some(self.diff.regions[i]);
        };
        match info.pane_bounds.get(p) {
            Some(Some(b)) => Some(*b),
            Some(None) if self.aligned() => None,
            _ => Some(info.bounds),
        }
    }

    /// Whether region `i` gets a dashed frame. When source sizes differed, "changed" frames
    /// are skipped (layout reflow makes them sit on the wrong controls); the pixel mask shows
    /// those differences instead. Added/removed still frame. A region that covers much of the
    /// image is not framed either: see [`Self::covers_image`].
    fn frames_region(&self, i: usize) -> bool {
        let reflowed = matches!(
            self.region_info.get(i).map(|r| r.kind),
            Some(RegionKind::Changed) if self.sizes_differed && !self.aligned()
        );
        !reflowed && !self.covers_image(i)
    }

    /// Whether region `i` covers a quarter of the image or more. Its frame would run near the
    /// image's edges and tell nothing apart, as when everything below a change has moved and
    /// differs with it; its pixels are tinted instead.
    fn covers_image(&self, i: usize) -> bool {
        let [_, _, w, h] = self.bounds(i);
        let image = u64::from(self.diff.width) * u64::from(self.diff.height);
        u64::from(w) * u64::from(h) * 4 >= image.max(1)
    }

    /// Differing pixels are tinted where frames would not show them: source sizes differed
    /// (scaled screenshots reflow, so boxes mislead while the mask still shows every differing
    /// pixel), or, side by side, a region covers much of the image. Frames still go round the
    /// other regions. The other modes show the images themselves, or their difference, which
    /// a tint over most of the image would hide.
    fn tints_pixels(&self) -> bool {
        (self.sizes_differed && !self.aligned())
            || (self.mode == ImgMode::SideBySide && self.has_covering_region())
    }

    /// Whether a region covers much of the image: see [`Self::covers_image`].
    fn has_covering_region(&self) -> bool {
        (0..self.diff.regions.len()).any(|i| self.covers_image(i))
    }

    /// Whether the rows of the images were lined up before their pixels were compared. Then
    /// images of different heights are not reflowed: each region has a box on each image.
    fn aligned(&self) -> bool {
        !self.pane_masks.is_empty()
    }

    /// Whether the pixel tint may be drawn, in any mode: see [`Self::tints_pixels`]; or too
    /// many regions to frame. Made once for the comparison, whatever mode is shown.
    fn uses_diff_mask(&self) -> bool {
        (self.sizes_differed && !self.aligned())
            || self.has_covering_region()
            || self.diff.regions.len() > MAX_REGION_FRAMES
    }

    /// The colors of every image at `(x, y)`; `None` where an image is smaller.
    fn pixels_at(&self, x: u32, y: u32) -> Vec<Option<[u8; 4]>> {
        self.images
            .iter()
            .map(|img| img.get_pixel_checked(x, y).map(|p| p.0))
            .collect()
    }

    /// Forgets the textures of pictures that changed; those in view are made as they are drawn.
    fn refresh_pictures(&mut self) {
        if std::mem::take(&mut self.textures_dirty) {
            self.pictures.iter_mut().for_each(Picture::clear);
            self.thumbs.clear();
        }
        if !std::mem::take(&mut self.diff_dirty) {
            return;
        }
        self.diff_picture.clear();
        self.thumbs.clear();
        let masks = match (self.uses_diff_mask(), self.aligned()) {
            (false, _) => 0,
            (true, true) => self.pane_masks.len(),
            (true, false) => 1,
        };
        self.mask_pictures = (0..masks)
            .map(|i| Picture::new(format!("{:?}mask{i}", self.id)))
            .collect();
    }

    /// The pixels that differ, as mask `i` of [`Self::mask_pictures`] shows them.
    fn mask(&self, i: usize) -> Mask<'_> {
        match (self.pane_masks.get(i), self.images.get(i)) {
            (Some(marked), Some(image)) => Mask {
                marked,
                size: [image.width() as usize, image.height() as usize],
            },
            _ => Mask {
                marked: &self.diff.mask,
                size: [self.diff.width as usize, self.diff.height as usize],
            },
        }
    }

    pub fn ui(&mut self, ui: &mut Ui, cfg: &Config, c: &Colors) {
        if self.preview {
            self.read_only.fill(true);
        }
        // Escape unselects the region selected, unless a dialog or popup open takes it to
        // close, or a field is being typed in.
        if self.handles_escape()
            && !widgets::modal_open(ui.ctx())
            && !widgets::typing(ui.ctx())
            && !egui::Popup::is_any_open(ui.ctx())
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.unselect();
        }
        // Settings another image compare changed since this one last looked.
        if cfg.image_view != self.prefs_seen {
            self.prefs_seen = cfg.image_view;
            self.set_prefs(cfg.image_view);
        }
        self.refresh_pictures();
        let mut recompute = false;
        // A folder docked preview uses the strip above for path / count / prev / next.
        if !self.preview {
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
                if self.paths.iter().all(|p| svg::is_svg(p)) {
                    let label = crate::ui::app::compare_as_label(FileKind::Text);
                    self.as_text |= widgets::icon_button(ui, Icon::Text, &label).clicked();
                }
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
                // The highlight and how differences are found, in a group as the others are.
                widgets::tool_group(ui, group_caption("img.compare_options"), |ui| {
                    widgets::toggle_icon_button(
                        ui,
                        &mut self.show_blocks,
                        Some(Icon::Table),
                        if compact { "" } else { tr("img.show_blocks") },
                        tr("img.show_blocks"),
                    );
                    let r = widgets::icon_button(ui, Icon::Settings, tr("img.advanced"));
                    let shown = egui::Popup::from_toggle_button_response(&r)
                        .id(self.id.with("advanced"))
                        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                        .frame(widgets::pick_frame(ui))
                        .show(|ui| recompute |= self.advanced_ui(ui));
                    widgets::chip_open(ui, &r, shown.is_some());
                });
                if self.mode == ImgMode::Overlay {
                    ui.add_space(f32::from(crate::ui::theme::space::SM));
                    let caption = egui::RichText::new(tr("img.alpha")).color(pal.text_dim);
                    let caption = ui.label(caption).id;
                    ui.add(egui::Slider::new(&mut self.overlay_alpha, 0.0..=1.0).show_value(false))
                        .labelled_by(caption);
                }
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
        }
        let left_out = self.left_out();
        if !left_out.is_empty() {
            let mut names = left_out[..left_out.len().min(5)].join(", ");
            if left_out.len() > 5 {
                names.push_str(", …");
            }
            let color = widgets::pal(ui).warning;
            let text = trf("img.left_out", &[("names", names)]);
            widgets::info_bar(ui, Icon::Warning, &text, color);
        }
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
                let bounds = self.bounds(i);
                let [x, y, w, h] = bounds;
                // Moved only when the region's frame is not in full view already, so a fitted
                // view stays fitted while stepping through regions it shows.
                let shown = Rect::from_min_size(Vec2::ZERO.to_pos2(), view_size);
                let visible = self.offsets.iter().all(|o| {
                    let frame = frame_rect(o.to_pos2(), self.zoom, bounds);
                    shown.contains_rect(frame.expand(CURRENT_FRAME_WIDTH / 2.0))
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
        // A move the edges of the view stop altogether leaves fitted images fitted.
        let before = (self.fitted, self.zoom, self.offsets.clone());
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
        self.clamp_offsets(view_size, img_size);
        if before.0 && self.zoom == before.1 && self.offsets == before.2 {
            self.fitted = true;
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
            .enumerate()
            .map(|(pane, i)| {
                let shown = format!("{}×{}", i.width(), i.height());
                match self.own_size(pane).filter(|own| *own != shown) {
                    Some(own) => format!("{own} → {shown}"),
                    None => shown,
                }
            })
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
            let draw = |painter: &egui::Painter, i: usize, tint: Color32| {
                let image = &*self.images[i];
                let size = vec2(image.width() as f32, image.height() as f32);
                let area = Rect::from_min_size(origin, size * self.zoom);
                self.pictures[i].draw(painter, area, uv, tint, image);
            };
            match self.mode {
                ImgMode::SideBySide => draw(&painter, p, Color32::WHITE),
                ImgMode::Overlay => {
                    draw(&painter, 0, Color32::WHITE);
                    let last = self.n() - 1;
                    let a = (self.overlay_alpha * 255.0) as u8;
                    draw(&painter, last, Color32::from_white_alpha(a));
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
                        draw(&painter.with_clip_rect(clip), i, Color32::WHITE);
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
                    draw(&painter, i, Color32::WHITE);
                    let t = ui.input(|i| i.time);
                    let left = BLINK_SECS - t % BLINK_SECS;
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_secs_f64(left));
                }
                ImgMode::Difference => {
                    let images: Vec<&RgbaImage> = self.images.iter().map(|i| &**i).collect();
                    let pixels = Difference {
                        diff: &self.diff,
                        images: &images,
                    };
                    let size = vec2(self.diff.width as f32, self.diff.height as f32);
                    let area = Rect::from_min_size(origin, size * self.zoom);
                    self.diff_picture
                        .draw(&painter, area, uv, Color32::WHITE, &pixels);
                }
            }
            // A dashed frame a little way round the pixels of each region that differ, in the
            // theme's change color, while differences are highlighted, and a bolder one in its
            // current-line color round the region selected, always. Few enough of them to be
            // drawn quickly: see `region_frames`. Side-by-side panes map frames into that pane's
            // image: the comparison canvas is the union of sizes, so a smaller image (or the
            // same picture at another resolution) must not get a frame in canvas coordinates.
            let pane_w = self.images[p].width();
            let pane_h = self.images[p].height();
            let map_frames = self.mode == ImgMode::SideBySide;
            let proportional = map_frames && images_share_aspect(&self.images);
            let frame_of = |i: usize| -> Option<Rect> {
                if !self.frames_region(i) {
                    return None;
                }
                // Side by side: each pane frames the region round what it shows there (see
                // `bounds_for_pane`). Other modes share one canvas and use the region's bounds.
                let raw = if map_frames {
                    self.bounds_for_pane(i, p)?
                } else {
                    self.bounds(i)
                };
                let bounds = bounds_on_image(
                    raw,
                    pane_w,
                    pane_h,
                    self.diff.width,
                    self.diff.height,
                    map_frames,
                    proportional,
                )?;
                Some(frame_rect(origin, self.zoom, bounds))
            };
            if self.show_blocks {
                // This pane's own mask where the rows are lined up: it is the pane's size.
                let pane_mask = map_frames && self.aligned();
                let mask = if map_frames && p < self.mask_pictures.len() {
                    p
                } else {
                    0
                };
                let paint_mask = |painter: &egui::Painter| {
                    let Some(picture) = self.mask_pictures.get(mask) else {
                        return;
                    };
                    let tint = c.change_marker.gamma_multiply(MASK_TINT);
                    // Same mapping as frames: cover this pane's image only.
                    let dest = if map_frames {
                        Rect::from_min_size(origin, vec2(pane_w as f32, pane_h as f32) * self.zoom)
                    } else {
                        whole
                    };
                    let mask_uv = if pane_mask {
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0))
                    } else if map_frames && !proportional {
                        Rect::from_min_max(
                            pos2(0.0, 0.0),
                            pos2(
                                pane_w as f32 / self.diff.width.max(1) as f32,
                                pane_h as f32 / self.diff.height.max(1) as f32,
                            ),
                        )
                    } else {
                        // Proportional (same aspect) or a single canvas: the whole mask
                        // stretches over the pane's image.
                        uv
                    };
                    picture.draw(painter, dest, mask_uv, tint, &self.mask(mask));
                };
                // Pixels that frames would not show are tinted: see `tints_pixels`. The
                // regions that frame still do, on top.
                let tinted = self.tints_pixels();
                if tinted {
                    paint_mask(&painter);
                }
                let others = (0..self.diff.regions.len())
                    .filter(|&i| self.cur != Some(i))
                    .filter_map(frame_of);
                match region_frames(others, view) {
                    Some(frames) => {
                        for (r, dashed) in frames {
                            let stroke = Stroke::new(1.5_f32, c.change_marker);
                            if dashed {
                                paint_dashed_rect(&painter, r, stroke);
                            } else {
                                painter.rect_stroke(r, 0.0, stroke, StrokeKind::Middle);
                            }
                        }
                    }
                    // Too many to frame: the pixels that differ are tinted instead, in one
                    // picture drawn over the image.
                    None if !tinted => paint_mask(&painter),
                    None => {}
                }
            }
            if let Some(i) = self.cur {
                if let Some(frame) = frame_of(i) {
                    let stroke = Stroke::new(CURRENT_FRAME_WIDTH, c.current_line);
                    paint_dashed_rect(&painter, frame, stroke);
                }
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
                        let frames = (0..self.diff.regions.len())
                            .filter_map(|i| frame_of(i).map(|r| (i, r)));
                        self.cur = region_at(frames, pos);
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
            // Indented as the note below it; space can't be added in a grid's cell itself.
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 10,
                    ..Default::default()
                })
                .show(ui, |ui| {
                    egui::Grid::new(self.id.with("advanced_grid"))
                        .num_columns(2)
                        .spacing([12.0, 6.0])
                        .show(ui, |ui| {
                            let caption = ui.label(tr("img.threshold")).id;
                            let r = ui
                                .add_sized(
                                    field,
                                    egui::DragValue::new(&mut self.threshold).range(0..=255),
                                )
                                .labelled_by(caption)
                                .on_hover_text(tr("img.threshold"));
                            recompute |= settled(r);
                            ui.end_row();
                            let caption = ui.label(tr("img.block_size")).id;
                            ui.horizontal(|ui| {
                                let mut auto = self.block == image_cmp::AUTO_BLOCK;
                                let r = widgets::checkbox(ui, &mut auto, tr("img.block_auto"))
                                    .on_hover_text(tr("img.block_auto_hint"));
                                if r.changed() {
                                    self.block = if auto { image_cmp::AUTO_BLOCK } else { 8 };
                                    recompute = true;
                                }
                                if !auto {
                                    let r = ui
                                        .add_sized(
                                            field,
                                            egui::DragValue::new(&mut self.block).range(1..=256),
                                        )
                                        .labelled_by(caption)
                                        .on_hover_text(tr("img.block_size"));
                                    recompute |= settled(r);
                                }
                            });
                            ui.end_row();
                        });
                    let r = widgets::checkbox(ui, &mut self.align, tr("img.align_rows"))
                        .on_hover_text(tr("img.align_rows_hint"));
                    recompute |= r.changed();
                });
            ui.add_space(f32::from(crate::ui::theme::space::XS));
            ui.horizontal(|ui| {
                ui.add_space(f32::from(crate::ui::theme::space::CONTROL));
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(tr("img.native_note"))
                            .size(crate::ui::theme::size::small())
                            .color(pal.text_dim),
                    )
                    .wrap(),
                );
            });
            ui.add_space(f32::from(crate::ui::theme::space::XS));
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
                        painter.rect_filled(
                            r,
                            crate::ui::theme::radius::XS,
                            pal.transparency_checker[1],
                        );
                        painter.rect_filled(
                            r,
                            crate::ui::theme::radius::XS,
                            Color32::from_rgba_unmultiplied(r_, g, b, a),
                        );
                    }
                    None => {
                        painter.line_segment(
                            [r.left_bottom(), r.right_top()],
                            Stroke::new(1.0_f32, pal.text_dim),
                        );
                    }
                }
                painter.rect_stroke(
                    r,
                    crate::ui::theme::radius::XS,
                    Stroke::new(1.5_f32, side),
                    StrokeKind::Outside,
                );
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
            ui.add_space(f32::from(crate::ui::theme::space::XS));
            let card_w = if thumbs { 220.0 } else { 180.0 } * card_scale();
            // Wider for a large image, whose figures would not fit. The one with the most digits
            // stands for all of them.
            let digits = |i: &&RegionInfo| {
                let figures = i.bounds.map(u64::from).into_iter();
                let figures = figures.chain([i.pixels]);
                figures.map(|n| n.max(1).ilog10() + 1).sum::<u32>()
            };
            let longest = self.region_info.iter().max_by_key(digits);
            let detail_w = longest.map_or(0.0, |i| {
                let font = FontId::proportional(crate::ui::theme::size::small());
                let painter = ui.painter();
                painter
                    .layout_no_wrap(i.detail(), font, pal.text_dim)
                    .size()
                    .x
            });
            // Another one with as many digits may be a little wider.
            let card_w = card_w.max((detail_w * 1.05).ceil() + 20.0);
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
                        let title = format!("{:02} · {}", i + 1, info.kind.label());
                        let detail = info.detail();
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
                            text.left_top() + vec2(0.0, 22.0 * card_scale()),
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
                            self.pick_card(i);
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
            let last = self.n() - 1;
            let pair = [0, last].map(|side| {
                // Where the rows are lined up, the region is in another place on each image.
                let region = if self.aligned() {
                    self.bounds_for_pane(i, side)?
                } else {
                    self.bounds(i)
                };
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
            painter.rect_filled(slot, crate::ui::theme::radius::SM, pal.control_group);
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
            painter.rect_stroke(
                slot,
                crate::ui::theme::radius::SM,
                Stroke::new(1.0_f32, side),
                StrokeKind::Inside,
            );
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
    let text = 52.0 * card_scale();
    if thumbnails {
        text + THUMB_H + 6.0
    } else {
        text
    }
}

/// How much bigger the text of a region card, and the card around it, is than at the size
/// the cards were drawn for; never smaller, as the thumbnails keep their size.
fn card_scale() -> f32 {
    crate::ui::theme::ui_scale().max(1.0)
}

/// The height of the list of regions below the images: its caption and a row of cards.
fn region_list_height(thumbnails: bool) -> f32 {
    12.0 + 24.0 * card_scale() + 4.0 + region_card_height(thumbnails) + 6.0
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

/// The most frames of regions drawn in a pane besides the selected one's. Past that the
/// regions are too many to tell apart by their frames, and drawing them would slow every
/// frame: the pixels that differ are tinted instead, at [`MASK_TINT`].
const MAX_REGION_FRAMES: usize = 400;
/// How strongly the pixels that differ are tinted where their regions are too many to frame.
const MASK_TINT: f32 = 0.5;
/// The shortest side, in points, a region's frame is dashed at: a smaller one's dashes would
/// be too few to read as a frame, so it is drawn as a plain line, which costs one shape.
const DASHED_FRAME_MIN: f32 = 18.0;

/// The most length of dashed frames drawn in a pane, in points: about 2,500 dashes. Frames
/// past it are drawn as plain lines.
const DASHED_FRAMES_LENGTH: f32 = 25_000.0;

/// Where the dashed frame round `bounds`, `[x, y, w, h]` in image pixels, is drawn on screen,
/// for an image whose top left corner is at `origin` and shown at `zoom`: [`FRAME_MARGIN`]
/// outside the pixels, so it hides none of them.
fn frame_rect(origin: egui::Pos2, zoom: f32, [x, y, w, h]: [u32; 4]) -> Rect {
    Rect::from_min_size(
        origin + vec2(x as f32, y as f32) * zoom,
        vec2(w as f32, h as f32) * zoom,
    )
    .expand(FRAME_MARGIN)
}

/// The part of `bounds` (`[x, y, w, h]` in the comparison canvas) that lies inside an image of
/// `img_w`×`img_h`, or `None` when none of it does. Used when images are top-left aligned in
/// the canvas (different aspect ratios).
fn clip_bounds([x, y, w, h]: [u32; 4], img_w: u32, img_h: u32) -> Option<[u32; 4]> {
    let x1 = x.saturating_add(w).min(img_w);
    let y1 = y.saturating_add(h).min(img_h);
    let x0 = x.min(img_w);
    let y0 = y.min(img_h);
    if x0 >= x1 || y0 >= y1 {
        None
    } else {
        Some([x0, y0, x1 - x0, y1 - y0])
    }
}

/// Whether every image has the same aspect ratio, so a size difference is a resolution change
/// rather than a crop: frames then scale with each image instead of staying top-left aligned.
fn images_share_aspect(images: &[Arc<RgbaImage>]) -> bool {
    let Some(first) = images.first() else {
        return true;
    };
    if first.width() == 0 || first.height() == 0 {
        return false;
    }
    images.iter().all(|img| {
        if img.width() == 0 || img.height() == 0 {
            return false;
        }
        let a = u64::from(first.width()) * u64::from(img.height());
        let b = u64::from(img.width()) * u64::from(first.height());
        a.abs_diff(b) * 1000 <= a.max(b)
    })
}

fn image_size(img: &RgbaImage) -> (u32, u32) {
    (img.width(), img.height())
}

fn map_coord(v: u32, from: u32, to: u32) -> u32 {
    if from == 0 || from == to {
        v
    } else {
        ((v as u64 * to as u64) / from as u64) as u32
    }
}

fn map_region(b: [u32; 4], from: (u32, u32), to: (u32, u32)) -> [u32; 4] {
    let x2 = map_coord(b[0].saturating_add(b[2]), from.0, to.0);
    let y2 = map_coord(b[1].saturating_add(b[3]), from.1, to.1);
    let x = map_coord(b[0], from.0, to.0);
    let y = map_coord(b[1], from.1, to.1);
    [
        x,
        y,
        x2.saturating_sub(x).max(1),
        y2.saturating_sub(y).max(1),
    ]
}

fn copy_mapped_between(
    images: &mut [Arc<RgbaImage>],
    from: usize,
    to: usize,
    src_region: [u32; 4],
    dst_region: [u32; 4],
) {
    if from < to {
        let (a, b) = images.split_at_mut(to);
        copy_mapped_region(&a[from], Arc::make_mut(&mut b[0]), src_region, dst_region);
    } else {
        let (a, b) = images.split_at_mut(from);
        copy_mapped_region(&b[0], Arc::make_mut(&mut a[to]), src_region, dst_region);
    }
}

fn copy_mapped_region(
    src: &RgbaImage,
    dst: &mut RgbaImage,
    src_region: [u32; 4],
    dst_region: [u32; 4],
) {
    let [sx, sy, sw, sh] = src_region;
    let [dx, dy, dw, dh] = dst_region;
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 {
        return;
    }
    for y in 0..dh {
        for x in 0..dw {
            let px = dx + x;
            let py = dy + y;
            let qx = sx + x * sw / dw;
            let qy = sy + y * sh / dh;
            if qx < src.width() && qy < src.height() && px < dst.width() && py < dst.height() {
                dst.put_pixel(px, py, *src.get_pixel(qx, qy));
            }
        }
    }
}

fn copy_between(
    images: &mut [Arc<RgbaImage>],
    from: usize,
    to: usize,
    region: [u32; 4],
    dest: [u32; 2],
) {
    if from < to {
        let (a, b) = images.split_at_mut(to);
        copy_image_region(&a[from], Arc::make_mut(&mut b[0]), region, dest);
    } else {
        let (a, b) = images.split_at_mut(from);
        copy_image_region(&b[0], Arc::make_mut(&mut a[to]), region, dest);
    }
}

fn copy_image_region(src: &RgbaImage, dst: &mut RgbaImage, region: [u32; 4], to: [u32; 2]) {
    let [x, y, w, h] = region;
    let [tx, ty] = to;
    for dy in 0..h {
        for dx in 0..w {
            let (sx, sy, dx, dy) = (x + dx, y + dy, tx + dx, ty + dy);
            if sx < src.width() && sy < src.height() && dx < dst.width() && dy < dst.height() {
                dst.put_pixel(dx, dy, *src.get_pixel(sx, sy));
            }
        }
    }
}

/// Scales every image to the smallest width and height when they share an aspect ratio and
/// differ in size; otherwise leaves them alone (top-left alignment in the comparison canvas).
fn scale_shared_aspect(mut images: Vec<Arc<RgbaImage>>) -> Vec<Arc<RgbaImage>> {
    if images.len() < 2 || !images_share_aspect(&images) {
        return images;
    }
    let tw = images.iter().map(|i| i.width()).min().unwrap_or(0);
    let th = images.iter().map(|i| i.height()).min().unwrap_or(0);
    if tw == 0 || th == 0 || images.iter().all(|i| i.width() == tw && i.height() == th) {
        return images;
    }
    for img in &mut images {
        if img.width() != tw || img.height() != th {
            let filter = image::imageops::FilterType::Lanczos3;
            *img = Arc::new(image::imageops::resize(&**img, tw, th, filter));
        }
    }
    images
}

/// `bounds` on the comparison canvas, placed on an image of `img_w`×`img_h`. When `map` is
/// false the canvas and the image are the same. When `proportional`, sizes differ only by
/// resolution and the rectangle scales; otherwise it is top-left clipped.
fn bounds_on_image(
    bounds: [u32; 4],
    img_w: u32,
    img_h: u32,
    canvas_w: u32,
    canvas_h: u32,
    map: bool,
    proportional: bool,
) -> Option<[u32; 4]> {
    if !map || (img_w == canvas_w && img_h == canvas_h) {
        return Some(bounds).filter(|b| b[2] > 0 && b[3] > 0);
    }
    if !proportional {
        return clip_bounds(bounds, img_w, img_h);
    }
    if canvas_w == 0 || canvas_h == 0 {
        return None;
    }
    let map_x = |v: u32| {
        ((u64::from(v) * u64::from(img_w) + u64::from(canvas_w) / 2) / u64::from(canvas_w)) as u32
    };
    let map_y = |v: u32| {
        ((u64::from(v) * u64::from(img_h) + u64::from(canvas_h) / 2) / u64::from(canvas_h)) as u32
    };
    let x0 = map_x(bounds[0]).min(img_w);
    let y0 = map_y(bounds[1]).min(img_h);
    let x1 = map_x(bounds[0].saturating_add(bounds[2]))
        .min(img_w)
        .max(x0);
    let y1 = map_y(bounds[1].saturating_add(bounds[3]))
        .min(img_h)
        .max(y0);
    if x0 >= x1 || y0 >= y1 {
        None
    } else {
        Some([x0, y0, x1 - x0, y1 - y0])
    }
}

/// The region whose frame, of `frames` (index, frame on screen), takes a click at `pos`:
/// where frames overlap, the one whose pixels are nearest it.
fn region_at(frames: impl Iterator<Item = (usize, Rect)>, pos: egui::Pos2) -> Option<usize> {
    frames
        .filter(|(_, r)| r.contains(pos))
        .map(|(i, r)| (i, r.shrink(FRAME_MARGIN).distance_to_pos(pos)))
        .fold(None, |best: Option<(usize, f32)>, (i, d)| match best {
            Some((_, bd)) if bd <= d => best,
            _ => Some((i, d)),
        })
        .map(|(i, _)| i)
}

/// Which of the frames `rects` (on screen) to draw in `view`, and whether each is dashed:
/// those in view, dashed while large enough and while their dashes stay few; `None` when
/// more than [`MAX_REGION_FRAMES`] of them are in view.
fn region_frames(rects: impl Iterator<Item = Rect>, view: Rect) -> Option<Vec<(Rect, bool)>> {
    let mut shown = Vec::new();
    let mut dashed_length = 0.0;
    for r in rects.filter(|r| r.intersects(view)) {
        if shown.len() == MAX_REGION_FRAMES {
            return None;
        }
        // Only the part in view is drawn, so only it counts.
        let seen = r.intersect(view);
        let length = 2.0 * (seen.width() + seen.height());
        let dashed = r.width().min(r.height()) >= DASHED_FRAME_MIN
            && dashed_length + length <= DASHED_FRAMES_LENGTH;
        if dashed {
            dashed_length += length;
        }
        shown.push((r, dashed));
    }
    Some(shown)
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

/// Typical corner/edge color of `img`, used to tell content from empty panel when framing.
fn approx_background(img: &RgbaImage) -> [u8; 4] {
    let w = img.width().saturating_sub(1);
    let h = img.height().saturating_sub(1);
    let pts = [(0, 0), (w, 0), (0, h), (w, h), (w / 2, 0), (0, h / 2)];
    let mut sum = [0u32; 4];
    let mut n = 0u32;
    for (x, y) in pts {
        if let Some(p) = img.get_pixel_checked(x, y) {
            for (s, c) in sum.iter_mut().zip(p.0.iter()) {
                *s += u32::from(*c);
            }
            n += 1;
        }
    }
    if n == 0 {
        return [0, 0, 0, 0];
    }
    [
        (sum[0] / n) as u8,
        (sum[1] / n) as u8,
        (sum[2] / n) as u8,
        (sum[3] / n) as u8,
    ]
}

/// Whether `px` reads as empty panel / transparency next to `bg` (not a control or glyph).
fn near_background(px: [u8; 4], bg: [u8; 4]) -> bool {
    if px[3] < 8 {
        return true;
    }
    // Screenshots are opaque; a soft threshold absorbs anti-alias and checker noise.
    const THR: u32 = 48;
    let d = |i: usize| (i32::from(px[i]) - i32::from(bg[i])).unsigned_abs();
    d(0) + d(1) + d(2) <= THR
}

/// The comparison of `images`: their difference, what each region is, and, where their rows
/// are lined up first (`align`, for two images of one width), each image's differing pixels.
fn diff_images(
    images: &[Arc<RgbaImage>],
    threshold: u8,
    block: u32,
    align: bool,
) -> (ImageDiff, Vec<RegionInfo>, Vec<Vec<bool>>) {
    if let (true, [a, b]) = (align, images) {
        if let Some(d) = image_cmp::compare_aligned(a, b, threshold, block) {
            let info = (d.panes.iter().zip(&d.pixels))
                .zip(&d.diff.regions)
                .map(|((pane, &pixels), &bounds)| RegionInfo {
                    kind: match pane {
                        [None, _] => RegionKind::Added,
                        [_, None] => RegionKind::Removed,
                        _ => RegionKind::Changed,
                    },
                    bounds,
                    pane_bounds: pane.to_vec(),
                    pixels,
                })
                .collect();
            let [ma, mb] = d.masks;
            return (d.diff, info, vec![ma, mb]);
        }
    }
    let refs: Vec<&RgbaImage> = images.iter().map(|i| &**i).collect();
    let diff = image_cmp::compare(&refs, threshold, block);
    let info = region_info(images, &diff);
    (diff, info, Vec::new())
}

/// What each region of `diff` is and how many of its pixels differ, from the first image to
/// the last.
fn region_info(images: &[Arc<RgbaImage>], diff: &ImageDiff) -> Vec<RegionInfo> {
    let (Some(first), Some(last)) = (images.first(), images.last()) else {
        return Vec::new();
    };
    let bgs: Vec<[u8; 4]> = images.iter().map(|i| approx_background(i)).collect();
    let shows = |img: &RgbaImage, x, y| img.get_pixel_checked(x, y).is_some_and(|p| p.0[3] > 0);
    let content = |img: &RgbaImage, bg: [u8; 4], x, y| {
        img.get_pixel_checked(x, y)
            .is_some_and(|p| !near_background(p.0, bg))
    };
    let (w, h) = (diff.width, diff.height);
    diff.regions
        .iter()
        .map(|&[x, y, rw, rh]| {
            let (mut pixels, mut added, mut removed) = (0u64, 0u64, 0u64);
            let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
            let mut pane_box: Vec<(u32, u32, u32, u32, bool)> = images
                .iter()
                .map(|_| (u32::MAX, u32::MAX, 0, 0, false))
                .collect();
            let mut first_content = 0u64;
            let mut last_content = 0u64;
            for yy in y..(y + rh).min(h) {
                for xx in x..(x + rw).min(w) {
                    if !diff.mask[(yy as usize) * (w as usize) + xx as usize] {
                        continue;
                    }
                    pixels += 1;
                    (x0, y0, x1, y1) = (x0.min(xx), y0.min(yy), x1.max(xx), y1.max(yy));
                    match (shows(first, xx, yy), shows(last, xx, yy)) {
                        (false, true) => added += 1,
                        (true, false) => removed += 1,
                        _ => {}
                    }
                    if content(first, bgs[0], xx, yy) {
                        first_content += 1;
                    }
                    if content(last, bgs[images.len() - 1], xx, yy) {
                        last_content += 1;
                    }
                    for (pi, img) in images.iter().enumerate() {
                        if !content(img, bgs[pi], xx, yy) {
                            continue;
                        }
                        let (px0, py0, px1, py1, _) = &mut pane_box[pi];
                        *px0 = (*px0).min(xx);
                        *py0 = (*py0).min(yy);
                        *px1 = (*px1).max(xx);
                        *py1 = (*py1).max(yy);
                        pane_box[pi].4 = true;
                    }
                }
            }
            // Prefer opacity-only Added/Removed; for opaque screenshots, content on only one
            // side (icon vs empty panel) is the same idea.
            let kind = if pixels > 0 && added == pixels {
                RegionKind::Added
            } else if pixels > 0 && removed == pixels {
                RegionKind::Removed
            } else if pixels > 0 && first_content == 0 && last_content > 0 {
                RegionKind::Added
            } else if pixels > 0 && last_content == 0 && first_content > 0 {
                RegionKind::Removed
            } else {
                RegionKind::Changed
            };
            let bounds = if pixels > 0 {
                [x0, y0, x1 - x0 + 1, y1 - y0 + 1]
            } else {
                [x, y, rw, rh]
            };
            let pane_bounds = pane_box
                .into_iter()
                .map(|(px0, py0, px1, py1, any)| {
                    if any {
                        Some([px0, py0, px1 - px0 + 1, py1 - py0 + 1])
                    } else {
                        None
                    }
                })
                .collect();
            RegionInfo {
                kind,
                bounds,
                pane_bounds,
                pixels,
            }
        })
        .collect()
}

/// A small picture of `region` of `img` with a little room around it, at most [`THUMB_PX`]
/// across; `None` where the image has nothing there.
fn thumbnail(img: &RgbaImage, [x, y, w, h]: [u32; 4]) -> Option<ColorImage> {
    let pad = (w.max(h) / 8).max(2);
    // Each way at least the room to make [`THUMB_MIN_CROP`] pixels across.
    let (px, py) = (
        pad.max(THUMB_MIN_CROP.saturating_sub(w).div_ceil(2)),
        pad.max(THUMB_MIN_CROP.saturating_sub(h).div_ceil(2)),
    );
    let (x0, y0) = (x.saturating_sub(px), y.saturating_sub(py));
    let x1 = (x + w + px).min(img.width());
    let y1 = (y + h + py).min(img.height());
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

/// Times this view on `a.png` and `b.png` in `dir`, for the benchmarks: loading and comparing,
/// the first frame, which hands the images to the graphics card, and a frame at another zoom.
#[cfg(test)]
pub(crate) fn render_bench(dir: &std::path::Path) -> String {
    use crate::core::bench::spread;
    use std::time::Instant;
    let cfg = Config::default();
    let colors = crate::ui::theme::colors(false);
    let ctx = egui::Context::default();
    let mut time = 0.0;
    let mut paint = |view: &mut ImageView| {
        time += 1.0 / 60.0;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(1280.0, 820.0))),
            time: Some(time),
            ..Default::default()
        };
        let started = Instant::now();
        let mut out = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| view.ui(ui, &cfg, &colors));
        });
        out.textures_delta.clear();
        std::hint::black_box(out.shapes.len());
        started.elapsed()
    };
    let started = Instant::now();
    let paths = vec![dir.join("a.png"), dir.join("b.png")];
    let mut view = ImageView::load(paths, &cfg).unwrap();
    let loaded = started.elapsed().as_secs_f64() * 1000.0;
    let first = paint(&mut view).as_secs_f64() * 1000.0;
    let mut zoomed = Vec::new();
    for i in 0..100 {
        view.zoom_to = Some(0.1 * 1.05_f32.powi(i));
        zoomed.push(paint(&mut view));
    }
    format!(
        "load and compare {loaded:.0} ms, first frame {first:.1} ms, a zoomed frame {}",
        spread(&mut zoomed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let images = [Arc::new(a), Arc::new(b)];
        let diff = image_cmp::compare(&[&images[0], &images[1]], 0, 8);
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
        // A region of a pixel or two is shown with what is round it.
        let t = thumbnail(&images[1], [20, 4, 1, 1]).unwrap();
        assert_eq!(t.size, [THUMB_MIN_CROP as usize + 1, 8]);
        assert!(thumbnail(&images[1], [100, 100, 4, 4]).is_none());
    }

    /// A click on a region's card selects it, and a second click on the same card unselects
    /// it; a click on another card selects that one instead.
    #[test]
    fn a_second_click_on_a_card_unselects_its_region() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..2u8)
            .map(|i| {
                let path = dir.path().join(format!("{i}.png"));
                let mut img = RgbaImage::from_pixel(64, 8, image::Rgba([0, 0, 0, 255]));
                if i == 1 {
                    img.put_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
                    img.put_pixel(60, 1, image::Rgba([255, 0, 0, 255]));
                }
                img.save(&path).unwrap();
                path
            })
            .collect();
        let mut v = ImageView::load(paths, &Config::default()).unwrap();
        assert_eq!(v.diff.regions.len(), 2);
        v.pick_card(0);
        assert_eq!((v.cur, v.handles_escape()), (Some(0), true));
        v.pick_card(1);
        assert_eq!(v.cur, Some(1));
        v.pick_card(1);
        assert_eq!((v.cur, v.listed, v.handles_escape()), (None, None, false));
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

    /// Dragging, scrolling and zooming never take an image out of the view: a large one keeps
    /// covering it, a small one stays centered in it.
    #[test]
    fn images_stay_in_the_view_however_they_are_moved() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..2u8)
            .map(|i| {
                let path = dir.path().join(format!("{i}.png"));
                RgbaImage::from_pixel(100, 50, image::Rgba([i * 200, 0, 0, 255]))
                    .save(&path)
                    .unwrap();
                path
            })
            .collect();
        let mut v = ImageView::load(paths, &Config::default()).unwrap();
        let view = vec2(200.0, 200.0);
        let img = vec2(100.0, 50.0);

        // Zoomed in to 400 x 200 on a 200 x 200 view: wider than the view, as tall as it.
        v.zoom = 4.0;
        v.offsets = vec![vec2(500.0, -900.0), vec2(-500.0, 900.0)];
        v.clamp_offsets(view, img);
        assert_eq!(v.offsets, [vec2(0.0, 0.0), vec2(-200.0, 0.0)]);

        // Zoomed out to 50 x 25: centered, wherever it was moved.
        v.zoom = 0.5;
        v.offsets = vec![vec2(-30.0, 400.0), vec2(60.0, 70.0)];
        v.clamp_offsets(view, img);
        assert_eq!(v.offsets, [vec2(75.0, 88.0); 2]);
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

    /// Screenshots at another resolution are scaled to compare. Changed regions are not framed
    /// (reflow puts unrelated controls under the same coordinates); the pixel mask shows every
    /// differing pixel instead. Added/removed still frame.
    #[test]
    fn different_size_screenshots_use_mask_not_changed_frames() {
        let bg = image::Rgba([240, 240, 245, 255]);
        let ink = image::Rgba([40, 40, 45, 255]);
        let mut small = RgbaImage::from_pixel(64, 40, bg);
        let mut large = RgbaImage::from_pixel(128, 80, bg);
        for dy in 0..4 {
            for dx in 0..4 {
                small.put_pixel(10 + dx, 10 + dy, ink);
                large.put_pixel(22 + dx, 22 + dy, ink);
            }
        }
        for dy in 0..3 {
            for dx in 0..3 {
                large.put_pixel(100 + dx, 60 + dy, ink);
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("a.png"), dir.path().join("b.png")];
        small.save(&paths[0]).unwrap();
        large.save(&paths[1]).unwrap();
        let mut v = ImageView::load(paths.to_vec(), &Config::default()).unwrap();
        assert!(v.sizes_differed);
        assert!(v.uses_diff_mask());
        assert!(v.diff.diff_pixels > 0);
        v.refresh_pictures();
        assert!(
            !v.mask_pictures.is_empty(),
            "size mismatch must build the pixel mask"
        );
        assert!(
            v.region_info.iter().any(|r| r.kind == RegionKind::Changed),
            "expected a changed region from the shifted ink"
        );
        assert!(
            v.region_info.iter().any(|r| r.kind == RegionKind::Added),
            "expected an added region from large-only ink: {:?}",
            v.region_info.iter().map(|r| r.kind).collect::<Vec<_>>()
        );
        for (i, r) in v.region_info.iter().enumerate() {
            match r.kind {
                RegionKind::Changed => assert!(!v.frames_region(i), "changed must not frame"),
                RegionKind::Added | RegionKind::Removed => {
                    assert!(v.frames_region(i), "{:?} should still frame", r.kind)
                }
            }
        }
    }

    /// When a control moves between sides, each pane's frame of a region goes round what that
    /// pane shows of it; a pane that shows only background there frames the pixels that
    /// differ, so both panes frame every region.
    #[test]
    fn side_by_side_frames_hug_each_panes_content_and_frame_both_panes() {
        let bg = image::Rgba([240, 240, 245, 255]);
        let ink = image::Rgba([40, 40, 45, 255]);
        let mut a = RgbaImage::from_pixel(64, 32, bg);
        let mut b = RgbaImage::from_pixel(64, 32, bg);
        // Icon on the left image only, and another on the right image only — same connected
        // difference region once blocks join, but each pane should frame just its ink.
        for dy in 0..4 {
            for dx in 0..4 {
                a.put_pixel(8 + dx, 8 + dy, ink);
                b.put_pixel(40 + dx, 8 + dy, ink);
            }
        }
        let images = [Arc::new(a), Arc::new(b)];
        let diff = image_cmp::compare(&[&images[0], &images[1]], 0, 8);
        let info = region_info(&images, &diff);
        assert!(!info.is_empty());
        // Shared bounds cover both icons; per-pane bounds stay on that pane's ink.
        let left = info.iter().find_map(|r| r.pane_bounds[0]).unwrap();
        let right = info.iter().find_map(|r| r.pane_bounds[1]).unwrap();
        assert!(left[0] < 20, "left frame {left:?}");
        assert!(right[0] > 30, "right frame {right:?}");
        // A pane with only background in a region has no box of its own.
        let only_left = info
            .iter()
            .any(|r| r.pane_bounds[0].is_some() && r.pane_bounds[1].is_none());
        let only_right = info
            .iter()
            .any(|r| r.pane_bounds[1].is_some() && r.pane_bounds[0].is_none());
        assert!(
            only_left && only_right,
            "expected one-sided frames, got {:?}",
            info.iter()
                .map(|r| (r.kind, r.pane_bounds.clone()))
                .collect::<Vec<_>>()
        );
        // Yet both panes frame every region: one without a box of its own frames the pixels
        // that differ.
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = images
            .iter()
            .enumerate()
            .map(|(i, img)| {
                let path = dir.path().join(format!("{i}.png"));
                img.save(&path).unwrap();
                path
            })
            .collect();
        let v = ImageView::load(paths, &Config::default()).unwrap();
        for i in 0..v.diff.regions.len() {
            for pane in 0..2 {
                let b = v.bounds_for_pane(i, pane).expect("framed on both panes");
                match v.region_info[i].pane_bounds[pane] {
                    Some(own) => assert_eq!(b, own),
                    None => assert_eq!(b, v.bounds(i)),
                }
            }
        }
    }

    /// Screenshots of the same window at another width share an aspect ratio and are scaled to
    /// one size before they are compared, so a marker sits on the same control on every side.
    #[test]
    fn same_aspect_images_are_scaled_to_one_size_before_compare() {
        let small = RgbaImage::from_pixel(128, 82, image::Rgba([10, 20, 30, 255]));
        let large = RgbaImage::from_pixel(256, 164, image::Rgba([10, 20, 30, 255]));
        let scaled = scale_shared_aspect(vec![small.into(), large.into()]);
        assert_eq!(scaled[0].dimensions(), (128, 82));
        assert_eq!(scaled[1].dimensions(), (128, 82));
        // A crop (different aspect) is left alone: top-left alignment keeps its pixels.
        let icon = RgbaImage::from_pixel(32, 32, image::Rgba([0, 0, 0, 255]));
        let wide = RgbaImage::from_pixel(64, 32, image::Rgba([0, 0, 0, 255]));
        let left = scale_shared_aspect(vec![icon.into(), wide.into()]);
        assert_eq!(left[0].dimensions(), (32, 32));
        assert_eq!(left[1].dimensions(), (64, 32));
    }

    /// A side-by-side pane of a smaller image keeps frames inside that image: the comparison
    /// canvas is the union of sizes. Same aspect (another resolution of the same picture) scales
    /// the frame; a different aspect clips top-left.
    #[test]
    fn frames_on_a_smaller_side_stay_inside_its_image() {
        assert_eq!(
            clip_bounds([0, 0, 1600, 1025], 1280, 820),
            Some([0, 0, 1280, 820])
        );
        assert_eq!(clip_bounds([1400, 100, 50, 50], 1280, 820), None);
        assert_eq!(
            clip_bounds([1200, 800, 100, 100], 1280, 820),
            Some([1200, 800, 80, 20])
        );
        // 1280×820 and 1600×1025 share an aspect: a canvas-wide region maps onto the whole
        // smaller image, and a chrome box scales with it.
        assert!(images_share_aspect(&[
            RgbaImage::new(1280, 820).into(),
            RgbaImage::new(1600, 1025).into(),
        ]));
        assert_eq!(
            bounds_on_image([0, 0, 1600, 1025], 1280, 820, 1600, 1025, true, true),
            Some([0, 0, 1280, 820])
        );
        assert_eq!(
            bounds_on_image([250, 12, 100, 20], 1280, 820, 1600, 1025, true, true),
            Some([200, 10, 80, 16])
        );
        // Different aspect: top-left clip, no scale.
        assert!(!images_share_aspect(&[
            RgbaImage::new(100, 100).into(),
            RgbaImage::new(200, 100).into(),
        ]));
        assert_eq!(
            bounds_on_image([150, 0, 50, 50], 100, 100, 200, 100, true, false),
            None
        );
        let origin = egui::pos2(0.0, 0.0);
        let zoom = 0.5;
        let mapped =
            bounds_on_image([0, 0, 1600, 1025], 1280, 820, 1600, 1025, true, true).unwrap();
        let frame = frame_rect(origin, zoom, mapped);
        let image = Rect::from_min_size(origin, vec2(1280.0, 820.0) * zoom);
        assert!(
            image.expand(FRAME_MARGIN + 0.01).contains_rect(frame),
            "frame {frame:?} left the image {image:?}"
        );
    }

    /// A region's frame goes round the pixels that differ, not the whole blocks they are in,
    /// with a little room outside them at any zoom.
    #[test]
    fn region_frames_hug_the_pixels_that_differ() {
        let clear = image::Rgba([0, 0, 0, 0]);
        let red = image::Rgba([255, 0, 0, 255]);
        let a = RgbaImage::from_pixel(64, 64, clear);
        let mut b = a.clone();
        // Two pixels apart in one 32-pixel block: the region is the block, the frame theirs.
        b.put_pixel(5, 6, red);
        b.put_pixel(9, 7, red);
        let images = [Arc::new(a), Arc::new(b)];
        let diff = image_cmp::compare(&[&images[0], &images[1]], 0, 32);
        assert_eq!(diff.regions, [[0, 0, 32, 32]]);
        let info = region_info(&images, &diff);
        assert_eq!(info[0].bounds, [5, 6, 5, 2]);
        for zoom in [0.5, 1.0, 8.0] {
            let r = frame_rect(egui::pos2(10.0, 20.0), zoom, info[0].bounds);
            let pixels = Rect::from_min_size(
                egui::pos2(10.0 + 5.0 * zoom, 20.0 + 6.0 * zoom),
                vec2(5.0, 2.0) * zoom,
            );
            assert_eq!(r, pixels.expand(FRAME_MARGIN));
        }
    }

    /// A click inside frames that overlap selects the region whose pixels are nearest it, and
    /// a click outside every frame none.
    #[test]
    fn a_click_picks_the_nearest_of_overlapping_frames() {
        let frame = |x: f32| Rect::from_min_size(pos2(x, 0.0), vec2(4.0, 4.0)).expand(FRAME_MARGIN);
        let frames = || [(0, frame(0.0)), (1, frame(6.0))].into_iter();
        // Both frames take x = 5: region 0's pixels end at 4, region 1's begin at 6.
        assert!(frame(0.0).contains(pos2(5.5, 2.0)) && frame(6.0).contains(pos2(5.5, 2.0)));
        assert_eq!(region_at(frames(), pos2(5.5, 2.0)), Some(1));
        assert_eq!(region_at(frames(), pos2(4.5, 2.0)), Some(0));
        assert_eq!(region_at(frames(), pos2(7.0, 2.0)), Some(1));
        assert_eq!(region_at(frames(), pos2(50.0, 2.0)), None);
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

    /// The picture of the pixels that differ, tinted where regions are too many to frame, is
    /// made only for a comparison with that many regions.
    #[test]
    fn the_pixel_mask_is_made_only_for_too_many_regions() {
        let dir = tempfile::tempdir().unwrap();
        let load = |dots: u32| {
            let paths: Vec<_> = (0..2u8)
                .map(|i| {
                    let path = dir.path().join(format!("{dots}_{i}.png"));
                    let mut img = RgbaImage::from_pixel(512, 512, image::Rgba([0, 0, 0, 255]));
                    for d in (0..dots).filter(|_| i == 1) {
                        // One pixel in every other block: no two regions touch.
                        let (bx, by) = (d % 32 * 2, d / 32 * 2);
                        img.put_pixel(bx * 8, by * 8, image::Rgba([255, 0, 0, 255]));
                    }
                    img.save(&path).unwrap();
                    path
                })
                .collect();
            // Blocks of 8 pixels, set: the automatic size would join the dots.
            let cfg = Config {
                image_block: 8,
                ..Config::default()
            };
            ImageView::load(paths, &cfg).unwrap()
        };
        let mut few = load(3);
        few.refresh_pictures();
        assert!(few.mask_pictures.is_empty());
        let mut many = load(MAX_REGION_FRAMES as u32 + 1);
        assert_eq!(many.diff.regions.len(), MAX_REGION_FRAMES + 1);
        many.refresh_pictures();
        assert!(!many.mask_pictures.is_empty());
    }

    /// The graphics layer ends the program for a texture with a side over the card's limit, so an
    /// image longer than that, such as a picture of a whole page, is drawn from smaller ones.
    #[test]
    fn an_image_longer_than_the_graphics_card_takes_is_drawn_in_every_mode() {
        let dir = tempfile::tempdir().unwrap();
        let paths = [dir.path().join("a.png"), dir.path().join("b.png")];
        for (path, height) in paths.iter().zip([20_000, 20_010]) {
            let shade = |x, y| image::Rgba([(x * 3) as u8, (y / 9) as u8, height as u8, 255]);
            let image = RgbaImage::from_fn(40, height, shade);
            image.save(path).unwrap();
        }
        let (cfg, colors) = (Config::default(), crate::ui::theme::colors(false));
        let mut v = ImageView::load(paths.to_vec(), &cfg).unwrap();
        assert!(v.uses_diff_mask());
        let ctx = egui::Context::default();
        let mut time = 0.0;
        for mode in [
            ImgMode::SideBySide,
            ImgMode::Overlay,
            ImgMode::Swipe,
            ImgMode::Blink,
            ImgMode::Difference,
        ] {
            v.mode = mode;
            for zoom in [None, Some(0.3), Some(1.0), Some(4.0)] {
                v.zoom_to = zoom;
                let mut drawn = 0;
                for _ in 0..2 {
                    time += 0.1;
                    let input = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(
                            egui::Pos2::ZERO,
                            vec2(1280.0, 820.0),
                        )),
                        max_texture_side: Some(2048),
                        time: Some(time),
                        ..Default::default()
                    };
                    let mut out = ctx.run_ui(input, |ui| {
                        egui::CentralPanel::default().show(ui, |ui| v.ui(ui, &cfg, &colors));
                    });
                    for deltas in out.textures_delta.set.values() {
                        for delta in deltas {
                            let size = delta.image.size();
                            assert!(size[0].max(size[1]) <= 2048, "{size:?}");
                        }
                    }
                    out.textures_delta.clear();
                    let mesh = |s: &&egui::epaint::ClippedShape| {
                        matches!(&s.shape, egui::Shape::Mesh(m)
                            if m.texture_id != egui::TextureId::default())
                    };
                    drawn = out.shapes.iter().filter(mesh).count();
                }
                assert!(drawn > 0, "nothing drawn at {zoom:?}");
            }
        }
    }

    /// With the setting on, two images whose rows moved are lined up: images of different
    /// heights are not taken for a reflowed layout, each region is framed where it is on each
    /// image, and a region is copied between those places.
    #[test]
    fn lined_up_rows_frame_each_image_in_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let a = RgbaImage::from_fn(32, 64, |x, y| {
            image::Rgba([(y * 3) as u8, (x * 5) as u8, 0, 255])
        });
        let mut b = RgbaImage::new(32, 58);
        for y in 0..58 {
            let from = if y < 4 { y } else { y + 6 };
            for x in 0..32 {
                b.put_pixel(x, y, *a.get_pixel(x, from));
            }
        }
        b.put_pixel(20, 40, image::Rgba([1, 2, 3, 255]));
        let paths: Vec<_> = [a, b]
            .iter()
            .enumerate()
            .map(|(i, img)| {
                let path = dir.path().join(format!("{i}.png"));
                img.save(&path).unwrap();
                path
            })
            .collect();
        let cfg = Config {
            image_align_rows: true,
            ..Config::default()
        };
        let mut v = ImageView::load(paths.clone(), &cfg).unwrap();
        assert!(v.aligned() && v.sizes_differed);
        assert_eq!(v.diff.regions.len(), 2);
        let (rows, pixel) = (0, 1);
        assert_eq!(v.region_info[rows].kind, RegionKind::Removed);
        assert_eq!(v.region_info[pixel].kind, RegionKind::Changed);
        assert!(v.frames_region(pixel), "not taken for a reflowed layout");
        assert_eq!(v.bounds_for_pane(pixel, 0), Some([20, 46, 1, 1]));
        assert_eq!(v.bounds_for_pane(pixel, 1), Some([20, 40, 1, 1]));
        // Copied from where it is on the left to where it is on the right.
        v.cur = Some(pixel);
        v.copy_current(true);
        assert_eq!(v.images[1].get_pixel(20, 40), v.images[0].get_pixel(20, 46));
        assert_eq!(v.diff.regions.len(), 1);
        // Rows only the left image has are nowhere on the right to copy to.
        v.cur = Some(0);
        v.copy_current(true);
        assert_eq!(v.status, tr("img.copy_aligned"));
        // Off, the same images are compared where their pixels are.
        let v = ImageView::load(paths, &Config::default()).unwrap();
        assert!(!v.aligned());
    }

    /// Everything below a change moved, as in two screenshots of a window whose menu bar
    /// changed height: that region covers most of the image, and a frame round it would run
    /// along the image's edges. Its pixels are tinted instead; a small region keeps its frame.
    #[test]
    fn a_region_over_much_of_the_image_is_tinted_not_framed() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..2u8)
            .map(|i| {
                let path = dir.path().join(format!("{i}.png"));
                let mut img = RgbaImage::from_pixel(256, 256, image::Rgba([0, 0, 0, 255]));
                if i == 1 {
                    // A dot apart from the rest, and the whole lower half moved.
                    img.put_pixel(200, 10, image::Rgba([255, 0, 0, 255]));
                    for y in 128..256 {
                        for x in 0..256 {
                            img.put_pixel(x, y, image::Rgba([(x + y) as u8, 0, 0, 255]));
                        }
                    }
                }
                img.save(&path).unwrap();
                path
            })
            .collect();
        let mut v = ImageView::load(paths, &Config::default()).unwrap();
        assert_eq!(v.diff.regions.len(), 2);
        let (dot, half) = (0, 1);
        assert!(v.frames_region(dot) && !v.covers_image(dot));
        assert!(v.covers_image(half) && !v.frames_region(half));
        assert!(v.tints_pixels());
        // The other modes show the images, or their difference, untinted.
        for mode in [
            ImgMode::Overlay,
            ImgMode::Swipe,
            ImgMode::Blink,
            ImgMode::Difference,
        ] {
            v.mode = mode;
            assert!(!v.tints_pixels());
        }
        v.mode = ImgMode::SideBySide;
        v.refresh_pictures();
        assert!(!v.mask_pictures.is_empty(), "the moved half is tinted");
    }

    /// Frames are drawn only in view, dashed only where large enough, and not at all when
    /// there are too many to draw quickly or tell apart.
    #[test]
    fn region_frames_stay_few_enough_to_draw_quickly() {
        let view = Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0));
        let big = Rect::from_min_size(pos2(10.0, 10.0), vec2(100.0, 40.0));
        let small = Rect::from_min_size(pos2(200.0, 10.0), vec2(8.0, 30.0));
        let away = Rect::from_min_size(pos2(900.0, 10.0), vec2(100.0, 40.0));
        assert_eq!(
            region_frames([big, small, away].into_iter(), view).unwrap(),
            [(big, true), (small, false)]
        );
        let tiny = |i: usize| {
            Rect::from_min_size(
                pos2((i % 100) as f32 * 8.0, (i / 100) as f32 * 8.0),
                vec2(6.0, 6.0),
            )
        };
        assert_eq!(
            region_frames((0..MAX_REGION_FRAMES).map(tiny), view).map(|f| f.len()),
            Some(MAX_REGION_FRAMES)
        );
        // Too many to frame: the pixels are tinted instead.
        assert!(region_frames((0..MAX_REGION_FRAMES + 1).map(tiny), view).is_none());
        // Many out of view do not count.
        let many = (0..10_000).map(|_| away).chain([big]);
        assert_eq!(region_frames(many, view).unwrap(), [(big, true)]);
        // Large frames are dashed only up to a total length; the rest are plain.
        let whole = view.shrink(1.0);
        let frames = region_frames((0..30).map(|_| whole), view).unwrap();
        let dashed = frames.iter().filter(|(_, d)| *d).count();
        assert!(dashed > 0 && dashed < 30, "{dashed}");
        assert!(dashed as f32 * 2.0 * (whole.width() + whole.height()) <= DASHED_FRAMES_LENGTH);
    }

    /// Two drawings are compared at one scale, by their pixels, and say their own size. They are
    /// changed as text only, so no copy and no save writes pixels to them.
    #[test]
    fn svg_files_are_compared_as_drawings_and_not_changed() {
        let dir = tempfile::tempdir().unwrap();
        let file = |name: &str, size: &str, body: &str| {
            let path = dir.path().join(name);
            let head = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 16""#;
            std::fs::write(&path, format!("{head} {size}>{body}</svg>")).unwrap();
            path
        };
        let own = r#"width="32" height="16""#;
        let square = r##"<rect x="4" y="4" width="8" height="8" fill="#c83c32"/>"##;
        let a = file("a.svg", own, "");
        let b = file("b.svg", own, square);
        let load = |paths: &[&PathBuf]| {
            let paths = paths.iter().map(|p| p.to_path_buf()).collect();
            ImageView::load(paths, &Config::default()).unwrap()
        };
        let mut v = load(&[&a, &b]);
        assert_eq!(v.drawn_scale(), Some(64.0));
        assert_eq!(v.images[0].dimensions(), (2048, 1024));
        assert_eq!(v.own_size(0).as_deref(), Some("32×16"));
        assert_eq!(v.diff.diff_pixels, 512 * 512);
        assert_eq!(
            (v.region_info.len(), v.bounds(0)),
            (1, [256, 256, 512, 512])
        );
        v.first_diff();
        for to_right in [true, false] {
            v.copy_current(to_right);
            assert!(!v.is_modified() && v.undo.is_empty());
            assert!(v.status.contains(tr("cmd.compare_as")), "{}", v.status);
        }
        v.preview = true;
        v.copy_current(true);
        assert_eq!(v.status, tr("msg.preview_read_only"));
        // As the result of a merge, an SVG file is not written either, but a picture is.
        for (name, written) in [("out.svg", false), ("out.png", true)] {
            let out = dir.path().join(name);
            let mut v = load(&[&a, &b]);
            v.redirect_output(&out);
            assert_eq!(v.save().is_ok(), written);
            assert_eq!(out.exists(), written);
        }

        // The same drawing at twice the size is another image, which says so in its own terms.
        let twice = file("twice.svg", r#"width="64" height="32""#, square);
        let v = load(&[&b, &twice]);
        assert_eq!(v.differences(9)[0], "32×16 ↔ 64×32");
        // Next to a picture, a drawing has the size it gives itself.
        let picture = dir.path().join("c.png");
        RgbaImage::new(32, 16).save(&picture).unwrap();
        let v = load(&[&b, &picture]);
        assert_eq!((v.drawn_scale(), v.diff.diff_pixels), (None, 64));

        let linked = file(
            "linked.svg",
            own,
            r#"<image href="../x.png" width="9" height="9"/>"#,
        );
        assert_eq!(load(&[&a, &linked]).left_out(), ["../x.png"]);
        std::fs::write(&linked, "<svg").unwrap();
        let error = ImageView::load(vec![a, linked], &Config::default()).err();
        assert!(error.unwrap().to_string().contains("linked.svg: "));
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

    /// Copying a region to the other image copies the pixels in its frame, not the rest of
    /// its blocks, where pixels too little apart to count as different keep their own colors.
    #[test]
    fn copying_a_region_copies_what_its_frame_shows() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = (0..2u8)
            .map(|i| {
                let path = dir.path().join(format!("{i}.png"));
                let mut img = RgbaImage::from_pixel(8, 8, image::Rgba([100, 100, 100, 255]));
                if i == 1 {
                    img.put_pixel(2, 3, image::Rgba([255, 0, 0, 255]));
                    // Under the threshold: in the same block, but not a difference.
                    img.put_pixel(6, 6, image::Rgba([105, 100, 100, 255]));
                }
                img.save(&path).unwrap();
                path
            })
            .collect();
        let cfg = Config {
            image_threshold: 10,
            ..Config::default()
        };
        let mut v = ImageView::load(paths, &cfg).unwrap();
        v.first_diff();
        assert_eq!(v.bounds(0), [2, 3, 1, 1]);
        v.copy_current(false);
        assert_eq!(v.images[0].get_pixel(2, 3).0, [255, 0, 0, 255]);
        assert_eq!(v.images[0].get_pixel(6, 6).0, [100, 100, 100, 255]);
        assert!(v.diff.regions.is_empty());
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

    #[test]
    fn copying_onto_a_larger_result_covers_the_saved_image() {
        let dir = tempfile::tempdir().unwrap();
        let png = |name: &str, w: u32, h: u32, color: [u8; 4]| {
            let path = dir.path().join(name);
            RgbaImage::from_pixel(w, h, image::Rgba(color))
                .save(&path)
                .unwrap();
            path
        };
        let paths = vec![
            png("left.png", 2, 2, [255, 0, 0, 255]),
            png("base.png", 4, 4, [0, 255, 0, 255]),
            png("right.png", 2, 2, [0, 0, 255, 255]),
        ];
        let out = dir.path().join("merged.png");
        let mut v = ImageView::load(paths, &Config::default()).unwrap();
        v.redirect_output(&out);
        v.first_diff();
        v.copy_current(true);
        v.save().unwrap();
        let saved = image::open(&out).unwrap().to_rgba8();
        assert_eq!((saved.width(), saved.height()), (4, 4));
        assert_eq!(saved.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(
            saved.get_pixel(3, 3).0,
            [255, 0, 0, 255],
            "copying the shown region must cover the saved result"
        );
    }

    #[test]
    fn a_mergetool_save_keeps_the_result_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let png = |name: &str, w: u32, h: u32, color: [u8; 4]| {
            let path = dir.path().join(name);
            RgbaImage::from_pixel(w, h, image::Rgba(color))
                .save(&path)
                .unwrap();
            path
        };
        let paths = vec![
            png("left.png", 2, 2, [255, 0, 0, 255]),
            png("base.png", 4, 4, [0, 255, 0, 255]),
            png("right.png", 2, 2, [0, 0, 255, 255]),
        ];
        let out = dir.path().join("merged.png");
        let mut v = ImageView::load(paths, &Config::default()).unwrap();
        v.redirect_output(&out);
        v.save().unwrap();
        let saved = image::open(&out).unwrap();
        assert_eq!(
            (saved.width(), saved.height()),
            (4, 4),
            "a mergetool save must not downscale the result"
        );
    }

    /// As for binary files: here the name has no ending that says what kind of image to write.
    #[test]
    fn a_result_that_could_not_be_saved_is_asked_for_again() {
        let (dir, mut v, paths, out) = mergetool_images();
        v.paths[1] = paths[1].clone();
        v.merge_output = false;
        v.output_pending = false;
        v.ask_result = true;
        v.first_diff();
        v.copy_current(true);
        assert!(v.result_unsaved());
        crate::ui::file_dialog::answer_save(&dir.path().join("merged"));
        assert!(v.save().is_err());
        assert!(v.result_unsaved() && v.paths[1] == paths[1]);
        crate::ui::file_dialog::answer_save(&out);
        v.save().unwrap();
        assert!(!v.result_unsaved() && v.paths[1] == out && out.is_file());
    }

    fn mergetool_images() -> (
        tempfile::TempDir,
        ImageView,
        Vec<std::path::PathBuf>,
        std::path::PathBuf,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let png = |name: &str, color: [u8; 4]| {
            let path = dir.path().join(name);
            RgbaImage::from_pixel(2, 2, image::Rgba(color))
                .save(&path)
                .unwrap();
            path
        };
        let paths = vec![
            png("left.png", [255, 0, 0, 255]),
            png("base.png", [0, 255, 0, 255]),
            png("right.png", [0, 0, 255, 255]),
        ];
        let out = dir.path().join("merged.png");
        let mut v = ImageView::load(paths.clone(), &Config::default()).unwrap();
        v.read_only = vec![true, false, true];
        v.redirect_output(&out);
        (dir, v, paths, out)
    }

    #[test]
    fn a_mergetool_save_of_the_untouched_base_is_not_finalized() {
        let (_dir, mut v, paths, out) = mergetool_images();
        let base_before = std::fs::read(&paths[1]).unwrap();
        v.save().unwrap();
        assert!(out.is_file());
        assert_eq!(std::fs::read(&paths[1]).unwrap(), base_before);
        assert_eq!(
            image::open(&out).unwrap().to_rgba8().get_pixel(0, 0).0,
            [0, 255, 0, 255]
        );
        assert!(
            !crate::core::merge_session::is_finalized(&out),
            "saving the base unchanged must leave the merge unresolved"
        );
        v.first_diff();
        v.copy_current(true);
        v.save().unwrap();
        assert_eq!(
            image::open(&out).unwrap().to_rgba8().get_pixel(0, 0).0,
            [255, 0, 0, 255]
        );
        assert_eq!(std::fs::read(&paths[1]).unwrap(), base_before);
        assert!(crate::core::merge_session::is_finalized(&out));
    }

    #[test]
    fn a_later_save_does_not_finalize_a_replaced_result() {
        let (_dir, mut v, _paths, out) = mergetool_images();
        v.first_diff();
        v.copy_current(true);
        v.save().unwrap();
        assert!(crate::core::merge_session::is_finalized(&out));
        RgbaImage::from_pixel(2, 2, image::Rgba([9, 9, 9, 255]))
            .save(&out)
            .unwrap();
        assert!(!crate::core::merge_session::is_finalized(&out));
        v.save().unwrap();
        assert!(
            !crate::core::merge_session::is_finalized(&out),
            "a save that did not rewrite the result must not finalize replaced bytes"
        );
    }

    #[test]
    fn undoing_a_mergetool_edit_still_leaves_the_unwritten_output() {
        let (_dir, mut v, _paths, out) = mergetool_images();
        v.first_diff();
        v.copy_current(true);
        v.undo();
        assert!(v.is_modified(), "the output file has not been written yet");
        v.save().unwrap();
        assert!(out.is_file(), "save must still write the mergetool output");
        assert!(!v.is_modified());
    }

    #[test]
    fn a_mergetool_save_stays_a_draft_when_another_input_changed() {
        let (_dir, mut v, paths, out) = mergetool_images();
        v.first_diff();
        v.copy_current(true);
        RgbaImage::from_pixel(2, 2, image::Rgba([1, 2, 3, 255]))
            .save(&paths[2])
            .unwrap();
        v.save().unwrap();
        assert!(
            !crate::core::merge_session::is_finalized(&out),
            "an input changed outside the save must leave the merge unresolved"
        );
    }
}
