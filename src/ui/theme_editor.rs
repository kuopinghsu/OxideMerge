//! The theme editor dialog changes the colors of the light and
//! dark appearances, seen at once in the whole application and in a sample compare, and exports
//! and imports them as theme files (see [`crate::ui::theme_file`]). It edits the dialog's copy of
//! the settings, which the application shows while the dialog is open. OK accepts the edits,
//! and Cancel restores the previous colors.

use crate::config::{Config, ThemeMode};
use crate::i18n::{tr, trf};
use crate::ui::file_dialog::Ask;
use crate::ui::theme::{self, Colors};
use crate::ui::theme_contrast::{self, Issue, Slot};
use crate::ui::theme_file::{
    self, CustomTheme, Format, Imported, Overrides, Section, DIFF_KEYS, SYNTAX_KEYS, UI_KEYS,
};
use crate::ui::theme_folder;
use crate::ui::theme_import;
use crate::ui::theme_labels;
use crate::ui::widgets::{self, pal, Icon};
use egui::{Color32, FontId, Rect, RichText, Sense, Vec2};
use std::collections::{HashMap, HashSet};

/// The editor's state while its dialog is open.
pub struct ThemeEditor {
    /// Whether the dark appearance is edited, rather than the light one.
    dark: bool,
    section: Section,
    search: String,
    /// An explicit preview choice for this editor session, otherwise follow the window height.
    preview_open: Option<bool>,
    /// Sections whose list scroll state has been initialized for this session.
    shown_sections: HashSet<Section>,
    /// Hex fields being typed in, by appearance (dark or not) and `section.key`, until they lose
    /// the focus.
    typing: HashMap<(bool, String), String>,
    /// The outcome of the last import or export, and whether it is an error.
    message: Option<(bool, String)>,
    /// Set when a code that can't be read was left in this click or key press, so that OK,
    /// clicked in the same click, keeps the dialog open with the message rather than close
    /// over it.
    unseen_error: bool,
    /// The theme files of the themes folder, listed when the editor opens, when the list of
    /// themes is opened and after an export.
    folder: Vec<theme_folder::Entry>,
    /// A syntax color being dragged in its picker, by appearance (dark or not) and key: put in
    /// place once it is let go, as every syntax color changed highlights all open files again.
    dragged_syntax: Option<(bool, String, [u8; 4])>,
    /// The entry of the list of themes last loaded, marked in the list.
    loaded: Option<Loaded>,
    /// The swatches of the entries of the list of themes, by entry and appearance, made once.
    swatches: HashMap<(Loaded, bool), Vec<Color32>>,
    /// Only the colors set in the theme are listed.
    changed_only: bool,
    /// Only the colors hard to read on what they are drawn on are listed.
    low_contrast_only: bool,
    /// The colors listed as hard to read since that filter was chosen, by appearance (dark or
    /// not): they stay listed once they read well, so a color being fixed doesn't leave the
    /// list, and its picker, as it is changed.
    low_contrast_kept: HashSet<(bool, Slot)>,
    /// What the preview shows.
    sample: Sample,
}

/// What the editor's preview shows: a text compare, a folder compare or a table compare.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sample {
    Text,
    Folder,
    Table,
}

/// An entry of the list of themes: a ready-made theme, or a theme file of the folder by name.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Loaded {
    Preset(usize),
    File(String),
    Previous,
}

impl ThemeEditor {
    /// Opens the editor on the appearance in use.
    pub fn new(cfg: &Config) -> Self {
        ThemeEditor {
            dark: cfg.dark_mode,
            section: Section::Ui,
            search: String::new(),
            preview_open: None,
            shown_sections: HashSet::new(),
            typing: HashMap::new(),
            message: None,
            unseen_error: false,
            folder: folder_themes(),
            dragged_syntax: None,
            loaded: None,
            swatches: HashMap::new(),
            changed_only: false,
            low_contrast_only: false,
            low_contrast_kept: HashSet::new(),
            sample: Sample::Text,
        }
    }

    /// The editor follows the appearance in use, so every change is seen at once. While the KDE
    /// Plasma colors are used their scheme decides the appearance, and the editor keeps the one
    /// chosen in it.
    fn follow_appearance(&mut self, cfg: &Config) {
        if !cfg.kde_colors {
            self.dark = cfg.dark_mode;
        }
    }

    /// Edits the dark or light appearance, switching the application to it unless the KDE
    /// Plasma scheme decides the appearance, as switching then would change nothing shown.
    fn choose_appearance(&mut self, cfg: &mut Config, dark: bool) {
        if !cfg.kde_colors {
            show_appearance(cfg, dark);
        }
        // A code typed in the other appearance is let go of by the color list, which says when
        // it can't be read.
        self.dark = dark;
    }

