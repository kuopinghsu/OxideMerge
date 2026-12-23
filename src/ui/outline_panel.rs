//! The Outline, a list of the differences of the active tab with headings, search and filters,
//! and the Change inspector, which tells what changed at the difference selected and why it
//! counts. Both are docked beside the comparison, whatever kind of files it is of, and go by
//! what its view says it has selected: they keep no selection of their own, so the two cannot
//! disagree or send each other in circles.
use super::commands::Cmd;
use super::icons::{self, Icon};
use super::{theme, widgets};
use crate::config::PanelLayout;
use crate::core::change_explorer::ChangeKind;
use crate::core::diff::DiffOptions;
use crate::core::explain;
use crate::core::outline::{Item, Only, Outline, Place, Row};
use crate::i18n::{tr, trf};
use egui::containers::panel::PanelState;
use egui::{Key, Modifiers, Rect, Sense, Ui, Vec2};
use std::collections::{HashMap, HashSet};

/// A value that differs: its name, what each side has, and what is told of the two.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Value {
    pub name: String,
    pub sides: Vec<Option<String>>,
    pub note: String,
}

/// What the Change inspector tells of a difference.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    /// Names and values, such as lines or sizes.
    pub facts: Vec<(String, String)>,
    /// What each side has there, by the number of the side.
    pub excerpts: Vec<(usize, String)>,
    pub values: Vec<Value>,
    /// Why it counts as a difference or does not, a sentence each.
    pub why: Vec<String>,
    /// Its lines can be shown in the Text view, which is not the one shown.
    pub source: bool,
}

impl Details {
    pub fn fact(&mut self, name: &str, value: impl Into<String>) {
        self.facts.push((name.into(), value.into()));
    }
}

/// A view whose differences the panels can list and explain.
pub trait Navigable {
    /// The number of sides compared.
    fn sides(&self) -> usize;
    /// A number that changes when [`Self::outline`] would give another list; nothing while the
    /// files are being compared.
    fn outline_version(&mut self, ctx: &egui::Context) -> Option<u64>;
    fn outline(&self) -> Outline;
    /// What is selected.
    fn place(&self) -> Option<Place>;
    /// Selects `place` and brings it into view.
    fn go_to_place(&mut self, place: Place);
    fn details(&self, place: Place) -> Details;
    /// Whether the copy commands are about what is selected here.
    fn can_copy(&self) -> bool {
        true
    }
    /// Shows the lines of `place` in the Text view.
    fn open_source(&mut self, _place: Place) {}
}

/// A [`std::hash::Hasher`] for the versions of outlines.
pub fn hash_of(value: &impl std::hash::Hash) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(value)
}

/// The number of a new view, which no other has while the program runs: outlines of two views
/// are told apart by it, however alike the views are.
pub fn next_serial() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// What the rows were worked out for: the outline, the filter, the search, the headings folded
/// and the item selected.
type RowsFor = (u64, Only, String, u64, Option<usize>);

/// The panels of a tab.
#[derive(Default)]
pub struct Panels {
    version: Option<u64>,
    outline: Outline,
    places: HashMap<Place, usize>,
    counts: [usize; Only::ALL.len()],
    pub only: Only,
    pub search: String,
    folded: HashSet<u64>,
    /// Counts the changes of `folded`.
    folds: u64,
    rows: Vec<Row>,
    /// None of the rows has others below it, so none needs room for the sign that folds them.
    flat: bool,
    rows_for: Option<RowsFor>,
    /// The place last brought into view, so that the list only scrolls when it changes.
    revealed: Option<Place>,
    /// What was selected when the panels were last drawn.
    shown: Option<Place>,
    /// The line that the keyboard is on, where the place selected does not tell: a heading that
    /// has none, or one of several with the same place.
    heading: Option<usize>,
    details: Option<(u64, Place, Details)>,
    /// The panel opened last, the only one shown where there is no room beside the comparison.
    inspector_last: bool,
    was_open: (bool, bool),
    /// One of them lies over the comparison, for want of room beside it.
    over: bool,
    /// The list takes the keyboard when it is next drawn.
    focus: bool,
    #[cfg(test)]
    made: usize,
}