    /// Shows the editor in the page, changing the colors of `cfg`, the dialog's copy of the
    /// settings, as they are edited.
    pub fn ui(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        if !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            self.unseen_error = false;
        }
        let was_dark = self.dark;
        self.follow_appearance(cfg);
        if self.dark != was_dark && !self.typing.is_empty() {
            // A hex field being typed in now shows the other appearance: it is left, so the keys
            // typed next don't change that appearance unseen.
            ui.memory_mut(|m| m.stop_text_input());
        }
        if !ui.input(|i| i.pointer.any_down()) {
            // In the appearance it was dragged in, should the appearance change meanwhile.
            if let Some((dark, key, c)) = self.dragged_syntax.take() {
                edited(cfg, dark).syntax.insert(key, theme_file::hex(c));
            }
        }
        // The name stays on the left. Appearance — its label and Dark / Light — sits on the
        // right edge of the same row. The choice stays as wide as its labels, and the name
        // field leaves that width so it cannot run underneath.
        ui.horizontal(|ui| {
            // As tall as the choice from the start, so the label is centered on it rather
            // than the taller control growing only downward.
            ui.set_min_height(widgets::segmented_height());
            ui.spacing_mut().item_spacing.x = f32::from(theme::space::SM);
            let caption = ui.label(
                RichText::new(tr("theme.name")).font(FontId::proportional(theme::size::control())),
            );
            let slot = ui.scope_id().with("theme_appearance_w");
            let reserved: f32 = ui.data(|d| d.get_temp(slot)).unwrap_or(0.0);
            let name_w = 220.0_f32
                .min((ui.available_width() - reserved - f32::from(theme::space::LG)).max(80.0));
            let dark = self.dark;
            let theme = edited(cfg, dark);
            let changed = ui
                .add(
                    egui::TextEdit::singleline(&mut theme.name)
                        .hint_text(tr("theme.name_hint"))
                        .desired_width(name_w)
                        // As tall as the Light and Dark choice on its row.
                        .min_size(Vec2::new(0.0, widgets::segmented_height()))
                        .align(egui::Align2::LEFT_CENTER),
                )
                .labelled_by(caption.id)
                .changed();
            if changed {
                let name = theme.name.clone();
                edited(cfg, !dark).name = name;
            }
            // Rightmost first, so the label sits to the left of Dark / Light.
            let appearance_w = ui
                .with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = f32::from(theme::space::SM);
                    let mut dark = self.dark;
                    widgets::segmented(
                        ui,
                        &mut dark,
                        &[(true, tr("theme.dark")), (false, tr("theme.light"))],
                    );
                    if dark != self.dark {
                        self.choose_appearance(cfg, dark);
                    }
                    ui.label(
                        RichText::new(tr("theme.appearance"))
                            .font(FontId::proportional(theme::size::control())),
                    );
                    ui.min_rect().width()
                })
                .inner;
            ui.data_mut(|d| d.insert_temp(slot, appearance_w));
        });
        self.theme_actions(ui, cfg);
        if let Some((error, text)) = &self.message {
            let p = pal(ui);
            let (icon, color) = if *error {
                (Icon::Warning, p.danger)
            } else {
                (Icon::Check, p.success)
            };
            note(ui, icon, text, color);
        }
        let dark = self.dark;
        if cfg.kde_colors {
            note(ui, Icon::Warning, tr("theme.kde_note"), pal(ui).warning);
        }
        if cfg.high_contrast {
            note(
                ui,
                Icon::Warning,
                tr("theme.high_contrast_note"),
                pal(ui).warning,
            );
        }
        ui.add_space(widgets::SECTION_GAP);
        let preview_open = self
            .preview_open
            .unwrap_or_else(|| ui.ctx().content_rect().height() >= 580.0);
        let preview = egui::CollapsingHeader::new(tr("theme.preview"))
            .icon(widgets::collapse_chevron)
            .id_salt("theme_preview")
            .open(Some(preview_open))
            // Not indented, so the sample lines up with the controls above and below it.
            .show_unindented(ui, |ui| {
                widgets::segmented(
                    ui,
                    &mut self.sample,
                    &[
                        (Sample::Text, tr("theme.preview_text")),
                        (Sample::Folder, tr("theme.preview_folder")),
                        (Sample::Table, tr("theme.preview_table")),
                    ],
                );
                ui.add_space(f32::from(theme::space::XS));
                let c = theme::colors(dark);
                match self.sample {
                    Sample::Text => preview(ui, &c, dark),
                    Sample::Folder => folder_preview(ui, &c),
                    Sample::Table => table_preview(ui, &c),
                }
            });
        if preview.header_response.clicked() {
            self.preview_open = Some(!preview_open);
            ui.ctx().request_repaint();
        }
        // Section tabs on their own row; search and filter chips below so long labels wrap cleanly.
        ui.add_space(widgets::SECTION_GAP);
        let issues = contrast_issues(dark, edited(cfg, dark));
        let (labels, set) = {
            let theme = edited(cfg, dark);
            let labels = [
                (Section::Ui, tr("theme.section_ui")),
                (Section::Diff, tr("theme.section_diff")),
                (Section::Syntax, tr("theme.section_syntax")),
            ]
            .map(|(s, name)| (s, section_label(name, theme.colors(s).len())));
            let set: usize = SECTIONS
                .iter()
                .map(|s| {
                    s.keys()
                        .iter()
                        .filter(|k| theme.colors(*s).contains_key(**k))
                        .count()
                })
                .sum();
            (labels, set)
        };
        let options = labels.each_ref().map(|(s, l)| (*s, l.as_str()));
        // A code typed in the section left is let go of by the color list, which says when it
        // can't be read.
        widgets::segmented(ui, &mut self.section, &options);
        ui.add_space(f32::from(theme::space::XS));
        let mut filter_changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = f32::from(theme::space::SM);
            let search_w = ui.available_width().clamp(160.0, 240.0);
            let search = widgets::search_edit_at(
                ui,
                &mut self.search,
                tr("theme.search"),
                search_w,
                Some(widgets::segmented_height()),
            );
            filter_changed |= search.changed();
            // The colors set, and those hard to read, each with how many there are in all
            // sections.
            let low = issues.len();
            let (on, label) = (self.changed_only, tr("theme.changed_only"));
            if widgets::filter_chip(ui, on, label, Some(set), None).clicked() {
                self.changed_only = !on;
                filter_changed = true;
            }
            let (on, label) = (self.low_contrast_only, tr("theme.low_contrast"));
            let dot = (low > 0).then_some(pal(ui).warning);
            if widgets::filter_chip(ui, on, label, Some(low), dot).clicked() {
                self.low_contrast_only = !on;
                self.low_contrast_kept.clear();
                filter_changed = true;
            }
        });
        // The filters look in every section: changed, they go to one with colors they find
        // when the section shown has none.
        if filter_changed {
            let theme = edited(cfg, dark);
            let finds = self.lists(theme, &issues);
            if let Some(other) = section_for(finds, self.section) {
                self.section = other;
            }
        }
        ui.add_space(f32::from(theme::space::SM));
        self.color_list(ui, cfg, &issues);
    }

    /// Whether the color `key` of `section` is listed: found by the search, and set or hard to
    /// read when only those are listed.
    fn lists<'a>(
        &self,
        theme: &'a CustomTheme,
        issues: &'a HashMap<Slot, Issue>,
    ) -> impl Fn(Section, &'static str) -> bool + 'a {
        let (search, changed_only, low_only) = (
            self.search.clone(),
            self.changed_only,
            self.low_contrast_only,
        );
        let kept = self.low_contrast_kept.clone();
        let dark = self.dark;
        move |section, key| {
            let slot = (section, key);
            filter_finds(&search, section, key)
                && (!changed_only || theme.colors(section).contains_key(key))
                && (!low_only || issues.contains_key(&slot) || kept.contains(&(dark, slot)))
        }
    }

    /// Puts the theme picker and file actions above the scrolling color list.
    fn theme_actions(&mut self, ui: &mut egui::Ui, cfg: &mut Config) {
        ui.horizontal_wrapped(|ui| {
            // As tall as the buttons that follow, so the list is centred on their line rather
            // than set at its top.
            ui.set_row_height(widgets::icon_button_size(ui).y);
            // The ready-made themes, then the theme files of the themes folder.
            let mut chosen = None;
            let mark = self.mark(cfg);
            let shown = egui::ComboBox::from_id_salt("theme_presets")
                .icon(widgets::combo_chevron)
                .selected_text(tr("theme.presets"))
                .height(460.0)
                .show_ui(ui, |ui| {
                    ui.weak(tr("theme.ready_made"));
                    if cfg.previous_theme.is_some()
                        && ui.button(tr("theme.restore_previous")).clicked()
                    {
                        chosen = Some(Loaded::Previous);
                    }
                    for (i, (name, _)) in PRESETS.iter().enumerate() {
                        let entry = Loaded::Preset(i);
                        let swatches = self.swatches_of(&entry, preset(i), self.dark);
                        let r = theme_entry(ui, name, &swatches, mark.as_ref() == Some(&entry));
                        if r.clicked() {
                            chosen = Some(entry);
                        }
                    }
                    ui.separator();
                    ui.weak(tr("theme.open_folder"));
                    if self.folder.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr("theme.folder_empty")).small().weak(),
                            )
                            .wrap(),
                        );
                    }
                    for i in 0..self.folder.len() {
                        let e = self.folder[i].clone();
                        let entry = Loaded::File(e.file.clone());
                        let swatches = self.swatches_of(&entry, Some(&e.theme), self.dark);
                        let marked = mark.as_ref() == Some(&entry);
                        let r = theme_entry(ui, shown_name(&e), &swatches, marked)
                            .on_hover_text(&e.file);
                        if r.clicked() {
                            chosen = Some(entry);
                        }
                    }
                });
            let list = shown
                .response
                .accessible_name(tr("theme.presets"))
                .on_hover_text(tr("theme.presets_tip"));
            if list.clicked() {
                // Opened: files put in the folder since show.
                self.refresh_folder();
            }
            match chosen {
                Some(Loaded::Previous) => {
                    restore_previous(cfg);
                    self.loaded = None;
                    self.typing.clear();
                    self.low_contrast_kept.clear();
                }
                Some(Loaded::Preset(i)) => self.message = Some(self.load_preset(cfg, i)),
                Some(Loaded::File(file)) => {
                    if let Some(i) = self.folder.iter().position(|e| e.file == file) {
                        self.message = Some(self.load_file(cfg, i));
                    }
                }
                None => {}
            }
            // An icon beside the list it fills, so the row fits the editor.
            let (name, hint) = (tr("theme.open_folder"), tr("theme.open_folder_tip"));
            if widgets::icon_button_hint(ui, Icon::Folder, name, hint).clicked() {
                if let Err(e) = open_themes_folder() {
                    self.message = Some((true, e));
                }
            }
            if widgets::ghost_icon_button(ui, Icon::Folder, tr("theme.import"))
                .on_hover_text(tr("theme.import_tip"))
                .clicked()
            {
                self.import(cfg);
            }
            if theme_import::kde_available()
                && widgets::ghost_icon_button(ui, Icon::Colors, tr("theme.load_kde"))
                    .on_hover_text(tr("theme.load_kde_tip"))
                    .clicked()
            {
                self.message = Some(match theme_import::kde_current() {
                    Some(kde) => self.take(cfg, kde, String::new()),
                    None => (true, tr("theme.kde_unreadable").to_string()),
                });
            }
            if widgets::ghost_icon_button(ui, Icon::Export, tr("theme.export"))
                .on_hover_text(tr("theme.export_tip"))
                .clicked()
            {
                self.export(cfg);
            }
            // A theme is both appearances, as its file is: both go back to the built-in colors.
            let changed = !cfg.light_colors.is_default() || !cfg.dark_colors.is_default();
            // Disabled by itself: a group of its own would not go to the next line of the row.
            let label = tr("theme.reset_all");
            if widgets::ghost_icon_button_enabled(ui, changed, Icon::Undo, label)
                .on_hover_text(tr("theme.reset_all_tip"))
                .clicked()
            {
                reset_all(cfg);
                self.typing.clear();
                self.low_contrast_kept.clear();
            }
        });
    }

    /// The colors of the section, each with its picker, its hex code and a reset button.
    fn color_list(&mut self, ui: &mut egui::Ui, cfg: &mut Config, issues: &HashMap<Slot, Issue>) {
        let (dark, section) = (self.dark, self.section);
        let shown = current(dark, edited(cfg, dark), section);
        // Which colors are listed, decided before the rows change any.
        let theme = edited(cfg, dark).clone();
        let finds = self.lists(&theme, issues);
        let listed: Vec<&'static str> = section
            .keys()
            .iter()
            .copied()
            .filter(|k| finds(section, k))
            .collect();
        let found_in = |s: Section| s.keys().iter().filter(|k| finds(s, k)).count();
        let found: Vec<(Section, usize)> = SECTIONS.map(|s| (s, found_in(s))).to_vec();
        drop(finds);
        if self.low_contrast_only {
            let kept = listed.iter().map(|k| (dark, (section, *k)));
            self.low_contrast_kept.extend(kept);
        }
        // A code typed in a row no longer listed, as the section or the search changed while it
        // had the focus, is let go of now: said, if it can't be read.
        // So is one typed in the other appearance.
        let hidden: Vec<(bool, String)> = self
            .typing
            .keys()
            .filter(|(d, id)| {
                *d != dark
                    || !listed
                        .iter()
                        .any(|k| *id == format!("{}.{k}", section.name()))
            })
            .cloned()
            .collect();
        for slot in hidden {
            if let Some(left) = self.typing.remove(&slot) {
                self.left_typing(slot.1, &left);
            }
        }
        if listed.is_empty() {
            // Said, so an empty list doesn't look like a broken one, with the sections that
            // have colors the filter finds.
            ui.add_space(f32::from(theme::space::SM));
            ui.weak(tr("palette.no_results"));
            ui.add_space(f32::from(theme::space::SM));
            ui.horizontal_wrapped(|ui| {
                for (other, found) in found {
                    if other == section || found == 0 {
                        continue;
                    }
                    // Said apart from the tabs' "· N", which counts the colors set.
                    let label = trf(
                        "theme.search_found",
                        &[
                            ("section", section_name(other).into()),
                            ("count", found.to_string()),
                        ],
                    );
                    if widgets::ghost_button(ui, &label).clicked() {
                        self.section = other;
                    }
                }
            });
            return;
        }
        let room = ui.available_height();
        let rows = |me: &mut Self, ui: &mut egui::Ui| {
            ui.spacing_mut().item_spacing.y = f32::from(theme::space::XXS);
            let keys = section.keys().iter().zip(shown);
            let keys = keys.filter(|(k, _)| listed.contains(k));
            for (n, (&key, color)) in keys.enumerate() {
                let issue = issues.get(&(section, key));
                me.color_row(ui, cfg, key, color, issue, n % 2 == 1);
            }
        };
        if room < LIST_MIN {
            // In a window too short for a list of its own, the colors scroll with the dialog,
            // rather than in a list with a second scroll bar beside the dialog's.
            rows(self, ui);
            return;
        }
        let scroll_salt = ("theme_colors", section.name());
        if self.shown_sections.insert(section) {
            let id = ui.make_persistent_id(egui::IdSalt::new(scroll_salt));
            egui::scroll_area::State::default().store(ui.ctx(), id);
        }
        egui::ScrollArea::vertical()
            .id_salt(scroll_salt)
            .max_height(room)
            .auto_shrink([false, true])
            .show(ui, |ui| rows(self, ui));
    }

    /// A color of the section across the editor: its swatch and picker, its key, marked when it
    /// is set, and at the right its hex code and the button that puts back the built-in color.
    fn color_row(
        &mut self,
        ui: &mut egui::Ui,
        cfg: &mut Config,
        key: &'static str,
        color: Color32,
        issue: Option<&Issue>,
        stripe: bool,
    ) {
        let (dark, section) = (self.dark, self.section);
        let mono = &FontId::monospace(theme::size::mono());
        let key_font = FontId::monospace(theme::size::caption());
        let p = pal(ui);
        let fill = if stripe {
            ui.visuals().faint_bg_color
        } else {
            Color32::TRANSPARENT
        };
        egui::Frame::new()
            .fill(fill)
            .corner_radius(theme::radius::XS)
            .inner_margin(egui::Margin::symmetric(theme::space::SM, theme::space::XXS))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                widgets::button_row(ui, |ui| {
                    let theme = edited(cfg, dark);
                    let changed = theme.colors(section).contains_key(key);
                    let dragged = self
                        .dragged_syntax
                        .as_ref()
                        .filter(|(d, k, _)| section == Section::Syntax && *d == dark && k == key)
                        .map(|(_, _, c)| *c);
                    let mut c = dragged
                        .or_else(|| theme.rgba(section, key))
                        .unwrap_or_else(|| theme_file::rgba(color));
                    let edit = color_button(ui, &mut c);
                    if edit.changed() {
                        if section == Section::Syntax && ui.input(|i| i.pointer.any_down()) {
                            self.dragged_syntax = Some((dark, key.to_string(), c));
                        } else {
                            theme
                                .colors_mut(section)
                                .insert(key.to_string(), theme_file::hex(c));
                        }
                    }
                    // Its name, and under it the key a theme file names it by.
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = f32::from(theme::space::XXS) / 2.0;
                        ui.horizontal(|ui| {
                            let (name, tip) = names(section, key);
                            let name = ui.label(
                                RichText::new(name)
                                    .font(theme::semibold(theme::size::control()))
                                    .color(p.text),
                            );
                            if let Some(tip) = tip {
                                name.on_hover_text(tip);
                            }
                            if changed {
                                // A dot says the color is set, not built in.
                                ui.label(
                                    RichText::new("●")
                                        .font(FontId::proportional(theme::size::caption()))
                                        .color(p.accent),
                                )
                                .on_hover_text(tr("theme.changed"));
                            }
                            if let Some(issue) = issue {
                                let tip = contrast_tip(issue);
                                let r = widgets::small_icon(ui, Icon::Warning, p.warning);
                                r.widget_info(|| {
                                    egui::WidgetInfo::labeled(egui::Role::Label, true, &tip)
                                });
                                r.on_hover_text(tip);
                            }
                        });
                        ui.label(RichText::new(key).font(key_font.clone()).color(p.text_dim));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(changed, |ui| {
                            if widgets::icon_button(ui, Icon::Undo, tr("theme.reset")).clicked() {
                                theme.colors_mut(section).remove(key);
                            }
                        });
                        let id = format!("{}.{key}", section.name());
                        let slot = (dark, id.clone());
                        let mut text = self
                            .typing
                            .get(&slot)
                            .cloned()
                            .unwrap_or_else(|| theme_file::hex(c));
                        // A code that can't be read shows so while it is typed.
                        let valid = theme_file::parse_color(text.trim()).is_some();
                        let mut edit = egui::TextEdit::singleline(&mut text)
                            .font(mono.clone())
                            .char_limit(9);
                        if !valid {
                            edit = edit.text_color(p.danger);
                        }
                        // Wide enough for `#RRGGBBAA`; as tall as the color button.
                        let hex_w = ui.fonts_mut(|f| f.glyph_width(mono, '0')) * 9.0
                            + f32::from(theme::space::MD) * 2.0;
                        let r = ui
                            .add_sized([hex_w, ui.spacing().interact_size.y], edit)
                            .accessible_name(names(section, key).0);
                        if r.has_focus() {
                            if r.changed() {
                                if let Some(c) = theme_file::parse_color(text.trim()) {
                                    theme
                                        .colors_mut(section)
                                        .insert(key.to_string(), theme_file::hex(c));
                                }
                            }
                            self.typing.insert(slot, text);
                        } else if let Some(left) = self.typing.remove(&slot) {
                            self.left_typing(id, &left);
                        }
                    });
                });
            });
    }

    /// A code typed for the color `id` (section and key) and left: one that can't be read is not
    /// taken, and is said rather than lost.
    fn left_typing(&mut self, id: String, left: &str) {
        if theme_file::parse_color(left.trim()).is_none() {
            let e = theme_file::ThemeError::BadColor {
                key: id,
                value: left.trim().to_string(),
            };
            self.message = Some((true, e.to_string()));
            self.unseen_error = true;
        }
    }

    /// Whether OK must wait: a hex code that can't be read was just left, or is still being
    /// typed, so its message is shown rather than the code dropped unsaid.
    pub fn holds_unread_code(&mut self) -> bool {
        let typed: Vec<_> = self.typing.drain().collect();
        for ((_, id), text) in typed {
            self.left_typing(id, &text);
        }
        std::mem::take(&mut self.unseen_error)
    }

    /// Loads the light and dark colors of the ready-made theme `i` of [`PRESETS`], to use or edit.
    pub(crate) fn load_preset(&mut self, cfg: &mut Config, i: usize) -> (bool, String) {
        let (name, text) = PRESETS[i];
        match theme_file::import(text) {
            Ok(imported) => {
                let (error, message) = self.take(cfg, imported, name.to_string());
                self.loaded = Some(Loaded::Preset(i));
                if error {
                    return (error, message);
                }
                (
                    false,
                    trf("theme.loaded_preset", &[("name", name.to_string())]),
                )
            }
            Err(e) => (true, e.to_string()),
        }
    }

    /// Loads the colors of the theme file `i` of the themes folder, to use or edit.
    pub(crate) fn load_file(&mut self, cfg: &mut Config, i: usize) -> (bool, String) {
        let Some(e) = self.folder.get(i).cloned() else {
            return (true, String::new());
        };
        let taken = self.take(cfg, e.theme, e.file.clone());
        self.loaded = Some(Loaded::File(e.file));
        taken
    }

    /// The entry of the list of themes marked as loaded: one whose colors are those edited, the
    /// one last loaded when several are. A theme changed since it was loaded is not marked.
    fn mark(&self, cfg: &Config) -> Option<Loaded> {
        let same = |t: &Imported| {
            t.themes().all(|(dark, t)| {
                let edited = if dark {
                    &cfg.dark_colors
                } else {
                    &cfg.light_colors
                };
                edited == t
            })
        };
        let theme_of = |l: &Loaded| match l {
            Loaded::Preset(i) => preset(*i),
            Loaded::File(f) => self.folder.iter().find(|e| e.file == *f).map(|e| &e.theme),
            Loaded::Previous => None,
        };
        let marked = |l: &Loaded| theme_of(l).is_some_and(same);
        if let Some(l) = self.loaded.as_ref().filter(|l| marked(l)) {
            return Some(l.clone());
        }
        let presets = (0..PRESETS.len()).map(Loaded::Preset);
        let files = self.folder.iter().map(|e| Loaded::File(e.file.clone()));
        presets.chain(files).find(marked)
    }

    /// The swatches of an entry of the list of themes for the appearance, made the first time.
    fn swatches_of(
        &mut self,
        entry: &Loaded,
        theme: Option<&Imported>,
        dark: bool,
    ) -> Vec<Color32> {
        self.swatches
            .entry((entry.clone(), dark))
            .or_insert_with(|| swatches(theme, dark))
            .clone()
    }

    /// Lists the theme files of the folder again, with their swatches made anew.
    fn refresh_folder(&mut self) {
        self.folder = folder_themes();
        self.swatches
            .retain(|(l, _), _| matches!(l, Loaded::Preset(_)));
    }

    fn import(&mut self, cfg: &mut Config) {
        let Some(path) = dialog_in_themes_folder()
            .set_title(tr("theme.import"))
            .add_filter(tr("theme.file_type"), &[theme_file::EXT])
            .ask_file()
        else {
            return;
        };
        self.message = Some(match theme_file::read_file(&path) {
            Ok(imported) => self.take(cfg, imported, path.display().to_string()),
            Err(e) => (true, e.to_string()),
        });
    }

    /// Puts the appearances of an imported theme in place, and shows the one it has when it has
    /// only one; returns the message saying what was imported from `file`, and where it went.
    pub(crate) fn take(
        &mut self,
        cfg: &mut Config,
        imported: Imported,
        file: String,
    ) -> (bool, String) {
        // The colors kept listed as hard to read were those of the theme replaced.
        self.low_contrast_kept.clear();
        // A loaded theme takes precedence over KDE so its colors are visible immediately.
        cfg.kde_colors = false;
        cfg.migrated_accessible_kde = false;
        let appearance = match (&imported.light, &imported.dark) {
            (Some(_), Some(_)) => tr("theme.light_and_dark"),
            (None, Some(_)) => tr("theme.dark"),
            _ => tr("theme.light"),
        }
        .to_string();
        let message = match imported.format {
            Format::OxideMerge => trf(
                "theme.imported",
                &[("file", file), ("appearance", appearance)],
            ),
            Format::SourceGit => trf(
                "theme.imported_sourcegit",
                &[("file", file), ("appearance", appearance)],
            ),
            Format::Kde => trf(
                "theme.imported_kde",
                &[
                    ("name", imported.name().to_string()),
                    ("appearance", appearance),
                ],
            ),
        };
        if imported.light.is_none() || imported.dark.is_none() {
            let dark = imported.dark.is_some();
            self.dark = dark;
            show_appearance(cfg, dark);
        }
        for (dark, theme) in imported.themes() {
            *edited(cfg, dark) = theme.clone();
        }
        // A theme is both appearances under one name, as the name field keeps them: the one
        // left as it was takes the name of the one imported.
        if imported.light.is_none() || imported.dark.is_none() {
            let name = imported.name().to_string();
            let dark = imported.light.is_some();
            edited(cfg, dark).name = name;
        }
        self.loaded = None;
        self.typing.clear();
        (false, message)
    }

    /// Exports both appearances to one theme file, named as the shown one is.
    fn export(&mut self, cfg: &Config) {
        // While the colors follow KDE Plasma, its scheme is what is seen in its appearance.
        let kde = cfg.kde_colors.then(theme_import::kde_current).flatten();
        let light = kde
            .as_ref()
            .and_then(|k| k.light.as_ref())
            .unwrap_or(&cfg.light_colors);
        let dark = kde
            .as_ref()
            .and_then(|k| k.dark.as_ref())
            .unwrap_or(&cfg.dark_colors);
        let (shown, other) = if self.dark {
            (dark, light)
        } else {
            (light, dark)
        };
        let name = if shown.name.trim().is_empty() {
            other.name.trim()
        } else {
            shown.name.trim()
        };
        let Some(path) = dialog_in_themes_folder()
            .set_title(tr("theme.export"))
            .add_filter(tr("theme.file_type"), &[theme_file::EXT])
            .set_file_name(theme_file::file_name(name))
            .ask_save()
        else {
            return;
        };
        let written = theme_file::write_file(&path, name, light, dark);
        // Saved in the themes folder, it is listed at once.
        self.refresh_folder();
        self.message = Some(match written {
            Ok(()) => (
                false,
                trf("msg.saved", &[("file", path.display().to_string())]),
            ),
            Err(e) => (true, format!("{e:#}")),
        });
    }
}

/// A tinted note across the editor, like [`widgets::info_bar`] but wrapping long text to the
/// editor's width instead of widening it.
fn note(ui: &mut egui::Ui, icon: Icon, text: &str, color: Color32) {
    let p = pal(ui);
    widgets::dialog_note_row(ui, icon, color, |ui| {
        ui.add(
            egui::Label::new(RichText::new(text).color(p.text))
                .wrap()
                .selectable(false),
        );
    });
}

/// The strip of colors of a theme for the appearance (background, text, accent, removed and added
/// lines); a theme without this appearance shows the colors of the one it has.
fn swatches(theme: Option<&Imported>, dark: bool) -> Vec<Color32> {
    let theme = theme.and_then(|t| {
        let (own, other) = if dark {
            (&t.dark, &t.light)
        } else {
            (&t.light, &t.dark)
        };
        own.as_ref()
            .map(|c| (dark, c))
            .or(other.as_ref().map(|c| (!dark, c)))
    });
    theme.map_or_else(Vec::new, |(dark, t)| {
        let p = theme::custom_palette(dark, t);
        let c = theme::custom_colors(dark, t);
        vec![p.background, p.text, p.accent, c.removed_line, c.added_line]
    })
}

/// A theme in the list of them: its strip of colors, then its name, selected when it is the one
/// loaded.
fn theme_entry(
    ui: &mut egui::Ui,
    name: &str,
    swatches: &[Color32],
    loaded: bool,
) -> egui::Response {
    let p = pal(ui);
    let font = FontId::proportional(theme::size::dense());
    // Same height as segmented / search controls; swatches and padding follow the type scale.
    let row_h = widgets::segmented_height();
    let swatch = theme::icon_px(14.0);
    let gap = f32::from(theme::space::XXS);
    let pad = f32::from(theme::space::MD);
    let name_gap = f32::from(theme::space::MD);
    let strip = swatches.len() as f32 * (swatch + gap);
    let galley = ui.painter().layout_no_wrap(name.to_string(), font, p.text);
    let width = (pad * 2.0 + strip + name_gap + galley.size().x).max(ui.available_width());
    let (rect, r) = ui.allocate_exact_size(Vec2::new(width, row_h), Sense::click());
    let painter = ui.painter();
    if loaded || r.hovered() {
        let fill = if loaded {
            p.item_selected
        } else {
            p.item_hover
        };
        painter.rect_filled(rect, theme::radius::SM, fill);
    }
    let mut x = rect.left() + pad;
    for &c in swatches {
        let sq = Rect::from_center_size(
            egui::pos2(x + swatch / 2.0, rect.center().y),
            Vec2::splat(swatch),
        );
        painter.rect_filled(sq, theme::radius::XS, c);
        painter.rect_stroke(
            sq,
            theme::radius::XS,
            egui::Stroke::new(1.0, p.border_strong),
            egui::StrokeKind::Inside,
        );
        x += swatch + gap;
    }
    painter.galley(
        egui::pos2(x + name_gap, rect.center().y - galley.size().y / 2.0),
        galley,
        p.text,
    );
    // Drawn by hand, so it says what it is for screen readers.
    r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, loaded, name));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Row height for the comparison samples: dense type plus the same SM pad in every mode.