impl Panels {
    /// Takes up what the view has now. The outline is made again only when it is another.
    fn update(&mut self, nav: &mut dyn Navigable, ctx: &egui::Context) {
        let version = nav.outline_version(ctx);
        if version == self.version {
            return;
        }
        self.version = version;
        #[cfg(test)]
        {
            self.made += 1;
        }
        // The keyboard stays on its line when the list is made again, as when what is found in
        // the background goes into it.
        let heading = self.heading.and_then(|i| self.outline.items.get(i));
        let heading = heading.map(|item| item.id);
        self.outline = match version {
            Some(_) => nav.outline(),
            None => Outline::default(),
        };
        self.places = self
            .outline
            .items
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(i, item)| Some((item.place?, i)))
            .collect();
        // Where a heading leads to the same place as a difference, that is the difference.
        let differing = self.outline.items.iter().enumerate().rev();
        for (i, item) in differing.filter(|(_, item)| item.kind.is_some()) {
            self.places.extend(item.place.map(|place| (place, i)));
        }
        self.counts = self.outline.counts();
        self.heading = heading.and_then(|id| self.outline.items.iter().position(|i| i.id == id));
        self.revealed = None;
        self.rows_for = None;
        self.details = None;
    }

    /// Whether the view has something else now than what the panels last showed.
    pub fn outdated(&self, nav: &mut dyn Navigable, ctx: &egui::Context) -> bool {
        let open = self.was_open.0 || self.was_open.1;
        open && (nav.outline_version(ctx) != self.version || nav.place() != self.shown)
    }

    /// Whether Escape closes a panel that lies over the comparison.
    pub fn take_escape(&self) -> bool {
        self.over
    }

    /// Gives the list the keyboard once it is open.
    pub fn focus_list(&mut self) {
        self.focus = true;
        self.inspector_last = false;
    }

    /// Shows the inspector where there is room for only one of the two.
    pub fn inspector_first(&mut self) {
        self.inspector_last = true;
    }

    /// The lines of the list, with `chosen` always among them.
    fn update_rows(&mut self, chosen: Option<usize>) {
        let wanted = (
            self.version.unwrap_or_default(),
            self.only,
            self.search.clone(),
            self.folds,
            chosen,
        );
        if self.rows_for.as_ref() == Some(&wanted) {
            return;
        }
        self.rows = self
            .outline
            .rows(self.only, &self.search, &self.folded, chosen);
        self.flat = self.rows.iter().all(|r| r.folded.is_none());
        self.rows_for = Some(wanted);
    }

    fn fold(&mut self, item: usize, fold: bool) {
        let id = self.outline.items[item].id;
        let changed = match fold {
            true => self.folded.insert(id),
            false => self.folded.remove(&id),
        };
        self.folds += u64::from(changed);
    }

    /// Unfolds what is above `item`, so that it is listed.
    fn unfold_above(&mut self, item: usize) {
        for id in self.outline.above(item) {
            self.folds += u64::from(self.folded.remove(&id));
        }
    }

    #[cfg(test)]
    pub fn listed(&self) -> Vec<String> {
        let of = |row: &Row| {
            let item = &self.outline.items[row.item];
            let text = format!("{}{} | {}", "  ".repeat(item.depth), item.name, item.at);
            text.trim_end_matches([' ', '|']).to_owned()
        };
        self.rows.iter().map(of).collect()
    }

    #[cfg(test)]
    pub fn counts_of(&self, only: Only) -> usize {
        self.counts[Only::ALL.iter().position(|o| *o == only).unwrap()]
    }

    /// How many times the outline was made.
    #[cfg(test)]
    pub fn made(&self) -> usize {
        self.made
    }

    /// As when the view has something new.
    #[cfg(test)]
    pub fn make_again(&mut self) {
        self.version = None;
        self.revealed = None;
    }

    #[cfg(test)]
    pub fn told(&self) -> Option<&Details> {
        self.details.as_ref().map(|d| &d.2)
    }
}

const OUTLINE_MIN: f32 = 200.0;
const OUTLINE_DEFAULT: f32 = 280.0;
const INSPECTOR_MIN: f32 = 240.0;
const INSPECTOR_DEFAULT: f32 = 320.0;
const INSPECTOR_MAX: f32 = 640.0;
const BELOW_MIN: f32 = 120.0;
const BELOW_DEFAULT: f32 = 220.0;
/// The height a comparison keeps with the inspector below it.
const MIN_COMPARE_HEIGHT: f32 = 260.0;
const INDENT: f32 = 14.0;

/// Where a panel goes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Edge {
    Left,
    Right,
    Below,
}

/// The names the sizes of the panels of a kind of comparison are kept under.
fn memories(kind: &str) -> [String; 3] {
    ["outline", "inspector", "inspector_below"].map(|panel| format!("{panel}_{kind}"))
}

fn stored_size(ctx: &egui::Context, memory: &str) -> Option<Vec2> {
    let state = PanelState::load(ctx, widgets::remembered(memory))?;
    Some(state.size())
}

/// `layout` with the sizes the panels of `kind` have been dragged to, to be saved.
pub fn with_sizes(ctx: &egui::Context, kind: &str, layout: &PanelLayout) -> PanelLayout {
    let [outline, right, below] = memories(kind).map(|m| stored_size(ctx, &m));
    let mut layout = layout.clone();
    layout.sizes = [
        outline.map_or(0.0, |s| s.x),
        right.map_or(0.0, |s| s.x),
        below.map_or(0.0, |s| s.y),
    ]
    .map(f32::round);
    layout
}

/// Gives the panels of `kind` the sizes saved in `layout`, or without one their default sizes.
pub fn restore_sizes(ctx: &egui::Context, kind: &str, layout: Option<&PanelLayout>) {
    let sizes = layout.map_or([0.0; 3], |l| l.sizes);
    for (i, memory) in memories(kind).iter().enumerate() {
        let id = widgets::remembered(memory);
        let size = sizes[i];
        ctx.data_mut(|d| {
            d.remove::<PanelState>(id);
            if size.is_finite() && size > 0.0 {
                let size = match i {
                    2 => Vec2::new(1.0, size),
                    _ => Vec2::new(size, 1.0),
                };
                let outer_rect = Rect::from_min_size(egui::Pos2::ZERO, size);
                d.insert_persisted(id, PanelState { outer_rect });
            }
        });
    }
}

/// Draws a panel at an edge of `ui`, or over it with `over`. Returns whether a click beside it
/// asks to close it, for one drawn over the comparison.
fn dock(
    ui: &mut Ui,
    id: egui::Id,
    memory: &str,
    edge: Edge,
    over: bool,
    add: impl FnOnce(&mut Ui),
) -> bool {
    use crate::ui::tabs::MIN_COMPARE_WIDTH;
    let p = widgets::pal(ui);
    let frame = egui::Frame::new()
        .fill(p.frame_background)
        .stroke(egui::Stroke::new(1.0_f32, p.border))
        .inner_margin(egui::Margin::symmetric(theme::space::MD, theme::space::SM));
    let panel_id = widgets::remembered(memory);
    if over {
        let full = ui.max_rect();
        let wanted = stored_size(ui.ctx(), memory).map_or(OUTLINE_DEFAULT, |s| s.x);
        let width = wanted.max(OUTLINE_MIN).min(full.width() * 0.92);
        let mut rect = full;
        match edge {
            Edge::Left => rect.set_width(width),
            _ => rect.min.x = full.right() - width,
        }
        // Over the comparison, which is drawn after this in a layer below.
        let dim = egui::Area::new(id.with("dim"))
            .order(egui::Order::Middle)
            .fixed_pos(full.min)
            .show(ui.ctx(), |ui| {
                let (rect, response) = ui.allocate_exact_size(full.size(), Sense::CLICK);
                let shade = egui::Color32::from_black_alpha(48);
                ui.painter().rect_filled(rect, 0.0, shade);
                let label = tr("btn.close");
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
                response.clicked()
            })
            .inner;
        let title = match edge {
            Edge::Left => "outline.title",
            _ => "inspector.title",
        };
        let area = egui::Area::new(id.with("over"))
            .order(egui::Order::Foreground)
            .fixed_pos(rect.min)
            .default_size(rect.size())
            .sense(Sense::click())
            .show(ui.ctx(), |ui| {
                ui.set_min_size(rect.size());
                ui.set_max_size(rect.size());
                let margin = frame.total_margin().sum();
                frame.show(ui, |ui| {
                    ui.set_min_size((rect.size() - margin).max(Vec2::splat(1.0)));
                    add(ui);
                });
            });
        let info = || egui::WidgetInfo::labeled(egui::Role::Group, true, tr(title));
        area.response.widget_info(info);
        let free = !widgets::modal_open(ui.ctx()) && !egui::Popup::is_any_open(ui.ctx());
        let escape = |i: &mut egui::InputState| i.consume_key(Modifiers::NONE, Key::Escape);
        return dim || free && ui.input_mut(escape);
    }
    let room = ui.available_size();
    let panel = match edge {
        Edge::Left => egui::Panel::left(panel_id)
            .default_size(OUTLINE_DEFAULT)
            .size_range(OUTLINE_MIN..=(room.x - MIN_COMPARE_WIDTH).max(OUTLINE_MIN)),
        Edge::Right => {
            let most = (room.x - MIN_COMPARE_WIDTH).clamp(INSPECTOR_MIN, INSPECTOR_MAX);
            egui::Panel::right(panel_id)
                .default_size(INSPECTOR_DEFAULT)
                .size_range(INSPECTOR_MIN..=most)
        }
        Edge::Below => egui::Panel::bottom(panel_id)
            .default_size(BELOW_DEFAULT)
            .size_range(BELOW_MIN..=(room.y - MIN_COMPARE_HEIGHT).max(BELOW_MIN)),
    };
    // egui keeps the size with the place of the panel in the window. It is copied from and to
    // one of its own, which a workspace can save and restore.
    let kept = ui.scope_id().with(panel_id);
    ui.data_mut(|d| match d.get_persisted::<PanelState>(panel_id) {
        Some(state) => d.insert_persisted(kept, state),
        None => d.remove::<PanelState>(kept),
    });
    panel.resizable(true).frame(frame).show(ui, add);
    if let Some(state) = PanelState::load(ui.ctx(), kept) {
        ui.data_mut(|d| d.insert_persisted(panel_id, state));
    }
    false
}