fn preview_row_height(ui: &mut egui::Ui, font: &FontId) -> f32 {
    ui.fonts_mut(|f| f.row_height(font)) + f32::from(theme::space::SM)
}

/// A section's name with the number of its colors that are set, when some are.
fn section_label(name: &str, set: usize) -> String {
    if set == 0 {
        name.to_string()
    } else {
        format!("{name} · {set}")
    }
}

/// The color picker's sliders are this wide, as egui's own picker has them.
const PICKER_WIDTH: f32 = 275.0;

/// A color's button, with its picker beside it: going up from a row in the lower half of the
/// window, ending level with the row's bottom, and down from one in the upper half. So it has at
/// least half the window, as much as it needs in a window of the usual size. egui's own button
/// picks a side from the picker's size, which a popup only has once shown: on the first frame it
/// opened down from a row low in the list, and was cut off at the bottom of the window.
fn color_button(ui: &mut egui::Ui, c: &mut [u8; 4]) -> egui::Response {
    use egui::ecolor::Hsva;
    use egui::widgets::color_picker::{color_picker_hsva_2d, Alpha};
    use egui::RectAlign;
    let (rect, mut response) = ui.allocate_exact_size(ui.spacing().interact_size, Sense::click());
    let popup_id = response.id.with("picker");
    let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
    let [r, g, b, a] = *c;
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::ColorWell, true, "Color");
        info.current_text_value = Some(format!("#{r:02x}{g:02x}{b:02x}{a:02x}"));
        info
    });
    if ui.is_rect_visible(rect) {
        let visuals = if open {
            &ui.visuals().widgets.open
        } else {
            ui.style().interact(&response)
        };
        let rect = rect.expand(visuals.expansion);
        let radius = visuals.corner_radius;
        let painter = ui.painter();
        let color = Color32::from_rgba_unmultiplied(r, g, b, a);
        if !color.is_opaque() {
            // A color that is not opaque shows over a checkered ground, as in the picker.
            painter.rect_filled(rect, radius, Color32::from_gray(204));
            let half = Rect::from_min_max(rect.center_top(), rect.right_bottom());
            let radius_right = egui::CornerRadius {
                ne: radius.ne,
                se: radius.se,
                ..Default::default()
            };
            painter.rect_filled(half, radius_right, Color32::from_gray(153));
        }
        painter.rect_filled(rect, radius, color);
        // An outline that shows on a white or black row too, so a swatch of the row's own
        // color still looks like a button; darker while hovered or open.
        let p = pal(ui);
        let edge = if open || response.hovered() {
            p.text_dim
        } else {
            p.border_strong
        };
        painter.rect_stroke(rect, radius, (1.0, edge), egui::StrokeKind::Inside);
    }
    // The hue and saturation are kept while the color is gray or black, as egui's picker keeps
    // them, so its sliders don't jump back.
    let kept = ui.data(|d| d.get_temp::<Hsva>(popup_id));
    let mut hsva = kept
        .filter(|h| h.to_srgba_unmultiplied() == *c)
        .unwrap_or_else(|| Hsva::from_srgba_unmultiplied(*c));
    let low = rect.center().y > ui.ctx().content_rect().center().y;
    egui::Popup::menu(&response)
        .id(popup_id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .align(if low {
            RectAlign::RIGHT_END
        } else {
            RectAlign::RIGHT_START
        })
        .align_alternatives(&[])
        .show(|ui| {
            ui.spacing_mut().slider_width = PICKER_WIDTH;
            if color_picker_hsva_2d(ui, &mut hsva, Alpha::OnlyBlend) {
                *c = hsva.to_srgba_unmultiplied();
                response.mark_changed();
            }
        });
    ui.data_mut(|d| d.insert_temp(popup_id, hsva));
    response
}