/// Draws the panels of `layout` that are open around the comparison, which then gets the room
/// left in `ui`. `can` tells which commands do something now. Returns the command chosen.
#[allow(clippy::too_many_arguments)]
pub fn show(
    ui: &mut Ui,
    id: egui::Id,
    kind: &str,
    panels: &mut Panels,
    layout: &mut PanelLayout,
    nav: &mut dyn Navigable,
    can: &dyn Fn(Cmd) -> bool,
) -> Option<Cmd> {
    use crate::ui::tabs::MIN_COMPARE_WIDTH;
    let open = (layout.outline, layout.inspector);
    if open != panels.was_open {
        panels.inspector_last = open.1 && !panels.was_open.1 || !open.0;
        panels.was_open = open;
    }
    panels.over = false;
    if !open.0 && !open.1 {
        return None;
    }
    panels.update(nav, ui.ctx());
    let [outline_memory, right_memory, below_memory] = memories(kind);
    let room = ui.available_size();
    let mut picked = None;
    let outline_docks = room.x >= MIN_COMPARE_WIDTH + OUTLINE_MIN;
    if open.0 && (outline_docks || !(open.1 && panels.inspector_last)) {
        let mut close = false;
        let id = id.with("outline");
        panels.over = !outline_docks;
        close |= dock(ui, id, &outline_memory, Edge::Left, !outline_docks, |ui| {
            close = outline_ui(ui, id, panels, nav)
        });
        layout.outline &= !close;
    }
    if open.1 {
        let room = ui.available_size();
        let fits_right = room.x >= MIN_COMPARE_WIDTH + INSPECTOR_MIN;
        let fits_below = room.y >= MIN_COMPARE_HEIGHT + BELOW_MIN;
        let edge = match layout.inspector_below {
            true if fits_below => Edge::Below,
            false if !fits_right && fits_below && outline_docks => Edge::Below,
            _ => Edge::Right,
        };
        let over = edge == Edge::Right && !fits_right;
        // With no room for either, the panel opened last is the one shown.
        if !over || !open.0 || outline_docks || panels.inspector_last {
            let memory = match edge {
                Edge::Below => &below_memory,
                _ => &right_memory,
            };
            let mut close = false;
            let id = id.with("inspector");
            panels.over |= over;
            close |= dock(ui, id, memory, edge, over, |ui| {
                close = inspector_ui(ui, id, panels, layout, nav, can, &mut picked);
            });
            layout.inspector &= !close;
        }
    }
    panels.shown = nav.place();
    picked
}

/// Lists why there is no result.
pub fn list_error(out: &mut Outline, error: &str) {
    let text = format!("{}: {error}", tr("status.error"));
    out.push(0, &text, String::new(), None);
}

/// The heading of a panel, with the buttons `add` puts before the one that closes it. Returns
/// whether that was clicked.
fn heading(ui: &mut Ui, title: &str, tip: &str, add: impl FnOnce(&mut Ui)) -> bool {
    widgets::button_row(ui, |ui| {
        ui.label(egui::RichText::new(title).font(theme::semibold(theme::size::body())));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = widgets::icon_button(ui, Icon::Close, tip).clicked();
            add(ui);
            close
        })
        .inner
    })
    .inner
}

/// The sign and color of what an item is, so that color alone never tells it.
fn sign(ui: &Ui, item: &Item) -> (&'static str, egui::Color32) {
    let p = widgets::pal(ui);
    let c = theme::colors(ui.visuals().dark_mode);
    let Some(kind) = item.kind else {
        return ("", p.text_dim);
    };
    let (sign, color) = match kind {
        _ if item.marks.conflict => ("!", p.danger),
        _ if item.marks.ambiguous => ("?", p.warning),
        ChangeKind::Added => ("+", c.added_marker),
        ChangeKind::Removed => ("−", c.removed_marker),
        ChangeKind::Modified => ("~", c.modified),
        ChangeKind::Moved => ("↕", c.moved),
        ChangeKind::Conflict => ("!", p.danger),
        ChangeKind::Ambiguous => ("?", p.warning),
    };
    (
        sign,
        if item.marks.ignored {
            p.text_dim
        } else {
            color
        },
    )
}

/// What an item is, in words.
fn told(item: &Item) -> String {
    let mut parts = Vec::new();
    parts.extend(item.kind.map(|kind| tr(kind.word_key())));
    let marks = [
        (
            item.marks.conflict,
            "changes.conflict",
            ChangeKind::Conflict,
        ),
        (
            item.marks.ambiguous,
            "analysis.ambiguous",
            ChangeKind::Ambiguous,
        ),
    ];
    for (on, key, kind) in marks {
        if on && item.kind != Some(kind) {
            parts.push(tr(key));
        }
    }
    if item.marks.ignored {
        parts.push(tr("outline.is_ignored"));
    }
    if item.marks.unreviewed {
        parts.push(tr("workspace.unreviewed"));
    }
    parts.join(" · ")
}

/// The Outline. Returns whether it is to be closed.
fn outline_ui(ui: &mut Ui, id: egui::Id, panels: &mut Panels, nav: &mut dyn Navigable) -> bool {
    let close = heading(ui, tr("outline.title"), tr("outline.close"), |_| {});
    let search = ui.add(
        egui::TextEdit::singleline(&mut panels.search)
            .hint_text(tr("outline.search"))
            .char_limit(256)
            .desired_width(f32::INFINITY),
    );
    let typed = panels.search.clone();
    search.widget_info(|| {
        let mut info = egui::WidgetInfo::text_edit(true, &typed, &typed, "");
        info.label = Some(tr("outline.search").into());
        info
    });
    // Both keys are for the field: they would close the tab, or open what is selected in a list
    // of files.
    let pressed = |ui: &Ui, key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    if search.has_focus() {
        let keys = egui::EventFilter {
            tab: false,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: true,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(search.id, keys));
        if pressed(ui, Key::Escape) {
            match panels.search.is_empty() {
                true => search.surrender_focus(),
                false => panels.search.clear(),
            }
        }
    }
    let entered = !search.has_focus() && search.lost_focus() && pressed(ui, Key::Enter);
    ui.add_space(f32::from(theme::space::XS));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(f32::from(theme::space::XS));
        for (i, only) in Only::ALL.into_iter().enumerate() {
            // Only the filters that list something, besides the two that are always there.
            let always = matches!(only, Only::All | Only::Changed);
            let on = panels.only == only;
            if !always && !on && panels.counts[i] == 0 {
                continue;
            }
            let count = Some(panels.counts[i]);
            if widgets::filter_chip(ui, on, tr(only.key()), count, None).clicked() {
                panels.only = if on { Only::All } else { only };
            }
        }
    });
    ui.add_space(f32::from(theme::space::XS));
    if panels.version.is_none() {
        // The list gets the keyboard when it is there, but not from what the user went to
        // meanwhile.
        let gone = ui.input(|i| i.pointer.any_pressed() || i.key_pressed(Key::Tab));
        panels.focus &= !gone && !widgets::typing(ui.ctx());
        if entered {
            search.request_focus();
        }
        ui.weak(tr("msg.comparing"));
        return close;
    }
    let place = nav.place();
    let chosen = place.and_then(|p| panels.places.get(&p).copied());
    if place != panels.revealed {
        // Selected in the comparison, or by a step to the next difference.
        if let Some(item) = chosen {
            panels.unfold_above(item);
        }
        if chosen.is_some() && place != panels.shown {
            panels.heading = None;
        }
    }
    panels.update_rows(chosen);
    if panels.rows.is_empty() {
        let key = match panels.outline.items.is_empty() {
            true => "outline.none",
            false => "outline.no_match",
        };
        // There is no list to go to, now or while something else is typed. What is typed next
        // must not go to the files.
        panels.focus = false;
        if entered {
            search.request_focus();
        }
        ui.weak(tr(key));
        return close;
    }
    panels.focus |= entered;
    let target = (place != panels.revealed)
        .then(|| {
            let at = panels.heading.or(chosen);
            panels.rows.iter().position(|r| Some(r.item) == at)
        })
        .flatten();
    panels.revealed = place;
    rows_ui(ui, id, panels, nav, chosen, target);
    if panels.outline.left_out > 0 {
        let n = panels.outline.left_out.to_string();
        ui.weak(trf("outline.left_out", &[("n", n)]));
    }
    close
}

fn rows_ui(
    ui: &mut Ui,
    id: egui::Id,
    panels: &mut Panels,
    nav: &mut dyn Navigable,
    chosen: Option<usize>,
    target: Option<usize>,
) {
    let height = widgets::pick_row_height();
    ui.spacing_mut().item_spacing.y = 0.0;
    let footer = if panels.outline.left_out > 0 {
        height
    } else {
        0.0
    };
    let current = panels.heading.or(chosen);
    let mut step = None;
    let keyboard = id.with("keyboard");
    if std::mem::take(&mut panels.focus) {
        ui.memory_mut(|m| m.request_focus(keyboard));
    }
    if ui.memory(|m| m.has_focus(keyboard)) {
        step = keys(ui, panels, current);
    }
    let mut clicked = None;
    let mut toggled = None;
    let view = (ui.available_height() - footer).max(height);
    let mut scroll = egui::ScrollArea::vertical()
        .id_salt(id.with("rows"))
        .max_height(view)
        .auto_shrink([false, false]);
    let target = target.or(match step {
        Some(Step::To(row)) => Some(row),
        _ => None,
    });
    if let Some(row) = target {
        let top = row as f32 * height;
        let shown = ui
            .data(|d| d.get_temp::<f32>(id.with("offset")))
            .unwrap_or(0.0);
        // A row in sight stays where it is, so that steps do not make the list jump.
        if top < shown || top + height > shown + view {
            scroll = scroll.vertical_scroll_offset((top - (view - height) / 2.0).max(0.0));
        }
    }
    let rows = std::mem::take(&mut panels.rows);
    let output = scroll.show_rows(ui, height, rows.len(), |ui, range| {
        for row in &rows[range] {
            let size = Vec2::new(ui.available_width(), height);
            let (rect, response) = ui.allocate_exact_size(size, Sense::CLICK);
            let item = &panels.outline.items[row.item];
            let on = current == Some(row.item);
            let mut label = item.name.clone();
            for part in [item.at.clone(), told(item)] {
                if !part.is_empty() {
                    label = format!("{label}, {part}");
                }
            }
            if row.outside {
                label = format!("{label}, {}", tr("outline.outside"));
            }
            response
                .widget_info(|| egui::WidgetInfo::selected(egui::Role::TreeItem, true, on, &label));
            let fold = paint_row(ui, rect, item, row, (on, response.hovered(), panels.flat));
            let on_fold = |p: Option<egui::Pos2>| p.is_some_and(|p| fold.contains(p));
            if response.clicked() {
                match row.folded {
                    Some(_) if on_fold(response.interact_pointer_pos()) => toggled = Some(*row),
                    Some(_) if item.place.is_none() => toggled = Some(*row),
                    _ => clicked = Some(row.item),
                }
            }
            if row.folded.is_some() && response.double_clicked() && item.place.is_some() {
                toggled = Some(*row);
            }
            response.on_hover_text(label);
        }
    });
    let offset = output.state.clamped_offset().y;
    ui.data_mut(|d| d.insert_temp(id.with("offset"), offset));
    let pressed = clicked.or(toggled.map(|r| r.item)).is_some();
    keyboard_ui(ui, keyboard, output.inner_rect, panels, current, pressed);
    match step {
        Some(Step::To(row)) => clicked = rows.get(row).map(|r| r.item),
        Some(Step::Fold(item, fold)) => panels.fold(item, fold),
        None => {}
    }
    panels.rows = rows;
    if let Some(row) = toggled {
        panels.fold(row.item, row.folded == Some(false));
        panels.heading = Some(row.item).filter(|&i| panels.outline.items[i].place.is_none());
    } else if let Some(item) = clicked {
        match panels.outline.items[item].place {
            Some(place) => {
                nav.go_to_place(place);
                let told = nav.place() == Some(place) && panels.places.get(&place) == Some(&item);
                panels.heading = (!told).then_some(item);
                // It is in sight already.
                panels.revealed = nav.place();
            }
            None => panels.heading = Some(item),
        }
    }
}