/// A color list shorter than this would scroll in too little room: the colors scroll with the
/// dialog instead.
const LIST_MIN: f32 = 120.0;

/// The ready-made themes the editor offers, each with a light and a dark appearance, from
/// `assets/themes` (see its README for their sources and licenses).
pub(crate) const PRESETS: [(&str, &str); 10] = [
    (
        "Blue & Orange (red-green safe)",
        include_str!("../../assets/themes/colorblind-blue-orange.json"),
    ),
    (
        "Teal & Rose (blue-yellow safe)",
        include_str!("../../assets/themes/colorblind-teal-rose.json"),
    ),
    ("Breeze", include_str!("../../assets/themes/breeze.json")),
    (
        "Catppuccin Mocha",
        include_str!("../../assets/themes/catppuccin-mocha.json"),
    ),
    ("Dracula", include_str!("../../assets/themes/dracula.json")),
    (
        "Eldritch Cthulhu",
        include_str!("../../assets/themes/eldritch-cthulhu.json"),
    ),
    ("GitHub", include_str!("../../assets/themes/github.json")),
    ("Paper", include_str!("../../assets/themes/paper.json")),
    (
        "Solarized",
        include_str!("../../assets/themes/solarized.json"),
    ),
    (
        "Tokyo Night",
        include_str!("../../assets/themes/tokyo-night.json"),
    ),
];

/// A file dialog that starts in the themes folder, where exported themes can be chosen in the
/// options.
fn dialog_in_themes_folder() -> rfd::FileDialog {
    let dialog = rfd::FileDialog::new();
    match crate::ui::theme_folder::dir() {
        Some(dir) if std::fs::create_dir_all(&dir).is_ok() => dialog.set_directory(dir),
        _ => dialog,
    }
}

/// Switches the application to the dark or light appearance.
fn show_appearance(cfg: &mut Config, dark: bool) {
    cfg.theme = if dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    cfg.dark_mode = dark;
}

/// The ready-made theme `i`, read once.
fn preset(i: usize) -> Option<&'static Imported> {
    static READ: std::sync::LazyLock<Vec<Option<Imported>>> = std::sync::LazyLock::new(|| {
        PRESETS
            .iter()
            .map(|(_, text)| theme_file::import(text).ok())
            .collect()
    });
    READ.get(i)?.as_ref()
}

/// The theme files of the themes folder.
fn folder_themes() -> Vec<theme_folder::Entry> {
    theme_folder::dir().map_or_else(Vec::new, |d| theme_folder::list(&d))
}

/// The name a theme file is listed by: its theme's, or its file name when it has none.
fn shown_name(e: &theme_folder::Entry) -> &str {
    match e.theme.name() {
        "" => &e.file,
        name => name,
    }
}

/// Opens the themes folder in the file manager, made first when it isn't there.
fn open_themes_folder() -> Result<(), String> {
    let Some(dir) = theme_folder::dir() else {
        return Ok(());
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    crate::ui::folder_view::system_open(&dir)
}

/// Puts back the built-in colors of the light and the dark appearance.
fn reset_all(cfg: &mut Config) {
    cfg.light_colors = CustomTheme::default();
    cfg.dark_colors = CustomTheme::default();
    cfg.migrated_accessible_kde = false;
}

fn restore_previous(cfg: &mut Config) {
    if let Some(previous) = cfg.previous_theme.take() {
        cfg.light_colors = previous.light;
        cfg.dark_colors = previous.dark;
        cfg.kde_colors = previous.kde;
        cfg.migrated_accessible_kde = false;
    }
}

/// The sections of the editor, in the order of its tabs.
const SECTIONS: [Section; 3] = [Section::Ui, Section::Diff, Section::Syntax];

fn section_name(section: Section) -> &'static str {
    match section {
        Section::Ui => tr("theme.section_ui"),
        Section::Diff => tr("theme.section_diff"),
        Section::Syntax => tr("theme.section_syntax"),
    }
}

/// Whether the editor's filter `search` lists the color `key` of `section`: by its key, its
/// name or what it is for, in the language in use, or by other words for it.
fn filter_finds(search: &str, section: Section, key: &str) -> bool {
    let needle = search.trim().to_lowercase();
    if needle.is_empty() || key.contains(&needle) || also_found_by(key).contains(&needle) {
        return true;
    }
    let (name, tip) = names(section, key);
    name.to_lowercase().contains(&needle) || tip.is_some_and(|t| t.to_lowercase().contains(&needle))
}

/// The section to show instead of `shown` when the filter `finds` lists none of its colors:
/// the first it lists some of.
fn section_for(finds: impl Fn(Section, &'static str) -> bool, shown: Section) -> Option<Section> {
    let any = |s: Section| s.keys().iter().any(|k| finds(s, k));
    (!any(shown))
        .then(|| SECTIONS.into_iter().find(|&s| any(s)))
        .flatten()
}

/// The name of the color `key` of `section` in the language in use, and what it is for when
/// its name doesn't say.
fn names(section: Section, key: &str) -> (&'static str, Option<&'static str>) {
    match theme_labels::label(section, key) {
        Some((name, tip)) => (tr(name), tip.map(tr)),
        None => ("", None),
    }
}

/// The colors of the dark or light appearance of `custom` hard to read on what they are drawn
/// on, as the editor shows them.
fn contrast_issues(dark: bool, custom: &CustomTheme) -> HashMap<Slot, Issue> {
    theme_contrast::issues(&theme_contrast::Shown {
        ui: current(dark, custom, Section::Ui),
        diff: current(dark, custom, Section::Diff),
        syntax: current(dark, custom, Section::Syntax),
    })
}

/// `number` written with the decimal mark of the language in use: a comma in those that write
/// one.
fn decimal(number: String) -> String {
    match crate::i18n::current_language() {
        "de" | "es" | "fr" | "it" | "pt-BR" | "ru" => number.replace('.', ","),
        _ => number,
    }
}

/// Says how hard to read a color is: its contrast with the color it is drawn on, by name, and
/// the least that reads well.
fn contrast_tip(issue: &Issue) -> String {
    let (against, _) = names(issue.against.0, issue.against.1);
    trf(
        "theme.contrast_tip",
        &[
            // Rounded down, so a contrast just short of the least isn't said to reach it.
            (
                "ratio",
                decimal(format!("{:.1}", (issue.ratio * 10.0).floor() / 10.0)),
            ),
            ("against", against.to_string()),
            ("min", decimal(issue.min.to_string())),
        ],
    )
}

/// Words that also find the color `key` in the editor's filter, for colors whose key doesn't
/// say what they are for, such as those of a search.
fn also_found_by(key: &str) -> &'static str {
    match key {
        "search_match" => "find highlight",
        "text_occurrence" => "search match find highlight same word selected text",
        "text_selection" => "selected text select highlight search",
        "current_line" => "caret cursor",
        "bar_background" => "title bar menu bar tab strip header",
        "frame_background" => "panel group box section header card drawer",
        "menu_background" => "popup context menu drop-down list command palette toast",
        "tooltip_background" | "tooltip_text" => "hint popup",
        "view_background" | "view_background_alt" => "input text field list table rows stripes",
        "control" => "button combo box checkbox segment toggle active tab",
        "control_hover" | "control_pressed" => "button combo box checkbox",
        "control_group" => "track segmented tool group toolbar",
        "control_group_hover" | "control_group_pressed" => {
            "segmented tool group toolbar flat icon button inactive tab"
        }
        "item_hover" | "item_pressed" | "item_selected" => {
            "menu menu bar list row drop-down selection selected text"
        }
        _ => "",
    }
}