/// What a key does in the list.
enum Step {
    /// Go to this row.
    To(usize),
    /// Fold or unfold this item.
    Fold(usize, bool),
}

fn keys(ui: &Ui, panels: &Panels, current: Option<usize>) -> Option<Step> {
    let at = panels.rows.iter().position(|r| Some(r.item) == current);
    let last = panels.rows.len().checked_sub(1)?;
    let page = (ui.available_height() / widgets::pick_row_height()).max(2.0) as usize - 1;
    let pressed = |key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
    if pressed(Key::ArrowDown) {
        return Some(Step::To(at.map_or(0, |a| (a + 1).min(last))));
    }
    if pressed(Key::ArrowUp) {
        return Some(Step::To(at.map_or(last, |a| a.saturating_sub(1))));
    }
    if pressed(Key::PageDown) {
        return Some(Step::To(at.map_or(0, |a| (a + page).min(last))));
    }
    if pressed(Key::PageUp) {
        return Some(Step::To(at.map_or(0, |a| a.saturating_sub(page))));
    }
    if pressed(Key::Home) {
        return Some(Step::To(0));
    }
    if pressed(Key::End) {
        return Some(Step::To(last));
    }
    let (left, right) = (pressed(Key::ArrowLeft), pressed(Key::ArrowRight));
    let row = panels.rows.get(at?)?;
    match row.folded {
        Some(false) if left => Some(Step::Fold(row.item, true)),
        Some(true) if right => Some(Step::Fold(row.item, false)),
        _ if left => {
            // To the heading it is below.
            let depth = panels.outline.items[row.item].depth;
            let above = |r: &Row| panels.outline.items[r.item].depth < depth;
            panels.rows[..at?].iter().rposition(above).map(Step::To)
        }
        Some(false) if right => Some(Step::To((at? + 1).min(last))),
        _ => None,
    }
}

/// Gives the whole list one place in the Tab order, named after the item the keyboard is on.
fn keyboard_ui(
    ui: &Ui,
    id: egui::Id,
    rect: Rect,
    panels: &Panels,
    current: Option<usize>,
    pressed: bool,
) {
    let response = ui.interact(rect, id, Sense::focusable_noninteractive());
    let label = match current.and_then(|i| panels.outline.items.get(i)) {
        Some(item) => format!("{}: {}", tr("outline.title"), item.name),
        None => tr("outline.title").to_owned(),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Tree, true, &label));
    if pressed {
        response.request_focus();
    }
    if response.has_focus() {
        let keys = egui::EventFilter {
            tab: false,
            horizontal_arrows: true,
            vertical_arrows: true,
            escape: false,
        };
        ui.memory_mut(|m| m.set_focus_lock_filter(id, keys));
        widgets::focus_ring(ui, &response, rect.shrink(1.0), theme::radius::XS);
    }
}