fn edited(cfg: &mut Config, dark: bool) -> &mut CustomTheme {
    if dark {
        &mut cfg.dark_colors
    } else {
        &mut cfg.light_colors
    }
}

/// The colors of `section` with the custom ones, before the accessibility choices change them,
/// in the order of its keys.
fn current(dark: bool, custom: &CustomTheme, section: Section) -> Vec<Color32> {
    match section {
        Section::Ui => {
            let mut p = theme::custom_palette(dark, custom);
            let v: Vec<Color32> = theme_file::ui_slots(&mut p).map(|c| *c).into();
            debug_assert_eq!(v.len(), UI_KEYS.len());
            v
        }
        Section::Diff => {
            let mut c = theme::custom_colors(dark, custom);
            let v: Vec<Color32> = theme_file::diff_slots(&mut c).map(|c| *c).into();
            debug_assert_eq!(v.len(), DIFF_KEYS.len());
            v
        }
        // The colors code is highlighted in: the highlighter's own, or those set.
        Section::Syntax => {
            let text = theme::custom_colors(dark, custom).text;
            let t = crate::ui::syntax::theme_with(dark, &Overrides::of(custom).syntax, text);
            (0..SYNTAX_KEYS.len())
                .map(|i| crate::ui::syntax::color_of(&t, i))
                .collect()
        }
    }
}

/// A few rows of a folder compare drawn in the colors of `c`: a header, identical, different,
/// one-sided and failed files in their status colors, a selected row and the alternate rows.
fn folder_preview(ui: &mut egui::Ui, c: &Colors) {
    let p = &c.ui;
    let font = FontId::proportional(theme::size::dense());
    let row = preview_row_height(ui, &font);
    let side = |s: &'static str| trf("status.only", &[("side", tr(s).to_string())]);
    // Name, whether it is a folder, the status said and its color, and the row's fill.
    let selected_row = 3;
    let rows: [(&str, bool, String, Color32, Option<Color32>); 6] = [
        (
            "src",
            true,
            tr("status.folders_identical").into(),
            p.success,
            None,
        ),
        (
            "compare.rs",
            false,
            tr("status.different").into(),
            p.warning,
            None,
        ),
        ("notes.md", false, side("side.left"), p.sides[0], None),
        (
            "README.md",
            false,
            tr("status.identical").into(),
            p.success,
            Some(p.item_selected),
        ),
        ("logo.png", false, side("side.right"), p.sides[2], None),
        (
            "data.bin",
            false,
            tr("status.error").into(),
            p.danger,
            Some(c.folder_error_row),
        ),
    ];
    let width = ui.available_width();
    let height = row * (rows.len() + 1) as f32;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, theme::radius::SM, p.view_background);
    let status_x = rect.left() + (width * 0.55).max(160.0);
    let header = Rect::from_min_size(rect.min, Vec2::new(width, row));
    painter.rect_filled(
        header,
        egui::CornerRadius {
            nw: theme::radius::SM,
            ne: theme::radius::SM,
            ..Default::default()
        },
        p.frame_background,
    );
    for (x, name) in [
        (rect.left() + 10.0, tr("col.name")),
        (status_x, tr("theme.preview_status")),
    ] {
        let at = egui::pos2(x, header.center().y);
        painter.text(
            at,
            egui::Align2::LEFT_CENTER,
            name,
            font.clone(),
            p.text_dim,
        );
    }
    painter.hline(
        rect.x_range(),
        header.bottom(),
        egui::Stroke::new(1.0, p.border),
    );
    let icon = Vec2::splat(theme::icon_px(14.0));
    let last = rows.len() - 1;
    for (i, (name, folder, status, color, fill)) in rows.into_iter().enumerate() {
        let top = header.bottom() + row * i as f32;
        let line = Rect::from_min_size(egui::pos2(rect.left(), top), Vec2::new(width, row));
        let fill = fill.or((i % 2 == 1).then_some(p.view_background_alt));
        if let Some(fill) = fill {
            let round = if i == last { theme::radius::SM } else { 0 };
            let corners = egui::CornerRadius {
                sw: round,
                se: round,
                ..Default::default()
            };
            painter.rect_filled(line, corners, fill);
        }
        let selected = i == selected_row;
        let text = if selected { p.text_selected } else { p.text };
        let at = egui::pos2(rect.left() + 10.0, line.center().y - icon.y / 2.0);
        let (kind, tint) = if folder {
            (Icon::Folder, p.folder_icon)
        } else {
            (Icon::File, p.text_dim)
        };
        crate::ui::icons::paint(&painter, Rect::from_min_size(at, icon), kind, tint);
        let name_at = egui::pos2(at.x + icon.x + 6.0, line.center().y);
        painter.text(name_at, egui::Align2::LEFT_CENTER, name, font.clone(), text);
        let dot = egui::pos2(status_x + 4.0, line.center().y);
        painter.circle_filled(dot, 4.0, color);
        let status_at = egui::pos2(status_x + 14.0, line.center().y);
        painter.text(
            status_at,
            egui::Align2::LEFT_CENTER,
            status,
            font.clone(),
            text,
        );
    }
    painter.rect_stroke(
        rect,
        theme::radius::SM,
        egui::Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
}

/// A few rows of a table compare drawn in the colors of `c`: a header, an unchanged row, a
/// changed row with its changed cell, an added and a removed row, on the table's grid.
fn table_preview(ui: &mut egui::Ui, c: &Colors) {
    let p = &c.ui;
    let font = FontId::monospace(theme::size::dense());
    let row = preview_row_height(ui, &font);
    let header = ["id", "name", "city", "score"];
    // The cells of each row, the row's fill, and the column of a changed cell in it.
    let rows: [([&str; 4], Color32, Option<usize>); 4] = [
        (["1", "Ada", "London", "92"], c.text_background, None),
        (["2", "Grace", "New York", "88"], c.changed_line, Some(2)),
        (["3", "Linus", "Helsinki", "75"], c.added_line, None),
        (["4", "Alan", "Wilmslow", "81"], c.removed_line, None),
    ];
    let width = ui.available_width();
    let height = row * (rows.len() + 1) as f32;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, theme::radius::SM, c.text_background);
    let gutter = 34.0;
    let column = (width - gutter) / header.len() as f32;
    let cell_x = |n: usize| rect.left() + gutter + column * n as f32;
    let head = Rect::from_min_size(rect.min, Vec2::new(width, row));
    painter.rect_filled(
        head,
        egui::CornerRadius {
            nw: theme::radius::SM,
            ne: theme::radius::SM,
            ..Default::default()
        },
        p.frame_background,
    );
    for (n, name) in header.iter().enumerate() {
        let at = egui::pos2(cell_x(n) + 8.0, head.center().y);
        painter.text(at, egui::Align2::LEFT_CENTER, *name, font.clone(), p.text);
    }
    let last = rows.len() - 1;
    for (i, (cells, fill, changed)) in rows.into_iter().enumerate() {
        let top = head.bottom() + row * i as f32;
        let line = Rect::from_min_max(
            egui::pos2(rect.left() + gutter, top),
            egui::pos2(rect.right(), top + row),
        );
        // The last row is rounded at the sample's corners, as its border is, so its fills
        // don't show past it.
        let round = if i == last { theme::radius::SM } else { 0 };
        let corners = |sw, se| egui::CornerRadius {
            sw,
            se,
            ..Default::default()
        };
        painter.rect_filled(line, corners(0, round), fill);
        let gutter_rect = Rect::from_min_size(egui::pos2(rect.left(), top), Vec2::new(gutter, row));
        painter.rect_filled(gutter_rect, corners(round, 0), c.gutter_background);
        let num = egui::pos2(gutter_rect.right() - 6.0, gutter_rect.center().y);
        let n = (i + 1).to_string();
        painter.text(
            num,
            egui::Align2::RIGHT_CENTER,
            n,
            font.clone(),
            c.gutter_text,
        );
        for (n, text) in cells.iter().enumerate() {
            if changed == Some(n) {
                let cell = Rect::from_min_size(egui::pos2(cell_x(n), top), Vec2::new(column, row));
                painter.rect_filled(cell.shrink(2.0), theme::radius::XS, c.changed_text);
            }
            let at = egui::pos2(cell_x(n) + 8.0, line.center().y);
            painter.text(at, egui::Align2::LEFT_CENTER, *text, font.clone(), c.text);
        }
    }
    let grid = egui::Stroke::new(1.0, c.table_grid_line);
    for i in 1..=rows.len() {
        painter.hline(rect.x_range(), head.bottom() + row * (i - 1) as f32, grid);
    }
    for n in 0..header.len() {
        painter.vline(cell_x(n), rect.y_range(), grid);
    }
    painter.rect_stroke(
        rect,
        theme::radius::SM,
        egui::Stroke::new(1.0, p.border),
        egui::StrokeKind::Inside,
    );
}