/// Paints a line of the list and returns where a click folds it.
fn paint_row(
    ui: &Ui,
    rect: Rect,
    item: &Item,
    row: &Row,
    (on, hovered, flat): (bool, bool, bool),
) -> Rect {
    let p = widgets::pal(ui);
    let indent = INDENT * item.depth.min(12) as f32;
    let mark = theme::icon_px(12.0);
    let fold = Rect::from_min_size(
        egui::pos2(rect.left() + indent, rect.top()),
        Vec2::new(if flat { 2.0 } else { mark + 6.0 }, rect.height()),
    );
    if !ui.is_rect_visible(rect) {
        return fold;
    }
    let painter = ui.painter_at(rect);
    let fill = match (on, hovered) {
        (true, _) => p.item_selected,
        (_, true) => p.item_hover,
        _ => egui::Color32::TRANSPARENT,
    };
    painter.rect_filled(rect, theme::radius::SM, fill);
    if let Some(folded) = row.folded {
        let icon = match folded {
            true => Icon::ChevronRight,
            false => Icon::ChevronDown,
        };
        let at = Rect::from_center_size(fold.center(), Vec2::splat(mark));
        icons::paint(&painter, at, icon, p.text_dim);
    }
    let font = egui::FontId::proportional(theme::size::control());
    let (symbol, color) = sign(ui, item);
    let mut left = fold.right() + 2.0;
    if !symbol.is_empty() {
        let strong = theme::semibold(theme::size::control());
        painter.text(
            egui::pos2(left + 5.0, rect.center().y),
            egui::Align2::CENTER_CENTER,
            symbol,
            strong,
            color,
        );
        left += 14.0;
    }
    let small = egui::FontId::proportional(theme::size::small());
    let mut at = item.at.clone();
    if row.folded == Some(true) && item.below > 0 {
        at = item.below.to_string();
    }
    let right = rect.right() - 6.0;
    // The place gets at most half of the line, and gives way to the name.
    let room = ((right - left) * 0.5).max(0.0);
    let place = widgets::elided_galley(ui, &at, small, room, p.text_dim);
    let place_left = right - place.size().x;
    let text = match item.marks.ignored || row.outside {
        true => p.text_dim,
        false => p.text,
    };
    let name_room = (place_left - left - 8.0).max(0.0);
    let name = widgets::elided_galley(ui, &item.name, font, name_room, text);
    let y = |galley: &egui::Galley| rect.center().y - galley.size().y / 2.0;
    painter.galley(egui::pos2(left, y(&name)), name, text);
    painter.galley(egui::pos2(place_left, y(&place)), place, p.text_dim);
    if row.outside {
        // The filter would leave it out; it is here because it is selected.
        let line = rect.bottom() - 1.0;
        let stroke = egui::Stroke::new(1.0_f32, p.border_strong);
        painter.extend(egui::Shape::dashed_line(
            &[egui::pos2(left, line), egui::pos2(rect.right() - 6.0, line)],
            stroke,
            3.0,
            3.0,
        ));
    }
    fold
}

/// The Change inspector. Returns whether it is to be closed.
fn inspector_ui(
    ui: &mut Ui,
    id: egui::Id,
    panels: &mut Panels,
    layout: &mut PanelLayout,
    nav: &mut dyn Navigable,
    can: &dyn Fn(Cmd) -> bool,
    picked: &mut Option<Cmd>,
) -> bool {
    let close = heading(ui, tr("inspector.title"), tr("inspector.close"), |ui| {
        let (icon, key) = match layout.inspector_below {
            true => (Icon::Sidebar, "inspector.to_right"),
            false => (Icon::BottomPane, "inspector.to_bottom"),
        };
        if widgets::icon_button(ui, icon, tr(key)).clicked() {
            layout.inspector_below ^= true;
        }
    });
    let place = nav.place();
    let known = place.filter(|p| panels.places.contains_key(p));
    if let (Some(place), Some(version)) = (known, panels.version) {
        let current = panels.details.as_ref();
        if current.is_none_or(|d| (d.0, d.1) != (version, place)) {
            panels.details = Some((version, place, nav.details(place)));
        }
    } else {
        panels.details = None;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(f32::from(theme::space::XS));
        let source = panels.details.as_ref().is_some_and(|d| d.2.source);
        let buttons = [
            (Cmd::PrevDiff, Icon::Prev),
            (Cmd::NextDiff, Icon::Next),
            (Cmd::CopyLeft, Icon::CopyLeft),
            (Cmd::CopyRight, Icon::CopyRight),
        ];
        for (cmd, icon) in buttons {
            let copies = matches!(cmd, Cmd::CopyLeft | Cmd::CopyRight);
            if copies && (known.is_none() || !nav.can_copy()) {
                continue;
            }
            if can(cmd) && widgets::icon_button(ui, icon, &cmd.tip()).clicked() {
                *picked = Some(cmd);
            }
        }
        for cmd in [
            Cmd::ToggleBookmark,
            Cmd::ReviewComment,
            Cmd::CopyChangeLocation,
        ] {
            if known.is_some() && can(cmd) && widgets::compact_button(ui, tr(cmd.label())).clicked()
            {
                *picked = Some(cmd);
            }
        }
        if let Some(place) = known.filter(|_| source) {
            if widgets::compact_button(ui, tr("inspector.source")).clicked() {
                nav.open_source(place);
            }
        }
    });
    ui.add_space(f32::from(theme::space::XS));
    let Some((_, place, details)) = &panels.details else {
        let key = match panels.version {
            Some(_) => "inspector.none",
            None => "msg.comparing",
        };
        ui.weak(tr(key));
        return close;
    };
    let items = &panels.outline.items;
    let same = |&i: &usize| items[i].place == Some(*place) && items[i].kind.is_some();
    let chosen = panels.heading.filter(same);
    let item = &items[chosen.unwrap_or(panels.places[place])];
    egui::ScrollArea::vertical()
        .id_salt(id.with(place))
        .auto_shrink([false, false])
        .show(ui, |ui| details_ui(ui, item, details, nav.sides()));
    close
}

fn details_ui(ui: &mut Ui, item: &Item, details: &Details, sides: usize) {
    ui.spacing_mut().item_spacing.y = f32::from(theme::space::XS);
    // Lines of text and not of controls.
    ui.spacing_mut().interact_size.y = 0.0;
    let (symbol, color) = sign(ui, item);
    ui.horizontal_wrapped(|ui| {
        if !symbol.is_empty() {
            ui.label(egui::RichText::new(symbol).color(color).strong());
        }
        let name = egui::RichText::new(&item.name).font(theme::semibold(theme::size::body()));
        ui.add(egui::Label::new(name).wrap());
    });
    let told = told(item);
    if !told.is_empty() {
        ui.colored_label(color, told);
    }
    for (name, value) in &details.facts {
        ui.horizontal_wrapped(|ui| {
            ui.weak(format!("{name}:"));
            ui.add(egui::Label::new(value).wrap().selectable(true));
        });
    }
    if !details.why.is_empty() {
        let key = match item.counts() {
            true => "inspector.why",
            false => "inspector.why_not",
        };
        section(ui, tr(key));
        for why in &details.why {
            ui.add(egui::Label::new(why).wrap().selectable(true));
        }
    }
    let mono = |text: &str| egui::RichText::new(text).monospace();
    for (side, text) in &details.excerpts {
        ui.add_space(f32::from(theme::space::XS));
        widgets::side_chip(ui, *side, sides);
        egui::Frame::new()
            .fill(ui.visuals().extreme_bg_color)
            .inner_margin(4.0)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.add(egui::Label::new(mono(text)).wrap().selectable(true));
            });
    }
    if !details.values.is_empty() {
        section(ui, tr("inspector.values"));
    }
    for value in &details.values {
        ui.add_space(f32::from(theme::space::XS));
        ui.label(egui::RichText::new(&value.name).strong());
        for (side, text) in value.sides.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                widgets::side_chip(ui, side, sides);
                match text {
                    Some(text) => {
                        ui.add(egui::Label::new(mono(text)).wrap().selectable(true));
                    }
                    None => {
                        ui.weak(tr("analysis.tree_missing"));
                    }
                }
            });
        }
        if !value.note.is_empty() {
            ui.add(egui::Label::new(&value.note).wrap().selectable(true));
        }
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(f32::from(theme::space::SM));
    ui.label(egui::RichText::new(title).font(theme::semibold(theme::size::control())));
}

/// The reasons of [`explain::lines`] in words.
pub fn reasons(found: explain::Reasons, opts: &DiffOptions, out: &mut Details) {
    let names = |options: &[explain::Leaves]| {
        let names: Vec<&str> = options.iter().map(|o| tr(o.key())).collect();
        names.join(", ")
    };
    let mut tell = |text: String| {
        if !out.why.contains(&text) {
            out.why.push(text);
        }
    };
    if found.same_text {
        tell(tr("explain.same_text").into());
    }
    if !found.left_out_by.is_empty() {
        let options = names(&found.left_out_by);
        tell(trf("explain.left_out_by", &[("options", options)]));
    }
    if !found.same_with.is_empty() {
        let options = names(&found.same_with);
        tell(trf("explain.same_with", &[("options", options)]));
    }
    if let Some(step) = &found.largest_step {
        tell(trf("explain.largest_step", &[("n", step.to_string())]));
        if opts.numeric_tolerance_enabled {
            let value = format!("±{}", opts.numeric_tolerance);
            tell(trf("table.tolerance_is", &[("value", value)]));
        }
    }
    if let Some([a, b]) = &found.compared_as {
        let shown = format!("“{}” ↔ “{}”", shorten(a), shorten(b));
        tell(trf("explain.compared_as", &[("lines", shown)]));
    }
}

/// Why lines count or do not, in general, for those no option is the reason of.
pub fn lines_reason(ignored: bool, missing: bool) -> String {
    let key = match (ignored, missing) {
        (true, _) => "explain.lines_left_out",
        (_, true) => "explain.lines_missing",
        _ => "explain.lines_differ",
    };
    tr(key).to_owned()
}

/// `text` for the inspector: its first lines, the rest counted.
pub fn excerpt<'a>(lines: impl ExactSizeIterator<Item = &'a String>) -> String {
    const LINES: usize = 12;
    let total = lines.len();
    let mut out: Vec<String> = lines.take(LINES).map(|l| shorten(l)).collect();
    if total > LINES {
        let n = (total - LINES).to_string();
        out.push(trf("inspector.more_lines", &[("n", n)]));
    }
    out.join("\n")
}

/// `text` cut to a length that can be read at a glance.
pub fn shorten(text: &str) -> String {
    const MOST: usize = 400;
    match text.char_indices().nth(MOST) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}