/// A line of the preview: its number, its text, its color and the columns of the highlights
/// in it.
type PreviewRow = (
    &'static str,
    &'static str,
    Color32,
    Vec<(usize, usize, Color32)>,
);

/// A few lines of a compare drawn in the colors of `c`: unchanged, removed, added, changed,
/// moved and conflicting lines, a missing line, a search hit, and selected text with the same
/// text pointed out after it, the code highlighted in the syntax colors of the dark or light
/// appearance.
fn preview(ui: &mut egui::Ui, c: &Colors, dark: bool) {
    let font = FontId::monospace(theme::size::dense());
    let row = preview_row_height(ui, &font);
    let rows: [PreviewRow; 9] = [
        (
            "1",
            "fn compare(left: &str, right: &str) {",
            c.text_background,
            vec![],
        ),
        (
            "2",
            "    let lines = split(left);",
            c.removed_line,
            vec![(8, 13, c.removed_text)],
        ),
        (
            "3",
            "    let rows = split(right);",
            c.added_line,
            vec![(8, 12, c.added_text)],
        ),
        (
            "4",
            "    report(&lines, Mode::Full);",
            c.changed_line,
            vec![(19, 29, c.changed_text)],
        ),
        ("5", "    let moved = true;", c.moved_line, vec![]),
        ("6", "<<<<<<< conflict", c.conflict_line, vec![]),
        ("", "", c.missing_line, vec![]),
        (
            "7",
            "    find(\"needle\");",
            c.text_background,
            vec![(10, 16, c.search_match)],
        ),
        // Selected text, drawn as the compare views draw it, and the same text after it.
        (
            "8",
            "    let size = lines.len() + lines.len();",
            c.text_background,
            vec![
                (15, 20, c.text_selection.gamma_multiply(0.8)),
                (29, 34, c.text_occurrence),
            ],
        ),
    ];
    let gutter = 34.0;
    let bar = 4.0;
    let width = ui.available_width();
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(width, row * rows.len() as f32), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, theme::radius::SM, c.text_background);
    let char_w = ui.fonts_mut(|f| f.glyph_width(&font, 'm'));
    let lines: Vec<String> = rows.iter().map(|r| r.1.to_string()).collect();
    let spans = crate::ui::syntax::highlight(&lines, "rs", dark);
    let last = rows.len() - 1;
    for (i, (num, text, bg, mark)) in rows.into_iter().enumerate() {
        let top = rect.top() + row * i as f32;
        let line = Rect::from_min_size(egui::pos2(rect.left(), top), Vec2::new(width, row));
        let gutter_rect = Rect::from_min_size(line.min, Vec2::new(gutter, row));
        // The first and last lines are rounded at the sample's corners, as its border is, so
        // their fills don't show past it.
        let round = |at: bool| if at { theme::radius::SM } else { 0 };
        let (first, end) = (i == 0, i == last);
        painter.rect_filled(
            gutter_rect,
            egui::CornerRadius {
                nw: round(first),
                sw: round(end),
                ..Default::default()
            },
            c.gutter_background,
        );
        painter.rect_filled(
            Rect::from_min_max(egui::pos2(gutter_rect.right(), top), line.max),
            egui::CornerRadius {
                ne: round(first),
                se: round(end),
                ..Default::default()
            },
            bg,
        );
        if bg != c.text_background {
            let color = if bg == c.conflict_line {
                c.conflict_marker
            } else if bg == c.added_line || bg == c.added_line_current {
                c.added_marker
            } else {
                c.change_marker
            };
            let r = Rect::from_min_size(egui::pos2(gutter - bar, top), Vec2::new(bar, row));
            painter.rect_filled(r.translate(Vec2::new(rect.left(), 0.0)), 0.0, color);
        }
        painter.text(
            egui::pos2(rect.left() + gutter - bar - 4.0, top + row / 2.0),
            egui::Align2::RIGHT_CENTER,
            num,
            font.clone(),
            c.gutter_text,
        );
        let x = rect.left() + gutter + 8.0;
        for (from, to, color) in mark {
            let r = Rect::from_min_size(
                egui::pos2(x + char_w * from as f32, top + 2.0),
                Vec2::new(char_w * (to - from) as f32, row - 4.0),
            );
            painter.rect_filled(r, theme::radius::XS, color);
        }
        // The sample is ASCII in a monospace font: a byte is a column.
        let line_spans = spans
            .as_ref()
            .and_then(|s| s.get(i))
            .filter(|s| !s.is_empty());
        match line_spans {
            Some(line_spans) => {
                for (range, color) in line_spans {
                    painter.text(
                        egui::pos2(x + char_w * range.start as f32, top + row / 2.0),
                        egui::Align2::LEFT_CENTER,
                        &text[range.clone()],
                        font.clone(),
                        *color,
                    );
                }
            }
            None => {
                painter.text(
                    egui::pos2(x, top + row / 2.0),
                    egui::Align2::LEFT_CENTER,
                    text,
                    font.clone(),
                    c.text,
                );
            }
        }
    }
    painter.rect_stroke(
        rect,
        theme::radius::SM,
        egui::Stroke::new(1.0, c.ui.border),
        egui::StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_filter_goes_to_the_section_that_has_what_it_finds() {
        let by = |search: &'static str| {
            move |section: Section, key: &'static str| filter_finds(search, section, key)
        };
        assert_eq!(
            section_for(by("text_selection"), Section::Ui),
            Some(Section::Diff)
        );
        assert_eq!(
            section_for(by("search"), Section::Syntax),
            Some(Section::Diff)
        );
        // The section shown stays while it lists some, and when no section does.
        assert_eq!(section_for(by("text"), Section::Ui), None);
        assert_eq!(section_for(by("no such color"), Section::Ui), None);
        assert_eq!(section_for(by(""), Section::Syntax), None);
    }

    #[test]
    fn the_search_colors_are_found_by_what_they_are_for() {
        for key in ["search_match", "text_occurrence", "text_selection"] {
            assert!(DIFF_KEYS.contains(&key));
            assert!(filter_finds("search", Section::Diff, key), "{key}");
        }
    }

    #[test]
    fn contrast_is_written_with_the_decimal_mark_of_the_language() {
        let was = crate::i18n::current_language();
        crate::i18n::set_language("de");
        assert_eq!(decimal("4.5".into()), "4,5");
        crate::i18n::set_language("ja");
        assert_eq!(decimal("4.5".into()), "4.5");
        crate::i18n::set_language(was);
    }

    #[test]
    fn colors_are_found_by_their_name_and_what_they_are_for() {
        // By name, whatever the case, and by what it is for, in the language in use.
        assert!(filter_finds(
            "LINE NUMBER BACKGROUND",
            Section::Diff,
            "gutter_background"
        ));
        assert!(filter_finds("in quotes", Section::Syntax, "string"));
        assert!(!filter_finds("in quotes", Section::Syntax, "keyword"));
    }

    #[test]
    fn the_built_in_light_and_dark_colors_are_all_readable_on_what_they_are_drawn_on() {
        for dark in [false, true] {
            let issues = contrast_issues(dark, &CustomTheme::default());
            assert!(issues.is_empty(), "dark {dark}: {issues:?}");
        }
    }

    #[test]
    fn colors_hard_to_read_are_found_and_said_against_what() {
        let mut theme = CustomTheme::default();
        // The built-in dark text is clear on its background.
        assert!(!contrast_issues(true, &theme).contains_key(&(Section::Ui, "text")));
        // Text almost the color of the background behind it is not.
        theme
            .colors_mut(Section::Ui)
            .insert("text".into(), "#202020".into());
        theme
            .colors_mut(Section::Ui)
            .insert("background".into(), "#232323".into());
        let issues = contrast_issues(true, &theme);
        let issue = issues[&(Section::Ui, "text")];
        assert!(
            issue.ratio < 1.2 && issue.min == theme_contrast::TEXT,
            "{issue:?}"
        );
        let tip = contrast_tip(&issue);
        assert!(
            tip.contains(names(issue.against.0, issue.against.1).0),
            "{tip}"
        );
        // Listed by the filter, which lists the colors set as well.
        let mut editor = ThemeEditor::new(&Config::default());
        editor.low_contrast_only = true;
        assert!(editor.lists(&theme, &issues)(Section::Ui, "text"));
        assert!(!editor.lists(&theme, &issues)(Section::Ui, "accent"));
        // Rows kept listed once they read well are those of the theme edited, not of one
        // loaded over it.
        editor
            .low_contrast_kept
            .insert((editor.dark, (Section::Ui, "accent")));
        assert!(editor.lists(&theme, &issues)(Section::Ui, "accent"));
        let mut cfg = Config::default();
        editor.load_preset(&mut cfg, 0);
        assert!(editor.low_contrast_kept.is_empty());
        editor.low_contrast_only = false;
        editor.changed_only = true;
        assert!(editor.lists(&theme, &issues)(Section::Ui, "background"));
        assert!(!editor.lists(&theme, &issues)(Section::Ui, "accent"));
    }

    #[test]
    fn restoring_previous_theme_recovers_colors_and_kde_setting() {
        let mut cfg = Config::default();
        let mut light = CustomTheme::default();
        light.diff.insert("added_line".into(), "#123456".into());
        cfg.previous_theme = Some(crate::config::PreviousTheme {
            light: light.clone(),
            dark: CustomTheme::default(),
            kde: true,
        });
        cfg.migrated_accessible_kde = true;
        restore_previous(&mut cfg);
        assert_eq!(cfg.light_colors, light);
        assert!(cfg.kde_colors);
        assert!(!cfg.migrated_accessible_kde && cfg.previous_theme.is_none());
    }

    #[test]
    fn the_editor_lists_every_color_of_each_section() {
        let plain = CustomTheme::default();
        for dark in [false, true] {
            assert_eq!(current(dark, &plain, Section::Ui).len(), UI_KEYS.len());
            assert_eq!(current(dark, &plain, Section::Diff).len(), DIFF_KEYS.len());
            assert_eq!(
                current(dark, &plain, Section::Syntax).len(),
                SYNTAX_KEYS.len()
            );
        }
        // A syntax color that is set shows, and a dotted one that is not takes its parent's.
        let mut t = CustomTheme::default();
        t.syntax.insert("string".into(), "#123456".into());
        let shown = current(false, &t, Section::Syntax);
        let at = |k: &str| shown[SYNTAX_KEYS.iter().position(|x| *x == k).unwrap()];
        assert_eq!(at("string"), Color32::from_rgb(0x12, 0x34, 0x56));
        assert_eq!(at("string.escape"), Color32::from_rgb(0x12, 0x34, 0x56));
        assert_ne!(at("comment"), Color32::from_rgb(0x12, 0x34, 0x56));
        let mut t = CustomTheme::default();
        t.diff.insert("added_line".into(), "#010203".into());
        let i = DIFF_KEYS.iter().position(|k| *k == "added_line").unwrap();
        assert_eq!(
            current(true, &t, Section::Diff)[i],
            Color32::from_rgb(1, 2, 3)
        );
    }

    /// How many of [`PRESETS`], first in the list, are accessible diff colors: they set no
    /// syntax colors, keeping the built-in ones.
    const ACCESSIBLE_PRESETS: usize = 2;

    #[test]
    fn every_ready_made_theme_loads_both_appearances() {
        for (i, (name, text)) in PRESETS.iter().enumerate() {
            let t = theme_file::import(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(t.name(), *name);
            let mut cfg = Config {
                kde_colors: true,
                ..Config::default()
            };
            let mut editor = ThemeEditor::new(&cfg);
            let (error, message) = editor.load_preset(&mut cfg, i);
            assert!(!error && message.contains(name), "{message}");
            assert!(!cfg.light_colors.is_default() && !cfg.dark_colors.is_default());
            // The accessible ones change the diff colors and keep the built-in syntax colors;
            // the others change the code's colors too, not only the interface's.
            for t in [&cfg.light_colors, &cfg.dark_colors] {
                if i < ACCESSIBLE_PRESETS {
                    assert!(!t.diff.is_empty(), "{name}: no diff colors");
                } else {
                    assert!(
                        t.syntax.len() >= 20,
                        "{name}: {} syntax colors",
                        t.syntax.len()
                    );
                }
            }
            assert!(!cfg.kde_colors);
        }
    }

    #[test]
    fn a_theme_file_of_the_folder_loads_like_an_import() {
        let mut cfg = Config {
            kde_colors: true,
            ..Config::default()
        };
        let mut editor = ThemeEditor::new(&cfg);
        let theme =
            theme_file::import(r##"{"name": "Dusk", "dark": {"ui": {"background": "#202020"}}}"##)
                .unwrap();
        editor.folder = vec![theme_folder::Entry {
            file: "dusk.json".into(),
            theme,
        }];
        assert_eq!(shown_name(&editor.folder[0]), "Dusk");
        let (error, message) = editor.load_file(&mut cfg, 0);
        assert!(!error && message.contains("dusk.json"), "{message}");
        // A file with only the dark appearance sets it and shows it; KDE colors give way.
        assert_eq!(cfg.dark_colors.name, "Dusk");
        assert!(cfg.light_colors.is_default());
        assert!(editor.dark && cfg.dark_mode && !cfg.kde_colors);
        assert!(editor.load_file(&mut cfg, 5).0);
    }

    #[test]
    fn the_appearance_switch_edits_the_other_appearance_while_kde_decides_it() {
        let mut cfg = Config::default();
        let mut editor = ThemeEditor::new(&cfg);
        editor.choose_appearance(&mut cfg, true);
        assert!(editor.dark && cfg.dark_mode && cfg.theme == ThemeMode::Dark);
        cfg.theme = ThemeMode::Light;
        cfg.dark_mode = false;
        editor.follow_appearance(&cfg);
        assert!(!editor.dark);
        // The KDE scheme keeps the application light: the switch still picks what is edited.
        cfg.kde_colors = true;
        editor.choose_appearance(&mut cfg, true);
        editor.follow_appearance(&cfg);
        assert!(editor.dark && !cfg.dark_mode && cfg.theme == ThemeMode::Light);
    }

    #[test]
    fn a_theme_of_one_appearance_names_both_and_the_loaded_entry_alone_is_marked() {
        let mut cfg = Config::default();
        let mut editor = ThemeEditor::new(&cfg);
        let dracula = PRESETS.iter().position(|(n, _)| *n == "Dracula").unwrap();
        editor.load_preset(&mut cfg, dracula);
        assert_eq!(editor.mark(&cfg), Some(Loaded::Preset(dracula)));
        // A file of the folder with the same name is not marked with it.
        let copy = theme_folder::Entry {
            file: "dracula-copy.json".into(),
            theme: theme_file::import(PRESETS[dracula].1).unwrap(),
        };
        editor.folder = vec![copy];
        assert_eq!(editor.mark(&cfg), Some(Loaded::Preset(dracula)));
        editor.load_file(&mut cfg, 0);
        assert_eq!(
            editor.mark(&cfg),
            Some(Loaded::File("dracula-copy.json".into()))
        );
        // Changed since, it is no longer the theme loaded.
        cfg.light_colors
            .ui
            .insert("accent".into(), "#123456".into());
        assert_eq!(editor.mark(&cfg), None);
        // A dark theme alone keeps the light colors, now under its name.
        let dusk =
            theme_file::import(r##"{"name": "Dusk", "dark": {"ui": {"background": "#202020"}}}"##)
                .unwrap();
        editor.take(&mut cfg, dusk, "dusk.json".into());
        assert_eq!(cfg.dark_colors.name, "Dusk");
        assert_eq!(cfg.light_colors.name, "Dusk");
        assert!(!cfg.light_colors.is_default());
        assert_eq!(editor.mark(&cfg), None);
    }

    #[test]
    fn importing_a_theme_file_sets_both_appearances_and_reset_all_clears_both() {
        let mut cfg = Config {
            kde_colors: true,
            ..Config::default()
        };
        let mut editor = ThemeEditor::new(&cfg);
        let file = r##"{"name": "Pair", "light": {"ui": {"background": "#EEEEEE"}},
                        "dark": {"ui": {"background": "#222222"}}}"##;
        let imported = theme_file::import(file).unwrap();
        let (error, _) = editor.take(&mut cfg, imported, "pair.json".into());
        assert!(!error);
        assert!(!cfg.kde_colors);
        assert_eq!(cfg.light_colors.ui["background"], "#EEEEEE");
        assert_eq!(cfg.dark_colors.ui["background"], "#222222");
        assert_eq!(cfg.dark_colors.name, "Pair");
        // A file with one appearance leaves the other one as it was.
        let dark_only = theme_file::import(r##"{"dark": {"ui": {"background": "#333333"}}}"##);
        editor.take(&mut cfg, dark_only.unwrap(), "dark.json".into());
        assert_eq!(cfg.light_colors.ui["background"], "#EEEEEE");
        assert_eq!(cfg.dark_colors.ui["background"], "#333333");
        reset_all(&mut cfg);
        assert!(cfg.light_colors.is_default() && cfg.dark_colors.is_default());
    }
}
