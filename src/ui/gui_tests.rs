//! Headless end-to-end tests of the main window. Each test drives the real application one
//! frame at a time with pointer, keyboard, text and file-drop input, finds widgets by the names
//! they give assistive technologies, and checks the views and files that result. A failing test
//! leaves what the window last showed in `target/gui-tests/<test>.txt`.

use super::*;
use crate::core::diff::BlockKind;
use egui::{accesskit, Event, Modifiers, PointerButton, Pos2, Rect};
use std::time::{Duration, Instant};

const SCREEN: egui::Vec2 = egui::vec2(1280.0, 820.0);

#[derive(Clone)]
struct Widget {
    role: accesskit::Role,
    label: String,
    rect: Rect,
    enabled: bool,
    /// Read out when it changes (a live region).
    live: Option<accesskit::Live>,
    /// The state of a check box or switch.
    toggled: Option<accesskit::Toggled>,
}

#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

struct Gui {
    name: &'static str,
    /// The window's size in points.
    screen: egui::Vec2,
    ctx: egui::Context,
    app: OxideMergeApp,
    frame: eframe::Frame,
    time: f64,
    events: Vec<Event>,
    modifiers: Modifiers,
    dropped: Vec<PathBuf>,
    /// Files dragged over the window, not yet dropped.
    hovered: Vec<PathBuf>,
    focused: bool,
    /// In drawing order, so later widgets are on top.
    widgets: Vec<Widget>,
    /// Every control that can be clicked or set, named or not.
    controls: Vec<Widget>,
    /// The widget with the keyboard, which a screen reader reads out.
    focus: Option<Widget>,
    /// What the last frame painted, in order.
    shapes: Vec<egui::epaint::ClippedShape>,
    copied: Vec<String>,
    closed: bool,
    /// Whether the window is asked to close on the next frame, as by its close button.
    close_asked: bool,
    /// Every title sent to the window, in order.
    titles: Vec<String>,
    /// Pixels per point of the display, as a scaled desktop sets it.
    scale: f32,
}

fn config() -> Config {
    Config {
        language: "en".into(),
        theme: ThemeMode::Light,
        restore_session: false,
        open_reports: false,
        // The Trash on macOS goes through Finder, which may wait for a permission prompt.
        use_recycle_bin: false,
        ..Default::default()
    }
}

impl Gui {
    fn start(name: &'static str, initial: Option<OpenRequest>) -> Gui {
        Gui::with_config(name, config(), initial)
    }

    fn with_config(name: &'static str, cfg: Config, initial: Option<OpenRequest>) -> Gui {
        i18n::set_language(&cfg.language);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let app = OxideMergeApp::new(&cc, cfg.clone(), cfg, initial);
        let mut gui = Gui {
            name,
            screen: SCREEN,
            ctx,
            app,
            frame: eframe::Frame::_new_kittest(),
            time: 0.0,
            events: Vec::new(),
            modifiers: Modifiers::NONE,
            dropped: Vec::new(),
            hovered: Vec::new(),
            focused: true,
            widgets: Vec::new(),
            controls: Vec::new(),
            focus: None,
            shapes: Vec::new(),
            copied: Vec::new(),
            closed: false,
            close_asked: false,
            titles: Vec::new(),
            scale: 1.0,
        };
        gui.settle();
        gui
    }

    fn frame(&mut self) {
        let mut events = vec![Event::ModifiersChanged(self.modifiers)];
        events.append(&mut self.events);
        let mut raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.screen)),
            time: Some(self.time),
            events,
            dropped_files: self
                .dropped
                .drain(..)
                .map(|p| std::sync::Arc::new(Dropped(p)) as egui::DroppedFileHandle)
                .collect(),
            hovered_files: self
                .hovered
                .iter()
                .map(|p| egui::HoveredFile {
                    path: Some(p.clone()),
                    ..Default::default()
                })
                .collect(),
            focused: self.focused,
            ..Default::default()
        };
        if self.scale != 1.0 {
            raw.viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(self.scale);
        }
        let close_asked = std::mem::take(&mut self.close_asked);
        if close_asked {
            let root = raw.viewports.entry(egui::ViewportId::ROOT).or_default();
            root.events.push(egui::ViewportEvent::Close);
        }
        self.time += 1.0 / 60.0;
        eframe::App::raw_input_hook(&mut self.app, &self.ctx, &mut raw);
        let (app, frame) = (&mut self.app, &mut self.frame);
        let mut out = self.ctx.run_ui(raw, |ui| eframe::App::ui(app, ui, frame));
        out.textures_delta.clear();
        self.shapes = std::mem::take(&mut out.shapes);
        for c in &out.platform_output.commands {
            if let egui::OutputCommand::CopyText(t) = c {
                self.copied.push(t.clone());
            }
        }
        if let Some(tree) = &out.platform_output.accesskit_update {
            self.widgets = widgets_of(tree);
            self.controls = controls_of(tree);
            self.focus = focused_of(tree);
            let unnamed = unnamed_fields(tree);
            assert!(
                unnamed.is_empty(),
                "{}: fields a screen reader has no name for (use `labelled_by` or \
                 `accessible_name`): {unnamed:#?}",
                self.name
            );
        }
        for v in out.viewport_output.values() {
            for c in &v.commands {
                if let egui::ViewportCommand::Title(t) = c {
                    self.titles.push(t.clone());
                }
            }
        }
        let commands = |c: &egui::ViewportCommand| {
            out.viewport_output.values().any(|v| v.commands.contains(c))
        };
        // A window asked to close closes unless the program cancels it.
        self.closed |= commands(&egui::ViewportCommand::Close)
            || close_asked && !commands(&egui::ViewportCommand::CancelClose);
    }

    /// The shapes the last frame painted inside `rect`, nested ones taken out of their groups.
    fn shapes_in(&self, rect: Rect) -> Vec<egui::Shape> {
        fn flat(s: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| flat(s, out)),
                s => out.push(s.clone()),
            }
        }
        let mut out = Vec::new();
        for c in &self.shapes {
            flat(&c.shape, &mut out);
        }
        out.retain(|s| rect.contains_rect(s.visual_bounding_rect()));
        out
    }

    fn frames(&mut self, n: usize) {
        for _ in 0..n {
            self.frame();
        }
    }

    /// Runs frames until background work (compares, merges, reports) is done.
    fn settle(&mut self) {
        let start = Instant::now();
        loop {
            self.frame();
            if !self.busy() {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "{}: still busy after a minute",
                self.name
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        self.frames(3);
    }

    /// Runs frames until `done`, such as a background report being shown. A window is not in its
    /// place yet in the first frame that shows it, so a click there would miss.
    fn wait_until(&mut self, what: &str, done: impl Fn(&Gui) -> bool) {
        let start = Instant::now();
        while !done(self) {
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "{}: {what} not shown after a minute",
                self.name
            );
            std::thread::sleep(Duration::from_millis(1));
            self.frame();
        }
        self.frames(3);
    }

    fn busy(&self) -> bool {
        // `app.busy` covers opens on other threads and tab outcomes (including formatted
        // analysis). Folder merge / review work is broader than `outcome()`, so keep that.
        self.app.busy()
            || self.app.report_job.is_some()
            || self.app.rev_load.is_some()
            || self.app.remote_load.is_some()
            || self.app.repack.is_some()
            || self
                .app
                .tabs
                .iter()
                .any(|t| matches!(t.content.view(), Content::Folder(v) if v.busy()))
    }

    /// The topmost widget named `label`, with or without the key that runs it ("Open  (⌘O)").
    fn widget(&self, label: &str) -> &Widget {
        self.widgets
            .iter()
            .rev()
            .find(|w| named(w, label))
            .unwrap_or_else(|| panic!("{}: no widget {label:?}", self.name))
    }

    fn shows(&self, label: &str) -> bool {
        self.widgets.iter().any(|w| named(w, label))
    }

    fn shows_text(&self, part: &str) -> bool {
        self.widgets.iter().any(|w| w.label.contains(part))
    }

    fn click(&mut self, label: &str) {
        let w = self.widget(label);
        assert!(w.enabled, "{}: {label:?} is disabled", self.name);
        self.click_at(w.rect.center());
    }

    /// Clicks the widget of kind `role` named `label`, not a caption next to it.
    fn click_a(&mut self, role: accesskit::Role, label: &str) {
        let w = self
            .widgets
            .iter()
            .rev()
            .find(|w| w.role == role && named(w, label))
            .unwrap_or_else(|| panic!("{}: no {role:?} {label:?}", self.name));
        self.click_at(w.rect.center());
    }

    /// Opens or closes the menu of the menu bar named `label`, not a button of that name below.
    fn click_menu(&mut self, label: &str) -> Rect {
        let rect = self
            .widgets
            .iter()
            .find(|w| named(w, label) && w.rect.top() < 40.0)
            .unwrap_or_else(|| panic!("{}: no menu {label:?}", self.name))
            .rect;
        self.click_at(rect.center());
        rect
    }

    /// Picks an item of the menu bar: `["File", "Export", "Generate patch..."]`. Items are told
    /// from buttons of the same name by where they are: under their menu, or beside it. A menu
    /// too tall for the window under its button opens beside it instead. A submenu opens on the
    /// right, or on the left where the window ends too soon, as it does with a wide font.
    fn menu(&mut self, path: &[&str]) {
        let mut anchor = self.click_menu(path[0]);
        for (depth, item) in path.iter().enumerate().skip(1) {
            let find = |fits: &dyn Fn(egui::Rect) -> bool| {
                self.widgets
                    .iter()
                    .rev()
                    .find(|w| named(w, item) && fits(w.rect))
            };
            let below = |r: egui::Rect| {
                (anchor.left() - 2.0..=anchor.left() + 12.0).contains(&r.left())
                    && r.top() >= anchor.bottom()
            };
            let beside = |r: egui::Rect| {
                r.left() >= anchor.right() - 4.0 && r.left() <= anchor.right() + 24.0
            };
            // A menu of the bar drops below its title, and is looked for there first: a
            // toolbar button of the same name can start just beside the title, as Auto merge
            // folders does beside Merge in the font of Windows.
            let found = if depth == 1 {
                find(&below).or_else(|| find(&|r| beside(r) && r.top() > anchor.top()))
            } else {
                let on_left = |r: egui::Rect| {
                    r.right() >= anchor.left() - 24.0 && r.right() <= anchor.left() + 4.0
                };
                find(&beside).or_else(|| find(&on_left))
            };
            let Some(w) = found else {
                panic!("{}: no item {item:?} in the menu", self.name);
            };
            assert!(w.enabled, "{}: {item:?} is disabled", self.name);
            anchor = w.rect;
            self.click_at(anchor.center());
        }
    }

    /// Clicks the widget named `label` twice, long enough after the last click for the two not
    /// to count as part of a triple-click.
    fn double_click(&mut self, label: &str) {
        self.time += 1.0;
        self.click(label);
        self.click(label);
    }

    fn click_at(&mut self, at: Pos2) {
        self.events.push(Event::PointerMoved(at));
        self.frame();
        for pressed in [true, false] {
            self.events.push(Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: self.modifiers,
            });
            self.frame();
        }
        self.settle();
    }

    /// Turns the mouse wheel by `dy` points with the pointer at `at`.
    fn wheel(&mut self, at: Pos2, dy: f32) {
        self.events.push(Event::PointerMoved(at));
        self.events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, dy),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        self.frames(3);
    }

    /// Scrolls the view under the middle of the window until the widget `label` is in it: above
    /// the bottom edge and below the toolbars and headers over the list, unless the list goes no
    /// further. A list only draws the rows in view, so one not drawn yet is further down.
    fn scroll_to(&mut self, label: &str) {
        let (top, bottom) = (SCREEN.y / 4.0, SCREEN.y - 40.0);
        for _ in 0..50 {
            let rect = self.resting_rect(label);
            // Over the widget, as near as the screen allows, so the scroll goes to the area it
            // is in, such as a side panel or a list inside it, and not to whatever is in the
            // middle of the window.
            let middle = rect.map_or(Pos2::new(SCREEN.x / 2.0, SCREEN.y / 2.0), |r| {
                Pos2::new(r.center().x, r.center().y.clamp(top, bottom - 60.0))
            });
            // A step of at most 120 points, and only as far as brings the widget just inside:
            // a list shorter than a step, squeezed in at the end of a panel, would otherwise be
            // scrolled past the widget, leaving it hidden under what is above the list.
            const STEP: f32 = 120.0;
            const MARGIN: f32 = 20.0;
            let dy = match rect {
                None => -STEP,
                Some(r) if r.bottom() > bottom => -(r.bottom() - bottom + MARGIN).min(STEP),
                Some(r) if r.top() < top => (top - r.top() + MARGIN).min(STEP),
                Some(_) => return,
            };
            self.wheel(middle, dy);
            if rect.is_some() && self.resting_rect(label) == rect {
                return;
            }
        }
        panic!("{}: could not scroll to {label:?}", self.name);
    }

    /// Where the widget `label` is once a scroll has ended, if it is drawn: egui spreads a wheel
    /// scroll over the next frames, and a click before it ends would miss the widget as it moves.
    fn resting_rect(&mut self, label: &str) -> Option<Rect> {
        let find = |gui: &Self| {
            gui.widgets
                .iter()
                .rev()
                .find(|w| named(w, label))
                .map(|w| w.rect)
        };
        let mut rect = find(self);
        for _ in 0..120 {
            self.frame();
            let now = find(self);
            if now == rect {
                break;
            }
            rect = now;
        }
        rect
    }

    fn key(&mut self, modifiers: Modifiers, key: Key) {
        self.modifiers = modifiers;
        for pressed in [true, false] {
            self.events.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            });
            self.frame();
        }
        self.modifiers = Modifiers::NONE;
        self.settle();
    }

    /// Moves the keyboard focus on, as Tab does, without waiting for background work. egui
    /// hands the focus over on the frame after the key, so one more frame is run.
    fn tab(&mut self, back: bool) {
        let modifiers = if back {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        self.modifiers = modifiers;
        for pressed in [true, false] {
            self.events.push(Event::Key {
                key: Key::Tab,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            });
            self.frame();
        }
        self.modifiers = Modifiers::NONE;
        self.frames(2);
    }

    /// Tabs until the keyboard reaches a widget `wanted` accepts, naming where it went if it
    /// never does.
    fn tab_to(&mut self, what: &str, wanted: impl Fn(&Widget) -> bool) -> Widget {
        let mut seen = Vec::new();
        for _ in 0..200 {
            self.tab(false);
            let Some(f) = &self.focus else { continue };
            if wanted(f) {
                return f.clone();
            }
            let step = format!("{:?} {:?}", f.role, f.label);
            if seen.last() != Some(&step) {
                seen.push(step);
            }
        }
        panic!("{}: Tab never reached {what}; it went {seen:#?}", self.name);
    }

    fn type_text(&mut self, text: &str) {
        self.events.push(Event::Text(text.into()));
        self.frames(2);
    }

    fn drop_files(&mut self, paths: &[PathBuf]) {
        self.dropped.extend(paths.iter().cloned());
        self.settle();
    }

    /// Leaves the window and comes back, as switching to another program does.
    fn refocus(&mut self) {
        self.focused = false;
        self.frame();
        self.focused = true;
        self.settle();
    }

    fn text_view(&self) -> &TextView {
        match self.app.tabs.get(self.app.active).map(|t| t.content.view()) {
            Some(Content::Text(v)) => v,
            _ => panic!("{}: the active tab is not a text compare", self.name),
        }
    }

    fn toasts(&self) -> Vec<(bool, String)> {
        self.app
            .toasts
            .iter()
            .map(|t| (t.error, t.text.clone()))
            .collect()
    }

    fn errors(&self) -> Vec<String> {
        self.toasts()
            .into_iter()
            .filter_map(|(error, t)| error.then_some(t))
            .collect()
    }

    fn describe(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::new();
        let _ = writeln!(out, "test: {}", self.name);
        let _ = writeln!(out, "language: {}", i18n::current_language());
        for (i, t) in self.app.tabs.iter().enumerate() {
            let mark = if i == self.app.active { '*' } else { ' ' };
            let _ = writeln!(out, "tab{mark} {} | {}", t.title(), t.status_line());
        }
        for (error, t) in self.toasts() {
            let _ = writeln!(out, "toast{} {t}", if error { " (error)" } else { "" });
        }
        for w in &self.widgets {
            let _ = writeln!(
                out,
                "{:?} {:?} {:?}{}",
                w.role,
                w.label,
                w.rect,
                if w.enabled { "" } else { " disabled" }
            );
        }
        out
    }
}

/// When a test fails, keeps what the window showed for the report.
impl Drop for Gui {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            return;
        }
        let dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("target"))
            .join("gui-tests");
        let file = dir.join(format!("{}.txt", self.name));
        if std::fs::create_dir_all(&dir).is_ok() && std::fs::write(&file, self.describe()).is_ok() {
            eprintln!("window state: {}", file.display());
        }
    }
}

/// What the keyboard is on and how a screen reader would announce it.
fn focused_of(tree: &accesskit::TreeUpdate) -> Option<Widget> {
    let nodes: std::collections::HashMap<accesskit::NodeId, &accesskit::Node> =
        tree.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let n = nodes.get(&tree.focus)?;
    let caption = n
        .labelled_by()
        .iter()
        .find_map(|id| nodes.get(id).and_then(|c| c.label().or(c.value())));
    let b = n.bounds()?;
    Some(Widget {
        role: n.role(),
        label: n
            .label()
            .or(caption)
            .or(n.value())
            .or(n.placeholder())
            .unwrap_or("")
            .to_string(),
        rect: Rect::from_min_max(
            Pos2::new(b.x0 as f32, b.y0 as f32),
            Pos2::new(b.x1 as f32, b.y1 as f32),
        ),
        enabled: !n.is_disabled(),
        live: n.live(),
        toggled: n.toggled(),
    })
}

fn named(w: &Widget, label: &str) -> bool {
    w.label
        .strip_prefix(label)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("  ("))
}

/// Saves a three-way result: *Finalize merge* or *Save draft*, then *Overwrite input* when the
/// result would replace the base.
fn save_merge_result(gui: &mut Gui) {
    let label = if gui.shows(tr("merge.finalize")) {
        tr("merge.finalize")
    } else {
        tr("merge.save_draft")
    };
    gui.click(label);
    if gui.shows(tr("merge.overwrite_input")) {
        gui.click(tr("merge.overwrite_input"));
    }
}

/// Where the popups shown are, menus and their submenus among them.
fn popups(gui: &Gui) -> Vec<Rect> {
    gui.ctx.memory(|m| {
        m.layer_ids()
            .filter(|l| l.order == egui::Order::Foreground && m.areas().visible_last_frame(l))
            .filter_map(|l| m.area_rect(l.id))
            .collect()
    })
}

/// The buttons of the File menu's submenus, in sight or not.
fn file_submenus(gui: &Gui) -> impl Iterator<Item = &Widget> {
    let submenus = [
        "menu.open_recent",
        "menu.more_compares",
        "menu.remote_files",
        "menu.projects_jobs",
        "menu.workspaces",
        "menu.save_as",
        "menu.export",
    ];
    gui.widgets
        .iter()
        .filter(move |w| submenus.iter().any(|k| named(w, tr(k))))
}

/// Whether one of the File menu's submenus is at `at`, in sight or not.
fn file_submenu_at(gui: &Gui, at: Pos2) -> bool {
    file_submenus(gui).any(|w| w.rect.contains(at))
}

/// A point of `area` over one of the File menu's submenus, in sight or not. Not simply the
/// middle of `area`: where the buttons fall depends on the system's fonts.
fn file_submenu_within(gui: &Gui, area: Rect) -> Option<Pos2> {
    file_submenus(gui)
        .map(|w| w.rect.intersect(area))
        .find(|r| r.is_positive())
        .map(|r| r.center())
}

/// The named widgets of an accessibility tree, in drawing order.
fn widgets_of(tree: &accesskit::TreeUpdate) -> Vec<Widget> {
    let nodes: std::collections::HashMap<accesskit::NodeId, &accesskit::Node> =
        tree.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let mut out = Vec::new();
    let mut stack = vec![tree.focus];
    if let Some(t) = &tree.tree {
        stack = vec![t.root];
    }
    let mut order = Vec::new();
    while let Some(id) = stack.pop() {
        let Some(n) = nodes.get(&id) else { continue };
        order.push(*n);
        stack.extend(n.children().iter().rev());
    }
    for n in order {
        // A combo box is named by the caption it is labelled by; plain text has its words as
        // the value.
        let caption = n
            .labelled_by()
            .iter()
            .find_map(|id| nodes.get(id).and_then(|c| c.label().or(c.value())));
        let (Some(label), Some(b)) = (n.label().or(caption).or(n.value()), n.bounds()) else {
            continue;
        };
        out.push(Widget {
            role: n.role(),
            label: label.to_string(),
            rect: Rect::from_min_max(
                Pos2::new(b.x0 as f32, b.y0 as f32),
                Pos2::new(b.x1 as f32, b.y1 as f32),
            ),
            enabled: !n.is_disabled(),
            live: n.live(),
            toggled: n.toggled(),
        });
    }
    out
}

/// The fields to type or choose in of an accessibility tree, check boxes and radio buttons
/// included, that have no name of their own. What a field holds and its hint are not names, nor
/// is its tooltip, which egui names a field by when nothing else does. A check box may go by its
/// tooltip, though: a toolbar's toggles are check boxes to a screen reader, and their tooltips
/// are their names. (One without a caption is a [`widgets::bare_checkbox`], which takes a name.)
fn unnamed_fields(tree: &accesskit::TreeUpdate) -> Vec<String> {
    use accesskit::Role;
    let text = |id: &accesskit::NodeId| {
        let (_, n) = tree.nodes.iter().find(|(i, _)| i == id)?;
        n.label().or(n.value())
    };
    let says = |name: &str| name.chars().any(char::is_alphanumeric);
    // A row to pick is a check box too, and may be all signs: the filter `*.*`.
    let shows = |name: &str| !name.trim().is_empty();
    tree.nodes
        .iter()
        .map(|(_, n)| n)
        .filter(|n| {
            matches!(
                n.role(),
                Role::TextInput
                    | Role::MultilineTextInput
                    | Role::PasswordInput
                    | Role::ComboBox
                    | Role::SpinButton
                    | Role::Slider
                    | Role::CheckBox
                    | Role::RadioButton
            )
        })
        .filter(|n| {
            let toggle = matches!(n.role(), Role::CheckBox | Role::RadioButton);
            let tooltip = !toggle && n.label().is_some() && n.label() == n.description();
            let own = n.label().filter(|_| !tooltip);
            !own.or_else(|| n.labelled_by().iter().find_map(text))
                .is_some_and(|name| if toggle { shows(name) } else { says(name) })
        })
        .map(|n| {
            format!(
                "{:?} holding {:?}, hint {:?}, tooltip {:?}, at {:?}",
                n.role(),
                n.value(),
                n.placeholder(),
                n.description(),
                n.bounds()
            )
        })
        .collect()
}

/// The controls of an accessibility tree, with the name a screen reader gives each ("" for none).
fn controls_of(tree: &accesskit::TreeUpdate) -> Vec<Widget> {
    use accesskit::Role;
    let nodes: std::collections::HashMap<accesskit::NodeId, &accesskit::Node> =
        tree.nodes.iter().map(|(id, n)| (*id, n)).collect();
    tree.nodes
        .iter()
        .map(|(_, n)| n)
        .filter(|n| {
            n.supports_action(accesskit::Action::Click)
                || matches!(
                    n.role(),
                    Role::CheckBox | Role::RadioButton | Role::ComboBox | Role::Slider
                )
        })
        .filter_map(|n| {
            let caption = n
                .labelled_by()
                .iter()
                .find_map(|id| nodes.get(id).and_then(|c| c.label().or(c.value())));
            let b = n.bounds()?;
            Some(Widget {
                role: n.role(),
                label: n
                    .label()
                    .or(caption)
                    .or(n.value().filter(|v| !v.is_empty()))
                    .or(n.placeholder())
                    .unwrap_or("")
                    .to_string(),
                rect: Rect::from_min_max(
                    Pos2::new(b.x0 as f32, b.y0 as f32),
                    Pos2::new(b.x1 as f32, b.y1 as f32),
                ),
                enabled: !n.is_disabled(),
                live: n.live(),
                toggled: n.toggled(),
            })
        })
        .collect()
}

fn write(dir: &Path, files: &[(&str, &str)]) {
    for (name, text) in files {
        let p = dir.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Gives `p` a modification time of its own, as file systems may round close ones together.
fn touch_later(p: &Path, secs: u64) {
    let f = std::fs::File::options().write(true).open(p).unwrap();
    f.set_modified(std::time::SystemTime::now() + Duration::from_secs(secs))
        .unwrap();
}

/// `paths` as the command line opens them.
fn compare(paths: &[PathBuf]) -> Option<OpenRequest> {
    Some(OpenRequest {
        paths: paths.to_vec(),
        over_base: true,
        ..Default::default()
    })
}

const ALT: Modifiers = Modifiers::ALT;
const CMD: Modifiers = Modifiers::COMMAND;

#[test]
fn a_recent_path_picked_in_the_open_dialog_fills_its_field_and_closes_the_list() {
    let mut gui = Gui::start("open_dialog_recent", None);
    gui.app.cfg.recent_paths = vec!["/tmp/one.txt".into(), "/tmp/two.txt".into()];
    gui.key(CMD, Key::O);
    let open = |gui: &Gui| {
        [0, 2]
            .into_iter()
            .any(|s| egui::Popup::is_id_open(&gui.ctx, egui::Id::unique(("open_recent", s))))
    };
    gui.click(tr("label.recent"));
    gui.frames(2);
    assert!(open(&gui));
    gui.click("/tmp/two.txt");
    gui.frames(2);
    assert!(!open(&gui));
    let d = gui.app.open_dlg.as_ref().unwrap();
    assert!(d.paths.iter().any(|p| p == "/tmp/two.txt"), "{:?}", d.paths);
}

#[test]
fn files_dropped_on_the_open_dialog_are_compared_and_merged() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[("a.txt", "one\ntwo\nthree\n"), ("b.txt", "one\n2\nthree\n")],
    );
    let mut gui = Gui::start("open_dialog", None);
    assert!(gui.app.tabs.is_empty());

    gui.key(CMD, Key::O);
    assert!(gui.app.open_dlg.is_some());
    gui.drop_files(&[d.join("a.txt"), d.join("b.txt")]);
    let paths = gui.app.open_dlg.as_ref().unwrap().paths.clone();
    assert_eq!(paths[0], d.join("a.txt").display().to_string());
    assert_eq!(paths[2], d.join("b.txt").display().to_string());
    gui.click(tr("btn.compare"));
    assert!(gui.app.open_dlg.is_none());
    assert_eq!(gui.app.tabs.len(), 1);
    assert_eq!(gui.text_view().diff.blocks.len(), 1);
    assert!(gui.shows(&gui.app.tabs[0].title()));

    // Keys move to the difference and copy it; the toolbar undoes and redoes.
    gui.key(ALT, Key::ArrowDown);
    assert_eq!(gui.text_view().cur_block, Some(0));
    gui.key(ALT, Key::ArrowRight);
    assert_eq!(gui.text_view().panes[1].doc.lines[1], "two");
    assert!(gui.text_view().diff.blocks.is_empty());
    gui.click(tr("cmd.undo"));
    assert_eq!(gui.text_view().panes[1].doc.lines[1], "2");
    gui.click(tr("cmd.redo"));
    assert!(gui.app.tabs[0].is_modified());
    gui.key(CMD, Key::S);
    assert!(!gui.app.tabs[0].is_modified());
    assert_eq!(read(&d.join("b.txt")), "one\ntwo\nthree\n");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn three_way_conflicts_are_resolved_and_the_middle_saved() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left.txt", "a\nleft\nc\nd\ne\n"),
            ("base.txt", "a\nb\nc\nd\ne\n"),
            ("right.txt", "a\nright\nc\nd\nE\n"),
        ],
    );
    let paths = ["left.txt", "base.txt", "right.txt"].map(|f| d.join(f));
    let mut gui = Gui::start("three_way", compare(&paths));
    assert_eq!(gui.text_view().n(), 3);
    assert_eq!(gui.text_view().diff.blocks.len(), 2);

    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    assert_eq!(gui.text_view().panes[1].doc.lines[4], "E");
    assert_eq!(gui.text_view().panes[1].doc.lines[1], "b");

    gui.key(ALT, Key::PageDown);
    let b = gui.text_view().cur_block.expect("a conflict is selected");
    assert_eq!(gui.text_view().diff.blocks[b].kind, BlockKind::Conflict);
    gui.key(ALT, Key::ArrowRight);
    gui.key(CMD, Key::S);
    if gui.shows(tr("merge.overwrite_input")) {
        gui.click(tr("merge.overwrite_input"));
    }
    assert_eq!(read(&paths[1]), "a\nleft\nc\nd\nE\n");
    assert_eq!(read(&paths[0]), "a\nleft\nc\nd\ne\n");
    assert_eq!(read(&paths[2]), "a\nright\nc\nd\nE\n");
}

#[test]
fn the_first_start_offers_a_sample_that_leaves_no_trace() {
    let mut gui = Gui::start("start_sample", None);
    assert!(gui.app.cfg.recent_compares.is_empty());
    gui.click(tr("start.task_sample"));
    assert_eq!(gui.app.tabs.len(), 1);
    assert!(gui.shows("README.md") && gui.shows("src"));
    assert!(gui.app.cfg.recent_compares.is_empty());
    let root = gui.app.tabs[0].source[0].parent().unwrap().to_path_buf();
    assert!(root.exists());
    gui.key(CMD, Key::W);
    assert!(gui.app.tabs.is_empty());
    assert!(!root.exists(), "the sample is removed with its tab");
}

#[test]
fn the_recent_comparisons_are_cleared_from_the_start_page_and_the_file_menu() {
    let recent = vec![
        vec!["/tmp/a/old.txt".to_owned(), "/tmp/b/old.txt".to_owned()],
        vec!["/tmp/a/new.txt".to_owned(), "/tmp/b/new.txt".to_owned()],
    ];
    let cfg = Config {
        recent_compares: recent.clone(),
        ..config()
    };
    let mut gui = Gui::with_config("clear_recent", cfg, None);
    assert!(gui.shows_text("old.txt"));

    // the start page's short "Clear" is named in full for screen readers
    gui.click(tr("menu.clear_recent"));
    assert!(gui.app.cfg.recent_compares.is_empty());
    assert!(!gui.shows_text("old.txt"));
    assert!(gui.shows(tr("start.task_clipboard")));
    assert_eq!(gui.toasts(), [(false, tr("msg.recent_cleared").to_owned())]);

    gui.click(tr("cmd.undo"));
    assert_eq!(gui.app.cfg.recent_compares, recent);
    assert!(gui.toasts().is_empty());
    assert!(gui.shows_text("old.txt"));

    // clearing again before the first toast is gone keeps both for one undo
    gui.click(tr("menu.clear_recent"));
    let newer = vec!["/tmp/a/newer.txt".to_owned(), "/tmp/b/newer.txt".to_owned()];
    gui.app.cfg.add_recent_compare(&newer);
    gui.settle();
    gui.click(tr("menu.clear_recent"));
    assert_eq!(gui.toasts().len(), 1);
    gui.click(tr("cmd.undo"));
    let mut all = vec![newer];
    all.extend(recent);
    assert_eq!(gui.app.cfg.recent_compares, all);

    gui.menu(&[
        tr("menu.file"),
        tr("menu.open_recent"),
        tr("menu.clear_recent"),
    ]);
    assert!(gui.app.cfg.recent_compares.is_empty());
    gui.click_menu(tr("menu.file"));
    assert!(!gui.widget(tr("menu.open_recent")).enabled);
}

#[test]
fn the_start_page_takes_a_file_dropped_on_each_side_and_says_what_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let mut gui = Gui::start("start_drop", None);
    let side = |k: usize| crate::core::report::side_name(k, 2).to_owned();
    let need = |k: usize| trf("start.need_path", &[("side", side(k))]);
    assert!(gui.shows(&need(0)));
    // Compare stays plain until every side names something there.
    assert!(!gui.widget(tr("btn.compare")).enabled);

    // While one file is dragged over the page, it is drawn again and again: the window hears
    // nothing of a drag from another program, and the outline follows the pointer.
    let app_repaints = |g: &Gui| {
        g.ctx
            .repaint_causes()
            .iter()
            .any(|c| c.file.ends_with("app.rs"))
    };
    gui.frames(2);
    assert!(!app_repaints(&gui));
    gui.hovered = vec![d.join("b.txt")];
    gui.frames(2);
    assert!(app_repaints(&gui));
    gui.hovered.clear();
    gui.frames(2);
    assert!(!app_repaints(&gui));

    // A file dropped on the Right field goes in it, though Left is empty.
    let row = |g: &Gui, s: usize| g.app.start_drop_rows.iter().find(|r| r.0 == s).unwrap().1;
    let right = row(&gui, 2).center();
    gui.events.push(Event::PointerMoved(right));
    gui.drop_files(&[d.join("b.txt")]);
    assert_eq!(
        gui.app.start_paths[2],
        d.join("b.txt").display().to_string()
    );
    assert!(gui.app.start_paths[0].is_empty());
    assert!(gui.app.tabs.is_empty());
    assert!(gui.shows(&need(0)));

    // Left, a path that leads nowhere, is pointed out by its side's name.
    gui.app.start_paths[0] = d.join("gone.txt").display().to_string();
    gui.settle();
    assert!(gui.shows(&trf("start.not_found", &[("side", side(0))])));
    assert!(gui.widget(tr("btn.compare")).enabled);

    // Swapping puts it on the right.
    gui.click(tr("btn.swap"));
    assert_eq!(
        gui.app.start_paths[0],
        d.join("b.txt").display().to_string()
    );
    assert!(gui.app.start_paths[2].ends_with("gone.txt"));
    assert!(gui.shows(&trf("start.not_found", &[("side", side(1))])));
    gui.app.start_paths[2].clear();
    gui.settle();
    assert!(gui.shows(&need(1)));

    // A drag with no position leaves only a stale position over the already-filled Left.
    // It fills the empty Right instead, then compares.
    gui.events.push(Event::PointerMoved(row(&gui, 0).center()));
    gui.frame();
    gui.drop_files(&[d.join("a.txt")]);
    assert_eq!(gui.app.tabs.len(), 1);
    assert_eq!(gui.app.tabs[0].source[1], d.join("a.txt"));
}

#[test]
fn the_start_page_says_when_its_paths_are_ready_and_which_3_way_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a/x.txt", "one\n"), ("b/x.txt", "two\n")]);
    let mut gui = Gui::start("start_ready", None);
    assert!(gui.shows(tr("start.two_way_desc")));
    gui.app.start_paths[0] = d.join("a").display().to_string();
    gui.app.start_paths[2] = d.join("b").display().to_string();
    gui.settle();
    let ready = |kind: &str| trf("start.ready", &[("kind", kind.to_owned())]);
    assert!(gui.shows(&ready(tr("start.kind_folders"))));

    // The form's three-way mode asks for the base too, and says how it differs from Conflict.
    gui.click(tr("start.task_three_way"));
    assert!(gui.shows(tr("start.task_three_way")));
    assert!(gui.shows(tr("start.three_way_desc")));
    let middle = crate::core::report::side_name(1, 3).to_owned();
    assert!(gui.shows(&trf("start.need_path", &[("side", middle)])));
    gui.app.start_paths[1] = d.join("a").display().to_string();
    gui.settle();
    assert!(gui.shows(&ready(tr("start.kind_three_way"))));
}

#[test]
fn recent_comparisons_are_pinned_named_and_kept_when_the_rest_are_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a/old.txt", "1\n"), ("b/old.txt", "2\n")]);
    let old = vec![
        d.join("a/old.txt").display().to_string(),
        d.join("b/old.txt").display().to_string(),
    ];
    let new = vec![
        d.join("a").display().to_string(),
        d.join("b").display().to_string(),
    ];
    let cfg = Config {
        recent_compares: vec![new.clone(), old.clone()],
        ..config()
    };
    let mut gui = Gui::with_config("recent_pins", cfg, None);
    let right_click = |gui: &mut Gui, label: &str| {
        let pos = gui.widget(label).rect.center();
        gui.events.push(Event::PointerMoved(pos));
        gui.frame();
        for pressed in [true, false] {
            gui.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            gui.frame();
        }
        gui.settle();
    };
    // Each card says what kind of comparison it is.
    let card = |name: &str, kind: &'static str| format!("{name}, {}", tr(kind));
    let old_card = card("old.txt ↔ old.txt", "start.kind_files");
    assert!(gui.shows(&card("a ↔ b", "start.kind_folders")));

    // Pinning the older one lists it first, with its pin showing.
    right_click(&mut gui, &old_card);
    gui.click(tr("start.recent_pin"));
    assert!(gui.app.cfg.is_pinned(&old));
    assert_eq!(gui.app.cfg.recent_compares_listed()[0], &old);
    gui.events.push(Event::PointerMoved(Pos2::new(5.0, 5.0)));
    gui.settle();
    assert!(gui.shows(tr("start.recent_unpin")));

    // Naming it shows the name in place of its files'; Escape leaves it as it was.
    right_click(&mut gui, &old_card);
    gui.click(tr("start.recent_rename"));
    gui.type_text("Release notes");
    gui.key(Modifiers::NONE, Key::Escape);
    assert_eq!(gui.app.cfg.recent_name(&old), None);
    right_click(&mut gui, &old_card);
    gui.click(tr("start.recent_rename"));
    gui.type_text("Release notes");
    gui.key(Modifiers::NONE, Key::Enter);
    assert_eq!(gui.app.cfg.recent_name(&old), Some("Release notes"));
    assert!(gui.shows(&card("Release notes", "start.kind_files")));
    // A name left half typed when a comparison opens keeps Escape for closing the tab.
    right_click(&mut gui, &card("Release notes", "start.kind_files"));
    gui.click(tr("start.recent_rename"));
    assert!(gui.app.recent_rename.is_some());
    gui.drop_files(&[d.join("a/old.txt"), d.join("b/old.txt")]);
    assert_eq!(gui.app.tabs.len(), 1);
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.app.tabs.is_empty());
    assert_eq!(gui.app.cfg.recent_name(&old), Some("Release notes"));

    // The File menu lists it by its name too.
    gui.menu(&[tr("menu.file"), tr("menu.open_recent"), "Release notes"]);
    assert_eq!(gui.app.tabs.len(), 1);
    gui.key(CMD, Key::W);
    assert!(gui.app.tabs.is_empty());

    // Clearing keeps the pinned one, named; with only that left there is nothing to clear.
    gui.click(tr("menu.clear_recent"));
    assert_eq!(gui.app.cfg.recent_compares, std::slice::from_ref(&old));
    assert!(gui.shows(&card("Release notes", "start.kind_files")));
    assert!(!gui.shows(tr("menu.clear_recent")));
    gui.click_menu(tr("menu.file"));
    gui.click(tr("menu.open_recent"));
    assert!(!gui.widget(tr("menu.clear_recent")).enabled);
    gui.key(Modifiers::NONE, Key::Escape);
    gui.settle();

    // Unpinning with its pin, and removing it, forgets its name too.
    gui.click(tr("start.recent_unpin"));
    assert!(!gui.app.cfg.is_pinned(&old));
    right_click(&mut gui, &card("Release notes", "start.kind_files"));
    gui.click(tr("start.recent_remove"));
    assert!(gui.app.cfg.recent_compares.is_empty());
    assert!(gui.app.cfg.recent_names.is_empty());
}

/// Presses the key of command `cmd`, as the keyboard shortcuts list it.
fn press(gui: &mut Gui, cmd: crate::ui::commands::Cmd) {
    let b = crate::ui::commands::BINDINGS
        .iter()
        .find(|b| b.cmd == cmd)
        .unwrap_or_else(|| panic!("no key for {cmd:?}"));
    // A system key egui does not take itself (Alt+F4) reaches the program from the window
    // manager as a request to close the window.
    let egui_takes = gui.ctx.options(|o| o.quit_shortcuts.contains(&b.key));
    if matches!(b.scope, crate::ui::commands::Scope::System) && !egui_takes {
        gui.close_asked = true;
        gui.settle();
    } else {
        gui.key(b.key.modifiers, b.key.logical_key);
    }
}

/// The whole round of a comparison with no pointer at all: the paths typed on the start page,
/// the comparison started, a difference found, copied and saved, the tab closed and the
/// program left.
#[test]
fn a_comparison_runs_from_start_to_exit_with_the_keyboard_alone() {
    use crate::ui::commands::Cmd;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "same\nold\nsame\n"),
            ("b.txt", "same\nnew\nsame\n"),
        ],
    );
    let mut gui = Gui::start("keyboard_start_to_exit", None);
    let mut fields = Vec::new();
    for file in ["a.txt", "b.txt"] {
        let field = gui.tab_to("a path field not yet filled", |w| {
            w.role == accesskit::Role::TextInput && !fields.contains(&w.rect)
        });
        fields.push(field.rect);
        gui.type_text(&d.join(file).display().to_string());
        // A list of matching paths may open under the field; Escape closes only that.
        gui.key(Modifiers::NONE, Key::Escape);
    }
    assert_eq!(gui.app.tabs.len(), 0, "Escape in a field closes no compare");
    // The start page's button, below the fields, not the Compare menu of the menu bar.
    let below = fields[1].max.y;
    gui.tab_to("the Compare button", |w| {
        named(w, tr("btn.compare")) && w.rect.min.y > below
    });
    gui.key(Modifiers::NONE, Key::Enter);
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 1, "{}", gui.describe());
    assert_eq!(gui.text_view().panes[1].doc.lines, ["same", "new", "same"]);

    press(&mut gui, Cmd::NextDiff);
    assert!(gui.text_view().cur_block.is_some());
    press(&mut gui, Cmd::CopyRight);
    assert_eq!(gui.text_view().panes[1].doc.lines, ["same", "old", "same"]);
    press(&mut gui, Cmd::Save);
    assert_eq!(read(&d.join("b.txt")), "same\nold\nsame\n");
    assert_eq!(read(&d.join("a.txt")), "same\nold\nsame\n");

    gui.key(CMD, Key::W);
    assert_eq!(gui.app.tabs.len(), 0, "a saved tab closes without asking");
    assert!(!gui.closed);
    press(&mut gui, Cmd::Exit);
    gui.frames(3);
    assert!(gui.closed, "the exit key closes the window");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// A dialog opened from the keyboard gives the focus back to the control that opened it when
/// it closes, whether with Escape or its own button, so the keyboard carries on from there.
#[test]
fn closing_a_dialog_gives_the_focus_back_to_what_opened_it() {
    let mut gui = Gui::start("dialog_focus_back", None);
    let options = tr("menu.options").trim_end_matches(['.', '…']);
    let opener = gui.tab_to("the Options button", |w| named(w, options));
    for close in ["escape", "button"] {
        gui.key(Modifiers::NONE, Key::Enter);
        gui.frames(3);
        assert!(
            gui.app.options_dlg.is_some(),
            "{close}: Enter opens the dialog"
        );
        assert_ne!(
            gui.focus.as_ref().map(|f| f.rect),
            Some(opener.rect),
            "{close}: the focus moved into the dialog"
        );
        match close {
            "escape" => gui.key(Modifiers::NONE, Key::Escape),
            _ => {
                gui.tab_to("the dialog's Cancel button", |w| named(w, tr("btn.cancel")));
                gui.key(Modifiers::NONE, Key::Enter);
            }
        }
        gui.frames(3);
        assert!(gui.app.options_dlg.is_none(), "{close}: the dialog closed");
        let focus = gui.focus.clone();
        assert!(
            focus.as_ref().is_some_and(|f| f.rect == opener.rect),
            "{close}: the focus is on {:?}, not the Options button",
            focus.as_ref().map(|f| (f.role, f.label.clone()))
        );
    }
}

/// Escape in the Filters dialog closes the dialog, and leaves the compare behind it open; it
/// is for a menu opened meanwhile first, and for the view behind once that is clicked in,
/// until the dialog is clicked in again.
#[test]
fn escape_closes_the_filters_dialog_and_not_the_tab_behind_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("left/a.txt", "one\n"), ("right/a.txt", "two\n")]);
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("filters_escape", compare_folders(&roots));
    gui.wait_until("the compare", |g| !g.busy());
    let open_filters = |gui: &mut Gui| {
        gui.menu(&[tr("menu.tools"), tr("menu.filters")]);
        gui.frames(2);
        assert!(gui.app.filters_dlg, "the dialog opened");
    };

    open_filters(&mut gui);
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert!(!gui.app.filters_dlg, "Escape closes the dialog");
    assert_eq!(gui.app.tabs.len(), 1, "the compare stays open");

    // A menu opened over the dialog takes Escape first.
    open_filters(&mut gui);
    gui.click_menu(tr("menu.tools"));
    gui.frames(2);
    assert!(!popups(&gui).is_empty(), "the menu opened");
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert!(popups(&gui).is_empty(), "Escape closes the menu");
    assert!(gui.app.filters_dlg, "and leaves the dialog open");

    // Clicked in the view behind, Escape is the view's; clicked in the dialog, its own again.
    let row = gui.widget("a.txt").rect.center();
    gui.click_at(row);
    gui.frames(2);
    assert!(!gui.app.filters_active, "the view was clicked in last");
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert!(
        gui.app.filters_dlg,
        "Escape is for the view, not the dialog"
    );
    let title = tr("menu.filters").trim_end_matches(['.', '…']).to_string();
    let inside = gui.widget(&title).rect.center();
    gui.click_at(inside);
    gui.frames(2);
    assert!(gui.app.filters_active, "the dialog was clicked in last");
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert!(!gui.app.filters_dlg, "Escape closes the dialog again");
}

/// A snapshot left behind by a program that did not close normally comes back on *Restore*:
/// the comparison opens with its unsaved edit in its side, still unsaved, the files untouched,
/// and a file changed since is named.
#[test]
fn a_recovered_comparison_comes_back_unsaved_and_never_written() {
    use crate::core::recovery;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "same\nold\nsame\n"),
            ("b.txt", "same\nnew\nsame\n"),
        ],
    );
    let (a, b) = (d.join("a.txt"), d.join("b.txt"));
    let snaps = d.join("recovery");
    {
        let mut gui = Gui::start("recovery_before", compare(&[a.clone(), b.clone()]));
        gui.settle();
        press(&mut gui, crate::ui::commands::Cmd::NextDiff);
        press(&mut gui, crate::ui::commands::Cmd::CopyRight);
        assert!(gui.text_view().panes[1].doc.modified);
        if let Content::Text(v) = &mut gui.app.tabs[0].content {
            v.bookmarks[0].insert(2, "last".into());
            v.set_caret_line(1, 2);
        }
        let snapshot = gui.app.recovery_snapshot();
        assert_eq!(snapshot.tabs[0].caret, Some((1, 2)));
        // A tab left out of recovery is not in the snapshot.
        gui.app.tabs[0].no_recovery = true;
        assert!(gui.app.recovery_snapshot().tabs.is_empty());
        gui.app.tabs[0].no_recovery = false;
        assert_eq!(snapshot.unsaved_sides(), 1);
        assert_eq!(
            snapshot.tabs[0].unsaved[0], None,
            "the left side was not edited"
        );
        recovery::write(&snaps, "session-1-1.json", snapshot).unwrap();
    }
    assert_eq!(
        read(&b),
        "same\nnew\nsame\n",
        "nothing saved before the crash"
    );
    write(d, &[("a.txt", "same\nold\nsame\nmore\n")]);

    let later = std::time::SystemTime::now() + recovery::ABANDONED_AFTER;
    let found = recovery::abandoned(&snaps, "session-2-2.json", later);
    assert_eq!(found.len(), 1);
    let mut gui = Gui::start("recovery_restore", None);
    // Every file counts as large, so an ordinary open would go to another thread: a restore
    // must still put the unsaved text back into the tab it opens.
    gui.app.background_open_bytes = 1;
    gui.app.recovery_offer = Some(RecoveryOffer::new(found));
    gui.frames(2);
    assert!(gui.shows(tr("recovery.title")), "{}", gui.describe());
    gui.click(tr("recovery.inspect"));
    gui.frames(2);
    assert!(gui.shows_text(tr("recovery.changed")), "{}", gui.describe());
    gui.click(tr("recovery.restore_selected"));
    gui.settle();

    assert!(gui.app.recovery_offer.is_none());
    assert_eq!(gui.app.tabs.len(), 1, "{}", gui.describe());
    let v = gui.text_view();
    assert_eq!(v.panes[1].doc.lines, ["same", "old", "same"]);
    assert!(v.panes[1].doc.modified, "the recovered edit is not saved");
    assert!(!v.panes[0].doc.modified);
    assert_eq!(v.panes[0].doc.lines, ["same", "old", "same", "more"]);
    assert_eq!(v.bookmarks[0].get(&2).map(String::as_str), Some("last"));
    assert_eq!(v.caret_line(), Some((1, 2)), "the caret where it was");
    assert_eq!(read(&b), "same\nnew\nsame\n", "restoring writes no file");
    assert!(
        gui.toasts()
            .iter()
            .any(|(warn, t)| *warn && t.contains(&a.display().to_string())),
        "the changed file is named: {:?}",
        gui.toasts()
    );
    assert!(
        !snaps.join("session-1-1.json").exists(),
        "a restored snapshot is gone"
    );
}

/// Scroll beyond the caret, expanded folds, and related view state round-trip through recovery.
#[test]
fn recovery_restores_scroll_and_expanded_folds() {
    use crate::core::recovery;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let lines: String = (0..80).map(|i| format!("line {i}\n")).collect();
    write(
        d,
        &[
            ("a.txt", &lines),
            ("b.txt", &lines.replace("line 40", "LINE 40")),
        ],
    );
    let (a, b) = (d.join("a.txt"), d.join("b.txt"));
    let snaps = d.join("recovery");
    {
        let mut gui = Gui::start("recovery_scroll_before", compare(&[a.clone(), b.clone()]));
        gui.settle();
        if let Content::Text(v) = &mut gui.app.tabs[0].content {
            v.wrap = false;
            v.set_caret_line(0, 5);
            v.set_scroll_offset(40.0, 12.0);
            v.restore_expanded_folds(&[10, 20]);
        }
        let snapshot = gui.app.recovery_snapshot();
        assert_eq!(snapshot.tabs[0].scroll, Some(40.0));
        assert_eq!(snapshot.tabs[0].hscroll, Some(12.0));
        assert_eq!(snapshot.tabs[0].expanded_folds, vec![10, 20]);
        assert_eq!(snapshot.tabs[0].caret, Some((0, 5)));
        recovery::write(&snaps, "session-1-1.json", snapshot).unwrap();
    }
    let later = std::time::SystemTime::now() + recovery::ABANDONED_AFTER;
    let found = recovery::abandoned(&snaps, "session-2-2.json", later);
    let mut gui = Gui::start("recovery_scroll_restore", None);
    gui.app.background_open_bytes = 1;
    gui.app.recovery_offer = Some(RecoveryOffer::new(found));
    gui.frames(2);
    gui.click(tr("recovery.restore_selected"));
    gui.settle();
    let v = gui.text_view();
    assert_eq!(v.caret_line(), Some((0, 5)));
    // Wrap forces hscroll to 0 while drawing; vertical scroll and folds are what recovery keeps.
    assert_eq!(v.scroll_offset().0, 40.0);
    assert_eq!(v.expanded_folds(), vec![10, 20]);
}

/// When the edited file also changed on disk, restore keeps the disk pane and opens a
/// Recovered|On disk inspect tab instead of overwriting with the recovered buffer.
#[test]
fn recovery_opens_recovered_vs_disk_when_the_edited_source_changed() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "same\nold\nsame\n"),
            ("b.txt", "same\nnew\nsame\n"),
        ],
    );
    let (a, b) = (d.join("a.txt"), d.join("b.txt"));
    let snaps = d.join("recovery");
    let found = leave_edited_snapshot(&snaps, &a, &b);
    // Disk changed under the side that had unsaved edits.
    write(d, &[("b.txt", "same\ndisk\nsame\nextra\n")]);

    let mut gui = Gui::start("recovery_vs_disk", None);
    gui.app.background_open_bytes = 1;
    gui.app.recovery_offer = Some(RecoveryOffer::new(found));
    gui.frames(2);
    gui.click(tr("recovery.restore_selected"));
    gui.settle();

    assert_eq!(gui.app.tabs.len(), 2, "{}", gui.describe());
    // Original compare: disk content for b, not the recovered buffer.
    let restored = match &gui.app.tabs[0].content {
        Content::Text(v) => v,
        _ => panic!("expected text tab"),
    };
    assert_eq!(
        restored.panes[1].doc.lines,
        ["same", "disk", "same", "extra"]
    );
    assert!(!restored.panes[1].doc.modified);

    // Inspect tab: recovered edit vs what is on disk now.
    let inspect = match &gui.app.tabs[1].content {
        Content::Text(v) => v,
        _ => panic!("expected inspect text tab"),
    };
    assert!(gui.app.tabs[1].no_recovery);
    assert_eq!(inspect.panes[0].doc.lines, ["same", "old", "same"]);
    assert!(inspect.panes[0].doc.modified);
    assert!(
        inspect.panes[0]
            .doc
            .description
            .as_deref()
            .is_some_and(|s| s.contains(tr("recovery.recovered_side"))),
        "{:?}",
        inspect.panes[0].doc.description
    );
    assert_eq!(
        inspect.panes[1].doc.lines,
        ["same", "disk", "same", "extra"]
    );
    assert!(inspect.panes[1].doc.read_only);
    assert!(
        gui.toasts()
            .iter()
            .any(|(_, t)| { t.contains(&trf("recovery.inspect_opened", &[("n", "1".into())])) }),
        "{:?}",
        gui.toasts()
    );
    assert_eq!(
        read(&b),
        "same\ndisk\nsame\nextra\n",
        "restoring writes no file"
    );
}

/// A snapshot of `a` and `b` with `b` edited by copying the first difference over, written
/// as `session-1-1.json` in `snaps` as a crashed program leaves it.
fn leave_edited_snapshot(snaps: &Path, a: &Path, b: &Path) -> Vec<recovery::Found> {
    let mut gui = Gui::start(
        "recovery_left",
        compare(&[a.to_path_buf(), b.to_path_buf()]),
    );
    gui.settle();
    press(&mut gui, crate::ui::commands::Cmd::NextDiff);
    press(&mut gui, crate::ui::commands::Cmd::CopyRight);
    recovery::write(snaps, "session-1-1.json", gui.app.recovery_snapshot()).unwrap();
    let later = std::time::SystemTime::now() + recovery::ABANDONED_AFTER;
    recovery::abandoned(snaps, "session-2-2.json", later)
}

/// Tools → Operation History opens and closes through its normal command.
#[test]
fn operation_history_opens_and_closes() {
    use crate::ui::commands::Cmd;
    let mut gui = Gui::start("op_history", None);
    gui.app.run(Cmd::OperationHistory, &gui.ctx);
    gui.frames(3);
    assert!(gui.app.operation_history.is_some());
    assert!(gui.shows(tr("op_history.title")), "{}", gui.describe());
    gui.click(tr("btn.close"));
    gui.frames(2);
    assert!(gui.app.operation_history.is_none());
}

/// Tools → Comparison diagnostics explains raw bytes, rules and effective differences.
#[test]
fn comparison_diagnostics_dialog_shows_result_and_copies_summary() {
    use crate::ui::commands::Cmd;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\nold\n"), ("b.txt", "one\nnew\n")]);
    let mut gui = Gui::start(
        "comparison_diagnostics",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    gui.settle();
    gui.app.run(Cmd::ComparisonDiagnostics, &gui.ctx);
    gui.frames(2);
    assert!(
        gui.app.diagnostics_dlg.is_some(),
        "diagnostics dialog should open: {}",
        gui.describe()
    );
    let dlg = gui.app.diagnostics_dlg.as_ref().unwrap();
    assert!(
        dlg.rows
            .iter()
            .any(|(k, v)| k == tr("diagnostics.result") && !v.is_empty()),
        "result row present: {:?}",
        dlg.rows
    );
    assert!(
        dlg.summary
            .contains(tr("diagnostics.effective_differences")),
        "copyable summary uses localized labels: {}",
        dlg.summary
    );
    assert!(
        !dlg.summary.contains("diagnostics.note_"),
        "clipboard must not dump i18n keys: {}",
        dlg.summary
    );
    gui.click(tr("btn.copy"));
    gui.settle();
    assert!(
        gui.copied
            .iter()
            .any(|t| t.contains(tr("diagnostics.effective_differences"))
                && !t.contains("diagnostics.note_")),
        "copy puts localized summary on clipboard: {:?}",
        gui.copied
    );
    gui.click(tr("btn.close"));
    gui.settle();
    assert!(gui.app.diagnostics_dlg.is_none());
}

/// Leaving a text tab for another drops layout and inline caches; edits and navigation stay.
#[test]
fn activating_another_tab_releases_inactive_recomputable_caches() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a1.txt", "one\nold\n"),
            ("b1.txt", "one\nnew\n"),
            ("a2.txt", "aaa\n"),
            ("b2.txt", "bbb\n"),
        ],
    );
    let mut gui = Gui::start(
        "inactive_tab_caches",
        compare(&[d.join("a1.txt"), d.join("b1.txt")]),
    );
    gui.settle();
    gui.frames(2);
    let mem = |v: &TextView, key: &str| {
        v.memory_use()
            .into_iter()
            .find(|(k, _)| *k == key)
            .map(|(_, b)| b)
            .unwrap_or(0)
    };
    assert!(
        mem(gui.text_view(), "layout") > 0,
        "painted tab should hold layout bytes"
    );
    if let Content::Text(v) = &mut gui.app.tabs[0].content {
        v.panes[1].doc.modified = true;
        v.cur_block = Some(0);
    }
    gui.app
        .open(compare(&[d.join("a2.txt"), d.join("b2.txt")]).unwrap());
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 2);
    assert_eq!(gui.app.active, 1);
    let Content::Text(v) = &gui.app.tabs[0].content else {
        panic!("first tab should still be text");
    };
    assert_eq!(mem(v, "layout"), 0, "inactive tab layout cleared");
    assert_eq!(
        mem(v, "inline differences"),
        0,
        "inactive inline cache cleared"
    );
    assert!(v.panes[1].doc.modified, "edit flag kept");
    assert_eq!(v.cur_block, Some(0), "nav kept");
    assert!(!v.diff.rows.is_empty(), "diff kept");
}

/// Only the comparisons checked in the recovery dialog are restored; unchecked ones stay
/// discarded with the snapshot when Restore selected finishes.
#[test]
fn recovery_restores_only_the_comparisons_selected() {
    use crate::core::recovery;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a1.txt", "one\n"),
            ("b1.txt", "two\n"),
            ("a2.txt", "aaa\n"),
            ("b2.txt", "bbb\n"),
        ],
    );
    let snaps = d.join("recovery");
    let mut gui = Gui::start(
        "recovery_pick_build",
        compare(&[d.join("a1.txt"), d.join("b1.txt")]),
    );
    gui.settle();
    press(&mut gui, crate::ui::commands::Cmd::CopyRight);
    gui.app
        .open(compare(&[d.join("a2.txt"), d.join("b2.txt")]).unwrap());
    gui.settle();
    press(&mut gui, crate::ui::commands::Cmd::CopyRight);
    assert_eq!(gui.app.tabs.len(), 2);
    recovery::write(&snaps, "session-1-1.json", gui.app.recovery_snapshot()).unwrap();
    let later = std::time::SystemTime::now() + recovery::ABANDONED_AFTER;
    let found = recovery::abandoned(&snaps, "session-2-2.json", later);
    let mut offer = RecoveryOffer::new(found);
    assert_eq!(offer.selected, vec![vec![true, true]]);
    // Leave only the second comparison checked.
    offer.selected[0][0] = false;
    let mut gui = Gui::start("recovery_pick_restore", None);
    let titles: Vec<String> = offer.found[0]
        .snapshot
        .as_ref()
        .unwrap()
        .tabs
        .iter()
        .map(|t| t.tab.paths.join(" ↔ "))
        .collect();
    gui.app.recovery_offer = Some(offer);
    gui.frames(2);
    // Each check box goes by the comparison beside it, and says whether it is on.
    let boxes: Vec<(String, bool)> = gui
        .widgets
        .iter()
        .filter(|w| w.role == accesskit::Role::CheckBox && titles.contains(&w.label))
        .map(|w| (w.label.clone(), w.toggled == Some(accesskit::Toggled::True)))
        .collect();
    let expected: Vec<(String, bool)> = titles.iter().cloned().zip([false, true]).collect();
    assert_eq!(boxes, expected, "{}", gui.describe());
    assert!(
        gui.shows(tr("recovery.restore_selected")),
        "{}",
        gui.describe()
    );
    gui.click(tr("recovery.restore_selected"));
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 1, "{}", gui.describe());
    assert!(
        gui.app.tabs[0].title().contains("a2.txt"),
        "only the selected tab: {}",
        gui.app.tabs[0].title()
    );
    assert!(gui.text_view().panes[1].doc.modified);
}

/// Unsaved text whose files can no longer be opened comes back in a new tab of its own, each
/// side named after its file, and is kept in this run's snapshot, as the text of those files,
/// until it is saved.
#[test]
fn recovered_text_of_a_missing_file_opens_untitled_and_is_kept_until_saved() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "same\nold\n"), ("b.txt", "same\nnew\n")]);
    let (a, b) = (d.join("a.txt"), d.join("b.txt"));
    let snaps = d.join("recovery");
    let found = leave_edited_snapshot(&snaps, &a, &b);
    assert_eq!(found.len(), 1);
    std::fs::remove_file(&b).unwrap();

    let mut gui = Gui::start("recovery_missing", None);
    gui.app.cfg.recovery = true;
    gui.app.recovery_dir = Some(snaps.clone());
    gui.app.recovery_offer = Some(RecoveryOffer::new(found));
    gui.frames(2);
    gui.click(tr("recovery.restore_selected"));
    gui.settle();

    assert_eq!(gui.app.tabs.len(), 1, "{}", gui.describe());
    let v = gui.text_view();
    assert_eq!(v.panes[1].doc.lines, ["same", "old"]);
    assert!(v.panes[1].doc.modified, "the recovered text is not saved");
    let named = |p: &Path| Some(p.display().to_string());
    assert_eq!(v.panes[0].doc.description, named(&a));
    assert_eq!(v.panes[1].doc.description, named(&b));
    assert!(!b.exists(), "restoring writes no file");
    assert!(
        gui.toasts()
            .iter()
            .any(|(_, t)| t.contains(&trf("recovery.kept", &[("n", "1".into())]))),
        "{:?}",
        gui.toasts()
    );
    // The snapshot it came from is gone; this run's holds the text, and is not taken for one
    // left behind while it runs.
    assert!(!snaps.join("session-1-1.json").exists());
    let own = std::fs::read(snaps.join(&gui.app.recovery_name)).unwrap();
    let snapshot: recovery::Snapshot = serde_json::from_slice(&own).unwrap();
    assert_eq!(snapshot.tabs.len(), 1);
    assert_eq!(snapshot.tabs[0].tab.paths(), [a.clone(), b.clone()]);
    assert_eq!(snapshot.unsaved_sides(), 1);
    let later = std::time::SystemTime::now() + recovery::ABANDONED_AFTER * 2;
    assert!(recovery::abandoned(&snaps, "session-2-2.json", later).is_empty());

    // Saved, it is no longer kept.
    match gui.app.tabs[0].content.view_mut() {
        Content::Text(v) => v.panes.iter_mut().for_each(|p| p.doc.modified = false),
        _ => unreachable!(),
    }
    assert!(gui.app.recovery_snapshot().tabs.is_empty());
}

/// A comparison of the same files open as another kind (binary, here) does not take the
/// recovered text, which it could not show: a text compare of its own opens.
#[test]
fn a_recovered_comparison_never_goes_into_a_tab_of_another_kind() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "same\nold\n"), ("b.txt", "same\nnew\n")]);
    let (a, b) = (d.join("a.txt"), d.join("b.txt"));
    let snaps = d.join("recovery");
    let found = leave_edited_snapshot(&snaps, &a, &b);

    let binary = OpenRequest {
        paths: vec![a.clone(), b.clone()],
        kind: Some(FileKind::Binary),
        ..Default::default()
    };
    let mut gui = Gui::start("recovery_other_kind", Some(binary));
    gui.settle();
    assert!(matches!(gui.app.tabs[0].content.view(), Content::Binary(_)));
    gui.app.recovery_offer = Some(RecoveryOffer::new(found));
    gui.frames(2);
    gui.click(tr("recovery.restore_selected"));
    gui.settle();

    assert_eq!(gui.app.tabs.len(), 2, "{}", gui.describe());
    let v = gui.text_view();
    assert_eq!(v.panes[1].doc.lines, ["same", "old"]);
    assert!(v.panes[1].doc.modified);
}

/// Restoring into a program that already shows the same files, unedited, puts the unsaved text
/// into that tab rather than opening a second one.
#[test]
fn a_recovered_comparison_reuses_an_unedited_tab_of_its_files() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "same\nold\n"), ("b.txt", "same\nnew\n")]);
    let (a, b) = (d.join("a.txt"), d.join("b.txt"));
    let snaps = d.join("recovery");
    let found = leave_edited_snapshot(&snaps, &a, &b);

    let mut gui = Gui::start("recovery_reuse", compare(&[a.clone(), b.clone()]));
    gui.app.cfg.recovery = true;
    gui.app.recovery_dir = Some(snaps.clone());
    gui.settle();
    gui.app.recovery_offer = Some(RecoveryOffer::new(found));
    gui.frames(2);
    gui.click(tr("recovery.restore_selected"));
    gui.settle();

    assert_eq!(gui.app.tabs.len(), 1, "{}", gui.describe());
    let v = gui.text_view();
    assert_eq!(v.panes[1].doc.lines, ["same", "old"]);
    assert!(v.panes[1].doc.modified);
    assert!(!snaps.join("session-1-1.json").exists());
    // Already in this run's snapshot, not only at its next write.
    let own = std::fs::read(snaps.join(&gui.app.recovery_name)).unwrap();
    let snapshot: recovery::Snapshot = serde_json::from_slice(&own).unwrap();
    assert_eq!(snapshot.unsaved_sides(), 1);
}

/// Where this run's snapshot cannot be written, the snapshots restored from are kept, to offer
/// again, and a message says why.
#[test]
fn a_restore_keeps_its_snapshots_when_its_own_cannot_be_written() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "same\nold\n"), ("b.txt", "same\nnew\n")]);
    let (a, b) = (d.join("a.txt"), d.join("b.txt"));
    let snaps = d.join("recovery");
    let found = leave_edited_snapshot(&snaps, &a, &b);

    let mut gui = Gui::start("recovery_unwritable", None);
    gui.app.cfg.recovery = true;
    // A file where its folder would go: nothing can be written there.
    gui.app.recovery_dir = Some(a.clone());
    gui.app.recovery_offer = Some(RecoveryOffer::new(found));
    gui.frames(2);
    gui.click(tr("recovery.restore_selected"));
    gui.settle();

    assert_eq!(gui.app.tabs.len(), 1, "{}", gui.describe());
    assert!(gui.text_view().panes[1].doc.modified);
    assert!(
        snaps.join("session-1-1.json").exists(),
        "kept to offer again"
    );
    let lead = tr("recovery.not_written");
    let lead = &lead[..lead.find('{').unwrap()];
    assert!(
        gui.errors().iter().any(|e| e.starts_with(lead)),
        "{:?}",
        gui.errors()
    );
}

/// Turning recovery off deletes this run's snapshot at once: no write still under way brings it
/// back, and quitting right after leaves nothing to offer.
#[test]
fn turning_recovery_off_deletes_the_snapshot_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let snaps = d.join("recovery");
    let mut gui = Gui::start("recovery_off", compare(&[d.join("a.txt"), d.join("b.txt")]));
    gui.app.cfg.recovery = true;
    gui.app.recovery_dir = Some(snaps.clone());
    gui.settle();
    assert!(gui.app.recovery_at.is_some(), "a snapshot was asked for");
    let own = snaps.join(&gui.app.recovery_name);

    gui.app.cfg.recovery = false;
    gui.app.keep_recovery(&gui.ctx);
    assert!(gui.app.recovery_writer.idle(), "done before it returns");
    assert!(!own.exists());
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(!own.exists(), "nothing written after");
    assert_eq!(
        std::fs::read_dir(&snaps).map_or(0, |e| e.count()),
        0,
        "the lock file too"
    );
}

/// A configuration in `lang` with the fonts at the largest size any desktop gives by default,
/// GNOME's 11 pt (Windows' is 9.75 pt): text 11 pt at 96 dpi, a little bigger than the size
/// the type scale was made for, so the layouts that fit are checked at the size most people
/// see, whatever desktop runs the tests.
fn largest_default_config(lang: &str) -> Config {
    use crate::ui::system_fonts::px_to_pt;
    let size = px_to_pt(11.0 * 96.0 / 72.0);
    let font = crate::config::FontChoice {
        family: String::new(),
        size,
    };
    Config {
        language: lang.to_string(),
        ui_font: font.clone(),
        code_font: font,
        ..config()
    }
}

/// In every language, on a small window, the buttons of the recovery prompt and of the
/// Options dialog lie wholly inside the window and none covers another, so no translation
/// pushes a choice such as *Discard* out of sight.
#[test]
fn dialog_buttons_fit_a_small_window_in_every_language() {
    use crate::core::recovery;
    let small = egui::vec2(800.0, 600.0);
    // A little slack for modal chrome / rounding; buttons must still fit the window.
    let window = Rect::from_min_size(Pos2::ZERO, small).expand(2.0);
    let snapshot = recovery::Snapshot::new(Vec::new(), 0, 0);
    for lang in i18n::languages().iter().map(|l| l.code.clone()) {
        let cfg = largest_default_config(&lang);
        let mut gui = Gui::with_config("dialog_buttons_fit", cfg, None);
        gui.screen = small;
        let check = |gui: &Gui, what: &str, labels: &[&str]| {
            let buttons: Vec<&Widget> = gui
                .widgets
                .iter()
                .filter(|w| w.role == accesskit::Role::Button && labels.contains(&w.label.as_str()))
                .collect();
            assert_eq!(
                buttons.len(),
                labels.len(),
                "{lang} {what}: {labels:?} not all shown\n{}",
                gui.describe()
            );
            for (i, b) in buttons.iter().enumerate() {
                assert!(
                    window.contains_rect(b.rect),
                    "{lang} {what}: {:?} at {:?} is outside the window",
                    b.label,
                    b.rect
                );
                for o in &buttons[i + 1..] {
                    assert!(
                        !b.rect.shrink(0.5).intersects(o.rect.shrink(0.5)),
                        "{lang} {what}: {:?} covers {:?}",
                        b.label,
                        o.label
                    );
                }
            }
        };

        gui.app.recovery_offer = Some(RecoveryOffer::new(vec![recovery::Found {
            path: "session-1-1.json".into(),
            snapshot: Ok(snapshot.clone()),
        }]));
        gui.frames(3);
        check(
            &gui,
            "recovery",
            &[
                tr("recovery.restore_selected"),
                tr("recovery.inspect"),
                tr("recovery.start_fresh"),
                tr("recovery.later"),
            ],
        );
        gui.app.recovery_offer = None;
        gui.frames(2);

        gui.app.open_options(OptTab::General);
        gui.frames(3);
        check(&gui, "options", &[tr("btn.ok"), tr("btn.cancel")]);
    }
}

/// In every language, each menu of the menu bar and each tab of the Options dialog fits an
/// 800×600 window: no item reaches past the window or its menu, and no two lie over one
/// another, however long the translation.
#[test]
fn menus_and_options_fit_a_small_window_in_every_language() {
    use accesskit::Role;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\n2\n")]);
    let small = egui::vec2(800.0, 600.0);
    let window = Rect::from_min_size(Pos2::ZERO, small).expand(1.0);
    let mut found = Vec::new();
    for lang in i18n::languages().iter().map(|l| l.code.clone()) {
        let cfg = largest_default_config(&lang);
        let mut gui = Gui::with_config(
            "menus_fit",
            cfg,
            compare(&[d.join("a.txt"), d.join("b.txt")]),
        );
        gui.screen = small;
        gui.settle();
        // What the window shows without a menu or dialog: covered by one, not part of it.
        let behind: Vec<(String, Rect)> = gui
            .controls
            .iter()
            .map(|w| (w.label.clone(), w.rect))
            .collect();
        let on_top = |w: &Widget| !behind.iter().any(|(l, r)| *l == w.label && *r == w.rect);
        for menu in MENUS {
            gui.click_menu(tr(menu));
            gui.frames(3);
            let shown = popups(&gui);
            let Some(&area) = shown.iter().max_by(|a, b| a.area().total_cmp(&b.area())) else {
                found.push(format!("{lang} {menu}: did not open"));
                continue;
            };
            if !window.contains_rect(area) {
                found.push(format!("{lang} {menu}: the menu at {area:?} is cut off"));
            }
            let items: Vec<&Widget> = gui
                .controls
                .iter()
                .filter(|w| {
                    matches!(
                        w.role,
                        Role::Button | Role::MenuItem | Role::CheckBox | Role::RadioButton
                    ) && w.rect.is_finite()
                        && w.rect.area() > 0.0
                        && area.contains(w.rect.center())
                        && on_top(w)
                })
                .collect();
            if items.len() < 2 {
                found.push(format!("{lang} {menu}: {} items", items.len()));
            }
            for (i, a) in items.iter().enumerate() {
                if a.rect.left() < area.left() - 1.0 || a.rect.right() > area.right() + 1.0 {
                    found.push(format!(
                        "{lang} {menu}: {:?} at {:?} reaches past the menu at {area:?}",
                        a.label, a.rect
                    ));
                }
                for b in &items[i + 1..] {
                    let both = a.rect.intersect(b.rect);
                    if both.width() > 2.0 && both.height() > 2.0 {
                        found.push(format!(
                            "{lang} {menu}: {:?} lies over {:?}",
                            a.label, b.label
                        ));
                    }
                }
            }
            gui.key(Modifiers::NONE, Key::Escape);
            gui.frames(3);
        }
        // The Rules tab is laid out differently with and without rules files: both are
        // checked, whatever files other tests left in the settings folder.
        let long_rules = vec![crate::core::rules::RuleSet {
            name: "Generated logs and build output of the nightly pipeline".into(),
            description: "Ignores timestamps, build numbers and absolute paths".into(),
            ..Default::default()
        }];
        let cases = OptTab::ALL.iter().flat_map(|&(tab, _, name)| {
            let rules: &[Option<&str>] = if matches!(tab, OptTab::Rules) {
                &[Some("no rules"), Some("rules")]
            } else {
                &[None]
            };
            rules.iter().map(move |&r| (tab, name, r))
        });
        for (tab, key, rules) in cases {
            let name = match rules {
                Some(r) => format!("{key} ({r})"),
                None => key.to_string(),
            };
            let behind: Vec<(String, Rect)> = gui
                .controls
                .iter()
                .map(|w| (w.label.clone(), w.rect))
                .collect();
            let on_top = |w: &Widget| !behind.iter().any(|(l, r)| *l == w.label && *r == w.rect);
            gui.app.open_options(tab);
            if let (Some(r), Some(d)) = (rules, gui.app.options_dlg.as_mut()) {
                d.rule_sets = if r == "rules" {
                    long_rules.clone()
                } else {
                    Vec::new()
                };
            }
            gui.frames(4);
            let Some(&dialog) = popups(&gui)
                .iter()
                .max_by(|a, b| a.area().total_cmp(&b.area()))
            else {
                found.push(format!("{lang} {name}: the Options dialog did not open"));
                continue;
            };
            if !window.contains_rect(dialog) {
                found.push(format!(
                    "{lang} {name}: the dialog at {dialog:?} is cut off"
                ));
            }
            // Only what is in the dialog: the window behind it is covered on purpose.
            let inside = gui
                .controls
                .iter()
                .filter(|w| dialog.contains(w.rect.center()) && on_top(w));
            crowded_among(inside, small.x, &format!("{lang} {name}"), &mut found);
            gui.app.options_dlg = None;
            gui.frames(2);
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// Reopening a saved session waits for each tab, large ones too: it counts what opened and
/// picks the tab to show from them.
#[test]
fn a_restored_session_opens_large_comparisons_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\n2\n")]);
    let mut gui = Gui::start("session_large", None);
    gui.app.background_open_bytes = 1;
    let tab = SessionTab {
        paths: vec![
            d.join("a.txt").display().to_string(),
            d.join("b.txt").display().to_string(),
        ],
        ..Default::default()
    };
    let (active, failed) = gui.app.open_saved_tabs(&[tab], 0);
    assert_eq!((active, failed), (Some(0), 0));
    assert_eq!(gui.app.tabs.len(), 1);
    assert!(gui.app.opening.is_empty(), "nothing left on another thread");
}

/// Large files open on another thread: the window keeps drawing, a *Cancel* button shows,
/// and the tab opens once the comparison is done. A cancelled one never opens, not even after
/// a later comparison has.
#[test]
fn large_comparisons_open_in_the_background_and_can_be_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\nthree\n")]);
    // Big enough for the comparison to take a while in a test build.
    let big: String = (0..3_000_000).map(|i| format!("line {i}\n")).collect();
    write(
        d,
        &[
            ("big-a.txt", &big),
            ("big-b.txt", &big.replacen("line 7\n", "seven\n", 1)),
        ],
    );
    let mut gui = Gui::start("background_open", None);
    gui.app.background_open_bytes = 1;

    gui.app
        .open(compare(&[d.join("a.txt"), d.join("b.txt")]).unwrap());
    assert_eq!(gui.app.tabs.len(), 0, "not opened on the window's thread");
    assert_eq!(gui.app.opening.len(), 1);
    assert!(gui.app.busy(), "a running open counts as busy");
    let names = |a: &str, b: &str| {
        vec![
            d.join(a).display().to_string(),
            d.join(b).display().to_string(),
        ]
    };
    let recent = |g: &Gui, paths: &Vec<String>| g.app.cfg.recent_compares.contains(paths);
    assert!(
        !recent(&gui, &names("a.txt", "b.txt")),
        "remembered only once it opens"
    );
    gui.wait_until("the background comparison", |g| g.app.tabs.len() == 1);
    assert!(gui.app.opening.is_empty());
    assert_eq!(gui.text_view().panes[1].doc.lines, ["one", "three"]);
    assert!(recent(&gui, &names("a.txt", "b.txt")));

    gui.app
        .open(compare(&[d.join("big-a.txt"), d.join("big-b.txt")]).unwrap());
    gui.frames(2);
    assert!(gui.shows(tr("open.title")), "{}", gui.describe());
    let started = Instant::now();
    gui.click(tr("btn.cancel"));
    assert!(gui.app.opening.is_empty(), "cancelled at once");
    gui.app
        .open(compare(&[d.join("b.txt"), d.join("a.txt")]).unwrap());
    gui.wait_until("the later comparison", |g| g.app.tabs.len() == 2);
    // Long enough for the cancelled job to have finished, had it not stopped.
    while started.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(20));
        gui.frame();
    }
    assert_eq!(
        gui.app.tabs.len(),
        2,
        "the cancelled comparison never opens"
    );
    assert!(
        !recent(&gui, &names("big-a.txt", "big-b.txt")),
        "nor is it remembered"
    );
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(!gui.shows(tr("open.title")));
}

/// A long session on large files: tabs switched every frame, closed and opened again, large
/// comparisons started and cancelled in the background, edits undone and redone. Nothing
/// fails, no file is written, and every tab ends as it began.
#[test]
fn a_long_session_of_switching_editing_and_cancelling_stays_consistent() {
    use crate::ui::commands::Cmd;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let side = |seed: usize| -> String {
        (0..40_000)
            .map(|i| {
                if i % 97 == seed {
                    format!("changed {i}\n")
                } else {
                    format!("line {i} of the file\n")
                }
            })
            .collect()
    };
    write(
        d,
        &[
            ("a.txt", &side(1)),
            ("b.txt", &side(2)),
            ("c.txt", &side(3)),
        ],
    );
    let pairs = [("a.txt", "b.txt"), ("b.txt", "c.txt"), ("a.txt", "c.txt")];
    let originals: Vec<String> = ["a.txt", "b.txt", "c.txt"]
        .iter()
        .map(|n| read(&d.join(n)))
        .collect();
    let mut gui = Gui::start("long_session", None);
    for (l, r) in pairs {
        gui.app.open(compare(&[d.join(l), d.join(r)]).unwrap());
    }
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 3);
    // Each tab's lines, by its files: a tab opened again comes last.
    let lines_of = |gui: &Gui| -> std::collections::BTreeMap<Vec<PathBuf>, Vec<Vec<String>>> {
        gui.app
            .tabs
            .iter()
            .map(|t| match &t.content {
                Content::Text(v) => (
                    t.source.clone(),
                    v.panes.iter().map(|p| p.doc.lines.clone()).collect(),
                ),
                _ => panic!("a text tab"),
            })
            .collect()
    };
    let before = lines_of(&gui);

    for round in 0..12 {
        // Switching on every frame.
        for _ in 0..6 {
            press(&mut gui, Cmd::NextTab);
        }
        // Edits in the tab in front, undone and redone, then undone for good.
        let tab = gui.app.active;
        for _ in 0..3 {
            press(&mut gui, Cmd::NextDiff);
            press(&mut gui, Cmd::CopyRight);
        }
        assert!(gui.text_view().panes[1].doc.modified, "round {round}");
        for _ in 0..3 {
            press(&mut gui, Cmd::Undo);
        }
        for _ in 0..3 {
            press(&mut gui, Cmd::Redo);
        }
        for _ in 0..3 {
            press(&mut gui, Cmd::Undo);
        }
        assert_eq!(gui.app.active, tab);
        let source = gui.app.tabs[tab].source.clone();
        assert!(
            lines_of(&gui)[&source] == before[&source],
            "round {round}: {source:?} not undone to the start"
        );
        // A large comparison started in the background and cancelled.
        gui.app.background_open_bytes = 1;
        gui.app
            .open(compare(&[d.join("c.txt"), d.join("a.txt")]).unwrap());
        // Cancelled before a frame: a fast machine finishes it within one.
        let id = gui.app.opening.last().unwrap().id;
        gui.app.cancel_open(id);
        gui.frame();
        gui.app.background_open_bytes = BACKGROUND_OPEN_BYTES;
        // A tab closed and opened again, at the end.
        let (l, r) = pairs[round % 3];
        let at = gui
            .app
            .tabs
            .iter()
            .position(|t| t.source == [d.join(l), d.join(r)])
            .unwrap();
        gui.app.active = at;
        gui.frame();
        press(&mut gui, Cmd::CloseTab);
        assert_eq!(
            gui.app.tabs.len(),
            2,
            "round {round}: an unedited tab closes without asking"
        );
        gui.app.open(compare(&[d.join(l), d.join(r)]).unwrap());
        gui.frame();
        assert_eq!(gui.app.tabs.len(), 3);
    }
    gui.frames(30);
    assert_eq!(gui.app.tabs.len(), 3, "no cancelled comparison opened late");
    assert!(lines_of(&gui) == before, "every tab as it began");
    let now: Vec<String> = ["a.txt", "b.txt", "c.txt"]
        .iter()
        .map(|n| read(&d.join(n)))
        .collect();
    assert_eq!(now, originals, "no file written");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// A menu opened from the keyboard and closed with Escape leaves the focus on its button, so
/// the keyboard carries on from there.
#[test]
fn closing_a_menu_with_escape_leaves_the_focus_on_its_button() {
    let mut gui = Gui::start("menu_focus_back", None);
    for menu in [tr("menu.file"), tr("menu.edit"), tr("menu.help")] {
        let button = gui.tab_to(menu, |w| {
            named(w, menu) && w.role == accesskit::Role::Button
        });
        gui.key(Modifiers::NONE, Key::Enter);
        gui.frames(3);
        assert!(!popups(&gui).is_empty(), "{menu}: Enter opens it");
        gui.key(Modifiers::NONE, Key::Escape);
        gui.frames(3);
        assert!(popups(&gui).is_empty(), "{menu}: Escape closes it");
        let focus = gui.focus.clone();
        assert!(
            focus.as_ref().is_some_and(|f| f.rect == button.rect),
            "{menu}: the focus is on {:?}",
            focus.as_ref().map(|f| (f.role, f.label.clone()))
        );
    }
}

/// A command run from a menu that puts the focus somewhere (Find, into its field) keeps it
/// there: neither the menu's button nor what had the focus before the menu takes it back.
#[test]
fn a_menu_command_that_moves_the_focus_keeps_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\n2\n")]);
    for focused_before in [false, true] {
        let mut gui = Gui::start(
            "menu_command_focus",
            compare(&[d.join("a.txt"), d.join("b.txt")]),
        );
        gui.settle();
        if focused_before {
            gui.tab_to("a button", |w| w.role == accesskit::Role::Button);
            gui.frames(3);
        }
        let find = tr(crate::ui::commands::Cmd::Find.label()).to_string();
        gui.menu(&[tr("menu.edit"), &find]);
        gui.frames(8);
        let focus = gui.focus.clone();
        assert!(
            focus
                .as_ref()
                .is_some_and(|f| f.role == accesskit::Role::TextInput),
            "focused before: {focused_before}; the find field keeps the focus, not {:?}",
            focus.as_ref().map(|f| (f.role, f.label.clone()))
        );
    }
}

#[test]
fn the_start_page_compares_the_typed_paths() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let mut gui = Gui::start("start_launcher", None);
    assert!(!gui.widget(tr("btn.compare")).enabled);
    let fields: Vec<_> = gui
        .widgets
        .iter()
        .filter(|w| w.role == accesskit::Role::TextInput)
        .map(|w| w.rect.center())
        .collect();
    assert_eq!(fields.len(), 2);
    for (at, file) in fields.into_iter().zip(["a.txt", "b.txt"]) {
        gui.click_at(at);
        gui.type_text(&d.join(file).display().to_string());
        gui.frames(2);
    }
    gui.click(tr("btn.compare"));
    assert_eq!(gui.app.tabs.len(), 1);
    assert_eq!(gui.text_view().panes[1].doc.lines, ["two"]);
}

#[test]
fn the_inline_view_keeps_navigation_and_copying() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[("a.txt", "one\ntwo\nthree\n"), ("b.txt", "one\n2\nthree\n")],
    );
    let mut gui = Gui::start("inline_view", compare(&[d.join("a.txt"), d.join("b.txt")]));
    gui.click(tr("cmd.inline_view"));
    assert!(gui.text_view().unified);
    gui.key(ALT, Key::ArrowDown);
    assert_eq!(gui.text_view().cur_block, Some(0));
    gui.key(ALT, Key::ArrowRight);
    assert_eq!(gui.text_view().panes[1].doc.lines[1], "two");
    gui.click(tr("cmd.inline_view"));
    assert!(!gui.text_view().unified);

    gui.key(CMD, Key::K);
    gui.type_text(tr("cmd.inline_view"));
    gui.key(Modifiers::NONE, Key::Enter);
    assert!(gui.text_view().unified);
}

#[test]
fn the_inline_view_moves_the_cursor_but_does_not_edit() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let left: String = (1..=40).map(|i| format!("line {i}\n")).collect();
    let right = left
        .replace("line 2\n", "two\n")
        .replace("line 39\n", "thirty-nine\n");
    write(d, &[("a.txt", &left), ("b.txt", &right)]);
    let mut gui = Gui::start(
        "inline_view_keys",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    gui.key(Modifiers::NONE, Key::ArrowDown);
    gui.key(Modifiers::SHIFT, Key::ArrowDown);
    gui.click(tr("cmd.inline_view"));
    let before = gui.text_view().panes[1].doc.text();
    // Neither pasting over the selection nor Enter edits; the arrow keys still move.
    gui.events.push(Event::Paste("x\n".into()));
    gui.frames(2);
    assert_eq!(gui.text_view().panes[1].doc.text(), before);
    gui.key(Modifiers::NONE, Key::Enter);
    let row = gui.text_view().cursor_row.unwrap();
    gui.key(Modifiers::NONE, Key::ArrowDown);
    assert!(gui.text_view().cursor_row.unwrap() > row);
    gui.key(CMD, Key::End);
    assert_eq!(gui.text_view().cursor_row, Some(39));
    assert_eq!(gui.text_view().panes[1].doc.text(), before);
}

#[test]
fn the_merge_bar_counts_conflicts_down_to_a_saved_result() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left.txt", "a\nleft\nc\nd\ne\nL2\n"),
            ("base.txt", "a\nb\nc\nd\ne\nb2\n"),
            ("right.txt", "a\nright\nc\nd\ne\nR2\n"),
        ],
    );
    let paths = ["left.txt", "base.txt", "right.txt"].map(|f| d.join(f));
    let mut gui = Gui::start("merge_bar", compare(&paths));
    let left = |n: usize| trf("merge.conflicts_left", &[("n", n.to_string())]);
    assert!(gui.shows_text(&left(2)));
    assert!(!gui.widget(tr("merge.save_draft")).enabled);

    gui.click(tr("merge.next_conflict"));
    gui.click(tr("merge.take_both"));
    assert_eq!(gui.text_view().panes[1].doc.lines[5..7], ["L2", "R2"]);
    let one = trf("merge.conflicts_left_one", &[("n", "1".into())]);
    assert!(gui.shows_text(&one));

    gui.click(tr("merge.next_conflict"));
    let b = gui.text_view().cur_block.unwrap();
    assert!(gui.text_view().is_open_conflict(b));
    gui.click(tr("merge.mark_resolved"));
    assert!(gui.shows_text(tr("merge.no_conflicts")));
    assert_eq!(gui.text_view().conflicts_left(), 0);

    save_merge_result(&mut gui);
    assert_eq!(read(&paths[1]), "a\nb\nc\nd\ne\nL2\nR2\n");
    assert!(!gui.app.tabs[0].is_modified());
}

/// `git mergetool` runs the configured tool and waits for it; the tool here notes the files Git
/// passes and waits for the test, which opens them as `-o "$MERGED" --wl --wr` would.
#[test]
fn git_mergetool_conflicts_are_resolved_into_the_merged_file() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", dir.path().join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    };
    let commit = |file: &str, text: &str, message: &str| {
        std::fs::write(repo.join(file), text).unwrap();
        assert!(git(&["add", file]).status.success());
        assert!(git(&["commit", "-qm", message]).status.success());
    };
    assert!(git(&["init", "-q"]).status.success());
    for (key, value) in [
        ("user.name", "Test"),
        ("user.email", "test@example.invalid"),
        ("core.autocrlf", "false"),
        ("mergetool.keepBackup", "false"),
        ("mergetool.oxm.trustExitCode", "false"),
        (
            "mergetool.oxm.cmd",
            "printf '%s\\n' \"$LOCAL\" \"$BASE\" \"$REMOTE\" \"$MERGED\" > ../paths.tmp && \
             mv ../paths.tmp ../paths && while [ ! -f ../done ]; do sleep 0.05; done",
        ),
    ] {
        assert!(git(&["config", key, value]).status.success());
    }
    let base = "a\nb\nc\nd\ne\nf\ng\nh\n";
    commit("file.txt", base, "base");
    assert!(git(&["checkout", "-qb", "theirs"]).status.success());
    commit("file.txt", "a\nTHEIRS\nc\nd\nTHEIRS-E\nf\ng\nh\n", "theirs");
    assert!(git(&["checkout", "-q", "-"]).status.success());
    commit("file.txt", "a\nOURS\nc\nd\ne\nf\nOURS-G\nh\n", "ours");
    assert!(!git(&["merge", "-q", "theirs"]).status.success());
    assert!(read(&repo.join("file.txt")).contains("<<<<<<<"));

    let mut tool = std::process::Command::new("git")
        .args(["mergetool", "--tool=oxm", "--no-prompt", "file.txt"])
        .current_dir(&repo)
        .env("GIT_CONFIG_GLOBAL", dir.path().join(".gitconfig"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    struct Release<'a>(&'a Path, &'a mut std::process::Child);
    impl Drop for Release<'_> {
        fn drop(&mut self) {
            let _ = std::fs::write(self.0.join("done"), "");
            let start = Instant::now();
            while self.1.try_wait().ok().flatten().is_none() {
                if start.elapsed() > Duration::from_secs(30) {
                    let _ = self.1.kill();
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    let release = Release(dir.path(), &mut tool);
    let start = Instant::now();
    let listed = loop {
        if let Ok(s) = std::fs::read_to_string(dir.path().join("paths")) {
            break s;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "git mergetool never ran the tool"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let backup = Instant::now();
    let paths: Vec<PathBuf> = listed.lines().map(|p| repo.join(p)).collect();
    assert_eq!(paths.len(), 4, "{listed}");
    let (base_file, merged) = (paths[1].clone(), paths[3].clone());
    assert_eq!(read(&base_file), base);

    let mut gui = Gui::start(
        "git_mergetool",
        Some(OpenRequest {
            paths: paths[..3].to_vec(),
            descriptions: vec![Some("Local".into()), None, Some("Remote".into())],
            read_only: vec![true, false, true],
            output: Some(merged.clone()),
            ..Default::default()
        }),
    );
    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    gui.click(tr("merge.next_conflict"));
    gui.click(tr("merge.take_both"));
    assert_eq!(gui.text_view().conflicts_left(), 0);
    // Git takes the merge as done when the result is newer than its backup, which some shells
    // compare in whole seconds.
    while backup.elapsed() < Duration::from_millis(1100) {
        std::thread::sleep(Duration::from_millis(50));
    }
    save_merge_result(&mut gui);
    let expected = "a\nOURS\nTHEIRS\nc\nd\nTHEIRS-E\nf\nOURS-G\nh\n";
    assert_eq!(read(&merged), expected);
    assert_eq!(read(&base_file), base, "the common base was changed");
    drop(gui);
    drop(release);

    let unmerged = git(&["diff", "--name-only", "--diff-filter=U"]);
    assert!(unmerged.stdout.is_empty(), "Git still sees a conflict");
    let staged = git(&["show", ":file.txt"]);
    assert_eq!(String::from_utf8_lossy(&staged.stdout), expected);
    assert_eq!(read(&repo.join("file.txt")), expected);
}

/// Closing a mergetool tab and opening it from Recently closed still writes `--output`.
#[test]
fn reopening_a_closed_image_mergetool_still_writes_the_output_file() {
    let dir = tempfile::tempdir().unwrap();
    let png = |name: &str, color: [u8; 4]| {
        let path = dir.path().join(name);
        image::RgbaImage::from_pixel(2, 2, image::Rgba(color))
            .save(&path)
            .unwrap();
        path
    };
    let left = png("left.png", [255, 0, 0, 255]);
    let base = png("base.png", [0, 255, 0, 255]);
    let right = png("right.png", [0, 0, 255, 255]);
    let out = dir.path().join("merged.png");
    let base_before = std::fs::read(&base).unwrap();
    let mut gui = Gui::start(
        "reopen_image_mergetool",
        Some(OpenRequest {
            paths: vec![left, base.clone(), right],
            read_only: vec![true, false, true],
            output: Some(out.clone()),
            wait: true,
            ..Default::default()
        }),
    );
    gui.settle();
    gui.app.close_tab(0, true);
    gui.settle();
    assert_eq!(gui.app.closed_tabs.len(), 1);
    let entry = gui.app.closed_tabs[0].clone();
    assert!(gui.app.reopen_closed(&entry));
    gui.settle();
    let Content::Image(v) = &mut gui.app.tabs[0].content else {
        panic!("image view");
    };
    v.first_diff();
    v.copy_current(true);
    v.save().unwrap();
    assert!(out.is_file(), "reopened mergetool did not write the output");
    assert_eq!(std::fs::read(&base).unwrap(), base_before);
}

/// A restored session keeps a revision tab in front of a file compare that was saved after it.
#[test]
fn a_restored_session_keeps_a_revision_tab_in_its_saved_place() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", dir.path().join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    if git(&["init", "-q"]).status.success() {
        assert!(git(&["config", "user.email", "t@example.com"])
            .status
            .success());
        assert!(git(&["config", "user.name", "T"]).status.success());
        assert!(git(&["config", "commit.gpgsign", "false"]).status.success());
        std::fs::write(repo.join("f.txt"), "one\n").unwrap();
        assert!(git(&["add", "f.txt"]).status.success());
        assert!(git(&["commit", "-qm", "first"]).status.success());
        std::fs::write(repo.join("f.txt"), "two\n").unwrap();
        assert!(git(&["commit", "-qam", "second"]).status.success());
    } else {
        return;
    }
    write(dir.path(), &[("left.txt", "a\n"), ("right.txt", "b\n")]);
    let req = crate::core::revisions::Request {
        path: repo.join("f.txt"),
        left: "HEAD~1".into(),
        right: "HEAD".into(),
        scope: crate::core::revisions::Scope::Full,
        merge_base: false,
        provider: crate::core::revisions::Provider::Auto,
        repo: None,
        timeout: None,
        pinned: [None, None],
    };
    let tabs = [
        SessionTab {
            paths: req.pinned_entry(&[None, None]),
            kind: Some("revisions".into()),
            ..Default::default()
        },
        SessionTab {
            paths: vec![
                dir.path().join("left.txt").display().to_string(),
                dir.path().join("right.txt").display().to_string(),
            ],
            kind: Some("text".into()),
            ..Default::default()
        },
    ];
    let mut gui = Gui::start("restore_revision_order", None);
    let (_active, failed) = gui.app.open_saved_tabs(&tabs, 0);
    assert_eq!(failed, 0);
    gui.wait_until("revision tab", |g| {
        g.app.tabs.len() == 2
            && g.app.revisions_load.is_none()
            && g.app.pending_revisions.is_empty()
    });
    assert_eq!(gui.app.tabs.len(), 2);
    assert!(
        gui.app.tabs[0].revisions().is_some(),
        "the revision tab was restored after the file compare"
    );
    assert_eq!(
        gui.app.active, 0,
        "the restored session must focus the saved active revision tab"
    );
}

/// A tab the session leaves out must not shift a revision tab still being captured.
#[test]
fn saving_a_workspace_during_revision_capture_keeps_the_saved_order() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", dir.path().join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    if !git(&["init", "-q"]).status.success() {
        return;
    }
    assert!(git(&["config", "user.email", "t@example.com"])
        .status
        .success());
    assert!(git(&["config", "user.name", "T"]).status.success());
    assert!(git(&["config", "commit.gpgsign", "false"]).status.success());
    std::fs::write(repo.join("f.txt"), "one\n").unwrap();
    assert!(git(&["add", "f.txt"]).status.success());
    assert!(git(&["commit", "-qm", "first"]).status.success());
    std::fs::write(repo.join("f.txt"), "two\n").unwrap();
    assert!(git(&["commit", "-qam", "second"]).status.success());
    write(
        dir.path(),
        &[
            ("left.txt", "a\n"),
            ("right.txt", "b\n"),
            ("other.txt", "c\n"),
            ("more.txt", "d\n"),
        ],
    );
    let req = crate::core::revisions::Request {
        path: repo.join("f.txt"),
        left: "HEAD~1".into(),
        right: "HEAD".into(),
        scope: crate::core::revisions::Scope::Full,
        merge_base: false,
        provider: crate::core::revisions::Provider::Auto,
        repo: None,
        timeout: None,
        pinned: [None, None],
    };
    let left_dir = dir.path().join("folder-left");
    let right_dir = dir.path().join("folder-right");
    std::fs::create_dir(&left_dir).unwrap();
    std::fs::create_dir(&right_dir).unwrap();
    std::fs::write(left_dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(right_dir.join("a.txt"), "b\n").unwrap();
    let mut gui = Gui::start(
        "session_order_during_capture",
        compare_folders(&[left_dir, right_dir]),
    );
    gui.wait_until("folder compare", |g| {
        matches!(
            g.app.tabs.first().map(|t| t.content.view()),
            Some(Content::Folder(f)) if !f.is_running()
        )
    });
    gui.app.run(Cmd::AllDiffs, &gui.ctx);
    gui.settle();
    assert!(
        gui.app
            .tabs
            .iter()
            .any(|t| matches!(t.content, Content::Diffs(_))),
        "All differences did not open"
    );
    let tabs = [
        SessionTab {
            paths: req.pinned_entry(&[None, None]),
            kind: Some("revisions".into()),
            ..Default::default()
        },
        SessionTab {
            paths: vec![
                dir.path().join("other.txt").display().to_string(),
                dir.path().join("more.txt").display().to_string(),
            ],
            kind: Some("text".into()),
            ..Default::default()
        },
    ];
    let (_, failed) = gui.app.open_saved_tabs(&tabs, 0);
    assert_eq!(failed, 0);
    assert!(
        gui.app.revisions_load.is_some() || !gui.app.pending_revisions.is_empty(),
        "the revision tab should still be capturing"
    );
    let saved = gui.app.session_tabs();
    let kinds: Vec<_> = saved
        .iter()
        .map(|t| t.kind.clone().unwrap_or_else(|| "folder".into()))
        .collect();
    assert_eq!(
        kinds,
        ["folder", "revisions", "text"],
        "session order while the revision tab was still capturing: {saved:?}"
    );
}

/// Opening a workspace beside a tab already open keeps the revision tab in its saved place
/// after a pinned tab is moved to the front.
#[test]
fn opening_a_workspace_beside_a_tab_keeps_a_pending_revision_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", dir.path().join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    if !git(&["init", "-q"]).status.success() {
        return;
    }
    assert!(git(&["config", "user.email", "t@example.com"])
        .status
        .success());
    assert!(git(&["config", "user.name", "T"]).status.success());
    assert!(git(&["config", "commit.gpgsign", "false"]).status.success());
    std::fs::write(repo.join("f.txt"), "one\n").unwrap();
    assert!(git(&["add", "f.txt"]).status.success());
    assert!(git(&["commit", "-qm", "first"]).status.success());
    std::fs::write(repo.join("f.txt"), "two\n").unwrap();
    assert!(git(&["commit", "-qam", "second"]).status.success());
    write(
        dir.path(),
        &[
            ("left.txt", "a\n"),
            ("right.txt", "b\n"),
            ("more.txt", "c\n"),
        ],
    );
    let left_dir = dir.path().join("folder-left");
    let right_dir = dir.path().join("folder-right");
    std::fs::create_dir(&left_dir).unwrap();
    std::fs::create_dir(&right_dir).unwrap();
    std::fs::write(left_dir.join("a.txt"), "a\n").unwrap();
    std::fs::write(right_dir.join("a.txt"), "b\n").unwrap();
    let req = crate::core::revisions::Request {
        path: repo.join("f.txt"),
        left: "HEAD~1".into(),
        right: "HEAD".into(),
        scope: crate::core::revisions::Scope::Full,
        merge_base: false,
        provider: crate::core::revisions::Provider::Auto,
        repo: None,
        timeout: None,
        pinned: [None, None],
    };
    let mut gui = Gui::start(
        "workspace_revision_order",
        compare(&[dir.path().join("left.txt"), dir.path().join("right.txt")]),
    );
    gui.settle();
    let tabs = [
        SessionTab {
            paths: vec![
                left_dir.display().to_string(),
                right_dir.display().to_string(),
            ],
            pinned: true,
            ..Default::default()
        },
        SessionTab {
            paths: req.pinned_entry(&[None, None]),
            kind: Some("revisions".into()),
            ..Default::default()
        },
        SessionTab {
            paths: vec![
                dir.path().join("more.txt").display().to_string(),
                dir.path().join("left.txt").display().to_string(),
            ],
            kind: Some("text".into()),
            ..Default::default()
        },
    ];
    let (_, failed) = gui.app.open_saved_tabs(&tabs, 2);
    assert_eq!(failed, 0);
    gui.wait_until("revision tab", |g| {
        g.app.tabs.iter().any(|t| t.revisions().is_some())
            && g.app.revisions_load.is_none()
            && g.app.pending_revisions.is_empty()
    });
    gui.settle();
    let kinds: Vec<_> = gui
        .app
        .tabs
        .iter()
        .map(|t| match t.content.view() {
            Content::Folder(_) => "folder",
            Content::Text(_) if t.revisions().is_some() => "revisions",
            Content::Text(_) => "text",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        ["folder", "text", "revisions", "text"],
        "tab order after the revision tab opened: {kinds:?}"
    );
}

/// Saving a three-way result under another name is not a merge-tool output: reopening the
/// closed tab must show the saved result, not the base written back over it.
#[test]
fn reopening_a_merge_saved_under_another_name_keeps_the_saved_result() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left.txt", "a\nL\nc\nd\n"),
            ("base.txt", "a\nb\nc\nd\n"),
            ("right.txt", "a\nb\nc\nR\n"),
        ],
    );
    let paths = ["left.txt", "base.txt", "right.txt"].map(|f| d.join(f));
    let saved = d.join("merged.txt");
    let mut gui = Gui::start("reopen_merge_save_as", compare(&paths));
    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    let merged = gui.text_view().panes[1].doc.lines.clone();
    assert_eq!(merged, ["a", "L", "c", "R"]);
    std::fs::write(&saved, "a\nL\nc\nR\n").unwrap();
    {
        let v = text_view_mut(&mut gui);
        v.panes[1].doc.path = Some(saved.clone());
        v.panes[1].doc.modified = false;
    }
    gui.app.close_tab(0, true);
    gui.settle();
    assert_eq!(gui.app.closed_tabs.len(), 1);
    let entry = gui.app.closed_tabs[0].clone();
    assert!(gui.app.reopen_closed(&entry));
    gui.settle();
    assert_eq!(
        gui.text_view().panes[1].doc.lines,
        merged,
        "reopened {:?}",
        gui.text_view().panes[1].doc.path
    );
    assert_eq!(
        std::fs::read_to_string(&saved).unwrap(),
        "a\nL\nc\nR\n",
        "reopening rewrote the saved result"
    );
}

/// Quitting while a restored revision tab is still being captured keeps the saved focus.
#[test]
fn saving_the_session_during_revision_capture_keeps_the_focused_tab() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", dir.path().join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    };
    if !git(&["init", "-q"]).status.success() {
        return;
    }
    assert!(git(&["config", "user.email", "t@example.com"])
        .status
        .success());
    assert!(git(&["config", "user.name", "T"]).status.success());
    assert!(git(&["config", "commit.gpgsign", "false"]).status.success());
    std::fs::write(repo.join("f.txt"), "one\n").unwrap();
    assert!(git(&["add", "f.txt"]).status.success());
    assert!(git(&["commit", "-qm", "first"]).status.success());
    std::fs::write(repo.join("f.txt"), "two\n").unwrap();
    assert!(git(&["commit", "-qam", "second"]).status.success());
    write(dir.path(), &[("left.txt", "a\n"), ("right.txt", "b\n")]);
    let req = crate::core::revisions::Request {
        path: repo.join("f.txt"),
        left: "HEAD~1".into(),
        right: "HEAD".into(),
        scope: crate::core::revisions::Scope::Full,
        merge_base: false,
        provider: crate::core::revisions::Provider::Auto,
        repo: None,
        timeout: None,
        pinned: [None, None],
    };
    let tabs = [
        SessionTab {
            paths: req.pinned_entry(&[None, None]),
            kind: Some("revisions".into()),
            ..Default::default()
        },
        SessionTab {
            paths: vec![
                dir.path().join("left.txt").display().to_string(),
                dir.path().join("right.txt").display().to_string(),
            ],
            kind: Some("text".into()),
            ..Default::default()
        },
    ];
    let mut gui = Gui::start("session_focus_during_capture", None);
    let (active, failed) = gui.app.open_saved_tabs(&tabs, 1);
    assert_eq!(failed, 0);
    if let Some(a) = active {
        gui.app.active = a;
    }
    assert!(
        gui.app.revisions_load.is_some() || !gui.app.pending_revisions.is_empty(),
        "the revision tab should still be capturing"
    );
    gui.app.track_session = true;
    gui.app.cfg.restore_session = true;
    gui.app.save_session();
    assert_eq!(gui.app.cfg.session.len(), 2, "{:?}", gui.app.cfg.session);
    assert_eq!(
        gui.app.cfg.session_active, 1,
        "focus saved while the revision tab was still capturing: {:?}",
        gui.app.cfg.session
    );

    // The same restore with the revision tab focused: that tab is not open yet, so the
    // saved focus must still be its place in the session, not the tab that did open.
    let mut gui = Gui::start("session_focus_pending_revision", None);
    let (active, failed) = gui.app.open_saved_tabs(&tabs, 0);
    assert_eq!(failed, 0);
    if let Some(a) = active {
        gui.app.active = a;
    }
    gui.app.track_session = true;
    gui.app.cfg.restore_session = true;
    gui.app.save_session();
    assert_eq!(
        gui.app.cfg.session_active, 0,
        "focus of a revision tab still capturing: {:?}",
        gui.app.cfg.session
    );
    // Capture starts on the next frame; the saved focus stays on that tab.
    gui.settle();
    if gui.app.revisions_load.is_some() || !gui.app.pending_revisions.is_empty() {
        gui.app.save_session();
        assert_eq!(
            gui.app.cfg.session_active, 0,
            "focus after capture started: {:?}",
            gui.app.cfg.session
        );
    }
}

/// The result of a merge opened in the window goes to a file of its own, which the first save
/// asks for: the base is written only when it is picked there and that is confirmed.
#[test]
fn a_merge_opened_in_the_window_keeps_its_base() {
    use crate::ui::file_dialog;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let base = "a\nb\nc\n";
    write(
        d,
        &[
            ("left.txt", "a\nleft\nc\n"),
            ("base.txt", base),
            ("right.txt", base),
        ],
    );
    let paths = ["left.txt", "base.txt", "right.txt"].map(|f| d.join(f));
    let request = || OpenRequest {
        paths: paths.to_vec(),
        ..Default::default()
    };
    let mut gui = Gui::start("merge_kept_base", Some(request()));
    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    assert!(gui.shows(tr("merge.save_asks")), "{}", gui.describe());

    // No file picked: nothing is written, and closing with *Save* does not lose the result.
    let asked = file_dialog::asked();
    gui.click(tr("merge.finalize"));
    assert_eq!(file_dialog::asked(), asked + 1);
    assert!(!gui.shows(tr("merge.overwrite_input")));
    assert!(gui.app.tabs[0].save().is_err());
    assert!(gui.app.tabs[0].is_modified());
    assert_eq!(read(&paths[1]), base);

    let merged = d.join("merged.txt");
    file_dialog::answer_save(&merged);
    gui.click(tr("merge.finalize"));
    assert_eq!(read(&merged), "a\nleft\nc\n");
    assert_eq!(read(&paths[1]), base);
    assert!(!gui.app.tabs[0].is_modified());
    let done = trf("merge.finalized_to", &[("file", "merged.txt".into())]);
    assert!(gui.shows(&done), "{}", gui.describe());
    // Once it has a file it is saved there.
    let asked = file_dialog::asked();
    text_view_mut(&mut gui).panes[1].doc.modified = true;
    gui.key(CMD, Key::S);
    assert_eq!(file_dialog::asked(), asked);
    assert!(!gui.app.tabs[0].is_modified());

    // The base itself, picked in the dialog, is asked about as any input is.
    gui.app.open(request());
    gui.settle();
    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    file_dialog::answer_save(&paths[1]);
    gui.click(tr("merge.finalize"));
    assert_eq!(read(&paths[1]), base);
    gui.click(tr("btn.cancel"));
    assert!(gui.shows(tr("merge.save_asks")), "{}", gui.describe());

    // The option brings back the merge over the base, which asks to confirm it alone.
    gui.app.close_tab(1, true);
    gui.app.cfg.merge_over_base = true;
    gui.app.open(request());
    gui.settle();
    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    let asked = file_dialog::asked();
    save_merge_result(&mut gui);
    assert_eq!(file_dialog::asked(), asked);
    assert_eq!(read(&paths[1]), "a\nleft\nc\n");
}

/// The same for a merge of bytes and of images, whose bar has no confirmation of its own.
#[test]
fn a_binary_or_image_merge_opened_in_the_window_keeps_its_base() {
    use crate::ui::file_dialog;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    for (name, byte) in [("left.bin", 1u8), ("base.bin", 2), ("right.bin", 2)] {
        std::fs::write(d.join(name), [0, byte, 0, 255]).unwrap();
    }
    for (name, value) in [("left.png", 10u8), ("base.png", 90), ("right.png", 90)] {
        let image = image::RgbaImage::from_pixel(8, 8, image::Rgba([value, 0, 0, 255]));
        image.save(d.join(name)).unwrap();
    }
    let mut gui = Gui::start("merge_kept_bytes", None);
    for ext in ["bin", "png"] {
        let paths = ["left", "base", "right"].map(|n| d.join(format!("{n}.{ext}")));
        let before = std::fs::read(&paths[1]).unwrap();
        gui.app.open(OpenRequest {
            paths: paths.to_vec(),
            ..Default::default()
        });
        gui.settle();
        let tab = gui.app.tabs.last_mut().unwrap();
        match &mut tab.content {
            Content::Binary(v) => v.copy_all(true),
            Content::Image(v) => {
                v.first_diff();
                v.copy_current(true);
            }
            _ => panic!("{ext}"),
        }
        assert!(tab.is_modified(), "{ext}");
        let asked = file_dialog::asked();
        assert!(tab.save().is_err(), "{ext}: no file was picked");
        assert_eq!(file_dialog::asked(), asked + 1);
        assert!(tab.is_modified(), "{ext}");
        let merged = d.join(format!("merged.{ext}"));
        file_dialog::answer_save(&merged);
        tab.save().unwrap();
        assert!(!tab.is_modified(), "{ext}");
        assert!(merged.is_file(), "{ext}");
        assert_eq!(std::fs::read(&paths[1]).unwrap(), before, "{ext}");
    }
}

/// *Verify result* must not make a later save look like an unanswered confirmation.
#[test]
fn verifying_a_merge_does_not_block_saving_the_tab() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left.txt", "a\nleft\nc\n"),
            ("base.txt", "a\nb\nc\n"),
            ("right.txt", "a\nright\nc\n"),
        ],
    );
    let paths = ["left.txt", "base.txt", "right.txt"].map(|f| d.join(f));
    let mut gui = Gui::start("verify_then_save", compare(&paths));
    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    gui.key(ALT, Key::PageDown);
    gui.key(ALT, Key::ArrowRight);
    save_merge_result(&mut gui);
    assert!(!gui.app.tabs[0].is_modified());
    text_view_mut(&mut gui).verify_merge();
    gui.app.tabs[0]
        .save()
        .expect("a verified merge that is already saved should save again");
}

/// Exit *Save all* saves unsaved tabs. An unmodified merge must not open an overwrite confirm
/// and keep the window from closing.
#[test]
fn exit_save_all_leaves_an_unmodified_merge_alone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left.txt", "same\n"),
            ("base.txt", "same\n"),
            ("right.txt", "same\n"),
            ("a.txt", "old\n"),
            ("b.txt", "new\n"),
        ],
    );
    let paths = ["left.txt", "base.txt", "right.txt"].map(|f| d.join(f));
    let mut gui = Gui::start("unmodified_merge_save", compare(&paths));
    assert!(!gui.app.tabs[0].is_modified());
    gui.drop_files(&[d.join("a.txt"), d.join("b.txt")]);
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 2);
    gui.app.active = 1;
    gui.key(ALT, Key::ArrowRight);
    assert!(gui.app.tabs[1].is_modified());
    gui.close_asked = true;
    gui.settle();
    assert!(gui.shows(tr("btn.save_all")), "{}", gui.describe());
    gui.click(tr("btn.save_all"));
    gui.frames(3);
    assert!(gui.closed, "exit stayed open: {:?}", gui.errors());
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(read(&d.join("base.txt")), "same\n");
    assert_eq!(read(&d.join("b.txt")), "old\n");
}

/// A three-way image merge with `--output` writes the middle pane to that file, not the base.
#[test]
fn an_image_mergetool_save_writes_the_output_file() {
    let dir = tempfile::tempdir().unwrap();
    let png = |name: &str, color: [u8; 4]| {
        let path = dir.path().join(name);
        image::RgbaImage::from_pixel(2, 2, image::Rgba(color))
            .save(&path)
            .unwrap();
        path
    };
    let left = png("left.png", [255, 0, 0, 255]);
    let base = png("base.png", [0, 255, 0, 255]);
    let right = png("right.png", [0, 0, 255, 255]);
    let out = dir.path().join("merged.png");
    let base_before = std::fs::read(&base).unwrap();
    let mut gui = Gui::start(
        "image_mergetool",
        Some(OpenRequest {
            paths: vec![left, base.clone(), right],
            read_only: vec![true, false, true],
            output: Some(out.clone()),
            wait: true,
            ..Default::default()
        }),
    );
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let Content::Image(v) = &mut gui.app.tabs[0].content else {
        panic!("image view");
    };
    v.first_diff();
    v.copy_current(true);
    v.save().unwrap();
    assert!(out.is_file(), "mergetool output was not written");
    assert_eq!(
        std::fs::read(&base).unwrap(),
        base_before,
        "the base was changed"
    );
    assert_eq!(
        image::open(&out).unwrap().to_rgba8().get_pixel(0, 0).0,
        [255, 0, 0, 255]
    );
    assert!(
        crate::core::merge_session::is_finalized(&out),
        "a resolved image merge must finalize for the mergetool exit code"
    );
}

#[test]
fn a_notebook_merged_into_an_output_file_is_merged_as_the_file_itself() {
    let dir = tempfile::tempdir().unwrap();
    let cell = |src: &str| {
        format!(
            r#"{{"cells":[{{"cell_type":"code","source":["{src}"],"outputs":[]}}],"nbformat":4,"nbformat_minor":5}}"#
        )
    };
    let (ours, base) = (cell("print(1)"), cell("print(0)"));
    write(
        dir.path(),
        &[
            ("local.ipynb", ours.as_str()),
            ("base.ipynb", base.as_str()),
            ("remote.ipynb", base.as_str()),
        ],
    );
    let merged = dir.path().join("merged.ipynb");
    std::fs::write(&merged, &base).unwrap();
    let mut gui = Gui::start(
        "notebook_mergetool",
        Some(OpenRequest {
            paths: ["local", "base", "remote"]
                .map(|n| dir.path().join(format!("{n}.ipynb")))
                .to_vec(),
            read_only: vec![true, false, true],
            output: Some(merged.clone()),
            ..Default::default()
        }),
    );
    let v = gui.text_view();
    for (p, pane) in v.panes.iter().enumerate().take(3) {
        assert!(!pane.doc.compare_only, "pane {p} was read as cells");
    }
    assert!(!v.panes[1].doc.read_only);
    gui.menu(&[tr("menu.merge"), tr("cmd.auto_merge")]);
    save_merge_result(&mut gui);
    let saved: serde_json::Value = serde_json::from_str(&read(&merged)).unwrap();
    assert_eq!(saved["cells"][0]["source"][0], "print(1)");
}

#[test]
fn text_read_out_of_a_notebook_is_never_saved_over_it() {
    let dir = tempfile::tempdir().unwrap();
    let nb = r#"{"cells":[{"cell_type":"code","source":["x"],"outputs":[]}],"nbformat":4}"#;
    write(dir.path(), &[("a.ipynb", nb), ("b.ipynb", nb)]);
    let mut docs: Vec<TextDoc> = ["a", "b"]
        .iter()
        .map(|n| {
            crate::core::unpacker::load_doc(
                &dir.path().join(format!("{n}.ipynb")),
                &Default::default(),
                None,
            )
            .unwrap()
        })
        .collect();
    let out = dir.path().join("b.ipynb");
    crate::ui::text_view::redirect_output(&mut docs, &out);
    assert!(
        docs[1].read_only,
        "an output side read as cells became writable"
    );
    let mut v = TextView::new(docs, &crate::config::Config::default());
    v.panes[1].doc.read_only = false;
    v.panes[1].doc.modified = true;
    assert!(v.save_pane(1).is_err());
    assert_eq!(read(&out), nb);
}

fn merge_folders(d: &Path) -> [PathBuf; 3] {
    write(
        d,
        &[
            ("left/same.txt", "same\n"),
            ("left/changed.txt", "left\n"),
            ("left/both.txt", "left\n"),
            ("left/gone.txt", "gone\n"),
            ("mid/same.txt", "same\n"),
            ("mid/changed.txt", "base\n"),
            ("mid/both.txt", "base\n"),
            ("mid/gone.txt", "gone\n"),
            ("right/same.txt", "same\n"),
            ("right/changed.txt", "base\n"),
            ("right/both.txt", "right\n"),
            ("right/sub/added.txt", "added\n"),
        ],
    );
    ["left", "mid", "right"].map(|f| d.join(f))
}

fn compare_folders(paths: &[PathBuf]) -> Option<OpenRequest> {
    Some(OpenRequest {
        paths: paths.to_vec(),
        recursive: Some(true),
        ..Default::default()
    })
}

/// A folder's patch holds the files that can be written as text and names the others, such
/// as a file in another encoding than UTF-8, rather than failing and saving nothing.
#[test]
fn a_folder_patch_leaves_out_and_names_files_it_cannot_write() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("left/a.txt", "old\n"), ("right/a.txt", "new\n")]);
    // "café" in windows-1252, which a text patch cannot hold.
    std::fs::write(d.join("left/b.txt"), b"caf\xe9 1\n").unwrap();
    std::fs::write(d.join("right/b.txt"), b"caf\xe9 2\n").unwrap();
    // A workbook, which the compare reads as a document rather than skipping as bytes.
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    for side in ["left", "right"] {
        std::fs::copy(
            samples.join(side).join("docs/budget.xlsx"),
            d.join(side).join("budget.xlsx"),
        )
        .unwrap();
    }
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("folder_patch_left_out", compare_folders(&roots));
    gui.wait_until("the compare", |g| !g.busy());
    let Content::Folder(v) = gui.app.tabs[0].content.view() else {
        panic!("not a folder compare");
    };
    let patch = v.make_patch(PatchStyle::Unified, 3);
    assert!(
        patch.text.contains("-old") && patch.text.contains("+new"),
        "{}",
        patch.text
    );
    assert!(!patch.text.contains("caf"), "{}", patch.text);
    let left = |name: &str| patch.left_out.iter().find(|l| l.file == name).cloned();
    // A text file whose changes are lost: not binary, explained by its encoding.
    let text = left("b.txt").expect("b.txt is left out");
    assert!(!text.binary && text.why.contains("UTF-8"), "{text:?}");
    // Named as not text, never explained by the encoding its bytes would be read in, and
    // not a lost text change.
    let book = left("budget.xlsx").expect("budget.xlsx is left out");
    assert_eq!(
        (book.why.as_str(), book.binary),
        (tr("patch.not_text"), true)
    );
    assert!(patch.lost_text(), "the text file's changes are missing");
}

#[test]
fn folder_merges_are_previewed_then_carried_out() {
    let dir = tempfile::tempdir().unwrap();
    let roots = merge_folders(dir.path());
    let mut gui = Gui::start("folder_merge", compare_folders(&roots));
    assert!(matches!(gui.app.tabs[0].content, Content::Folder(_)));
    let ascending = format!("{}, {}", tr("col.name"), tr("col.sorted_ascending"));
    assert!(gui.shows(&ascending), "the sort is not announced");
    gui.click(&ascending);
    assert!(gui.shows(&format!(
        "{}, {}",
        tr("col.name"),
        tr("col.sorted_descending")
    )));

    gui.menu(&[tr("menu.merge"), tr("cmd.folder_merge")]);
    let plan = trf(
        "msg.folder_merge_plan",
        &[
            ("copies", "3".into()),
            ("deletes", "1".into()),
            ("merges", "0".into()),
        ],
    );
    assert!(gui.shows(&plan), "the merge is not previewed");
    assert!(gui.shows_text("gone.txt"), "the deletion is not listed");
    assert!(gui.shows_text("both.txt"), "the conflict is not listed");
    let mid = &roots[1];
    assert_eq!(
        read(&mid.join("changed.txt")),
        "base\n",
        "merged before Merge"
    );

    gui.click(tr("btn.merge"));
    assert_eq!(read(&mid.join("changed.txt")), "left\n");
    assert_eq!(read(&mid.join("sub/added.txt")), "added\n");
    assert!(!mid.join("gone.txt").exists());
    assert_eq!(read(&mid.join("both.txt")), "base\n");
    let status = gui.app.tabs[0].status_line();
    assert!(
        status.contains(&trf("msg.op_done", &[("n", "4".into())])),
        "{status}"
    );
    assert!(
        !status.contains(&format!(" — {}:", tr("status.error"))),
        "{status}"
    );
}

/// The synchronization preview keeps its title and its buttons in a window too short for all
/// of it, in every language: what is between them scrolls.
#[test]
fn the_sync_previews_buttons_stay_in_a_short_window() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let files: Vec<(String, &str)> = (0..12)
        .flat_map(|i| {
            [
                (format!("left/n{i}.txt"), "new\n"),
                (format!("right/o{i}.txt"), "old\n"),
            ]
        })
        .collect();
    let files: Vec<(&str, &str)> = files.iter().map(|(p, t)| (p.as_str(), *t)).collect();
    write(d, &files);
    let roots = [d.join("left"), d.join("right")];
    for lang in i18n::languages().iter().map(|l| l.code.clone()) {
        for (screen, size) in [
            (egui::vec2(640.0, 400.0), 13.0),
            (egui::vec2(960.0, 600.0), 19.5),
        ] {
            let cfg = Config {
                language: lang.clone(),
                ui_font: crate::config::FontChoice {
                    size,
                    ..Default::default()
                },
                ..Config::default()
            };
            let mut gui = Gui::with_config("sync_short_window", cfg, compare_folders(&roots));
            gui.wait_until("the compare", |g| !g.busy());
            // The larger font of some systems leaves no room for the button on the toolbar.
            if !gui.shows(tr("cmd.sync_folders")) {
                gui.click(tr("toolbar.more"));
            }
            gui.click(tr("cmd.sync_folders"));
            gui.wait_until("the plan", |g| {
                g.widgets
                    .iter()
                    .any(|w| w.enabled && w.label == tr("folder_sync.apply"))
            });
            gui.screen = screen;
            gui.settle();
            let window = Rect::from_min_size(Pos2::ZERO, screen);
            for label in ["folder_sync.apply", "folder_sync.export", "btn.close"] {
                let shown: Vec<Rect> = gui
                    .widgets
                    .iter()
                    .filter(|w| w.role == accesskit::Role::Button && w.label == tr(label))
                    .map(|w| w.rect)
                    .collect();
                assert!(
                    !shown.is_empty() && shown.iter().all(|r| window.contains_rect(*r)),
                    "{lang} {screen:?}: {label} at {shown:?}\n{}",
                    gui.describe()
                );
            }
        }
    }
}

#[test]
fn folders_are_synchronized_after_a_preview_and_a_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "new\n"),
            ("left/sub/b.txt", "b\n"),
            ("right/a.txt", "old\n"),
            ("right/extra.txt", "extra\n"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("folder_sync", compare_folders(&roots));
    gui.wait_until("the compare", |g| !g.busy());
    gui.click(tr("cmd.sync_folders"));
    gui.wait_until("the preview", |g| {
        g.shows_text(tr("folder_sync.preview_only"))
    });
    let summary = trf(
        "folder_sync.summary",
        &[
            ("dirs", "1".into()),
            ("copies", "1".into()),
            ("replaces", "1".into()),
            ("deletes", "1".into()),
            ("bytes", crate::core::report::fmt_size(Some(6))),
        ],
    );
    // the preview is shown while the files are still being read
    gui.wait_until("the plan summary", |g| g.shows(&summary));
    assert!(gui.shows_text("extra.txt"), "the deletion is not listed");
    // A filter is named by its words and count alone; its color dot is only painted.
    let copies = format!("{}  (1)", tr("folder_sync.action_copy"));
    assert!(gui.shows(&copies), "no filter named {copies:?}");
    assert_eq!(
        read(&roots[1].join("a.txt")),
        "old\n",
        "changed by the preview"
    );

    // The asynchronous plan changes the modal's size. Wait for it to finish centering
    // before taking the button's coordinates, otherwise the next frame can move it.
    assert!(gui.resting_rect(tr("folder_sync.apply")).is_some());
    gui.click(tr("folder_sync.apply"));
    let Content::Folder(v) = gui.app.tabs[0].content.view() else {
        panic!("not a folder compare");
    };
    let confirm = trf(
        "folder_sync.confirm",
        &[("n", "4".into()), ("root", v.display_roots[1].clone())],
    );
    assert!(gui.shows(&confirm), "the destination is not named");
    assert_eq!(
        read(&roots[1].join("a.txt")),
        "old\n",
        "changed before confirming"
    );
    gui.click(tr("folder_sync.apply_now"));
    let done = trf("folder_sync.done", &[("n", "4".into())]);
    gui.wait_until("the outcome", |g| g.shows(&done));
    // the dialog takes its new size on the next frame
    gui.frames(2);
    assert_eq!(read(&roots[1].join("a.txt")), "new\n");
    assert_eq!(read(&roots[1].join("sub/b.txt")), "b\n");
    assert!(!roots[1].join("extra.txt").exists());
    assert_eq!(read(&roots[0].join("a.txt")), "new\n");
    gui.click(tr("btn.close"));
    gui.wait_until("the compare again", |g| !g.busy());
    assert!(!gui.shows(&done));
}

/// A side that cannot be changed, as a RAR archive is, cannot be synchronized to: the
/// choices that would are out of reach, and the operations list as rows named in full.
#[test]
fn a_read_only_side_is_not_offered_as_the_destination() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    // A zip, which can be written back, beside a RAR, which cannot.
    let zip = d.join("left.zip");
    let mut zw = zip::ZipWriter::new(std::fs::File::create(&zip).unwrap());
    for (name, text) in [("keep.txt", "changed\n"), ("new.txt", "new\n")] {
        zw.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zw, text.as_bytes()).unwrap();
    }
    zw.finish().unwrap();
    let rar = d.join("right.rar");
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/rar/v5.rar");
    std::fs::copy(fixture, &rar).unwrap();
    let mut gui = Gui::start("folder_sync_read_only", compare_folders(&[zip, rar]));
    gui.wait_until("the compare", |g| !g.busy());
    gui.click(tr("cmd.sync_folders"));
    gui.wait_until("the preview", |g| {
        g.shows_text(tr("folder_sync.preview_only"))
    });
    for key in ["folder_sync.mirror_right", "folder_sync.update_right"] {
        assert!(!gui.widget(tr(key)).enabled, "{key} can be chosen");
    }
    for key in ["folder_sync.mirror_left", "folder_sync.update_left"] {
        assert!(gui.widget(tr(key)).enabled, "{key} cannot be chosen");
    }
    // Each operation is one row, named by what it does and to what.
    let delete = tr("folder_sync.action_delete");
    let rows = |g: &Gui| {
        let row = |w: &&Widget| w.label.contains("new.txt") && w.label.starts_with(delete);
        g.widgets.iter().filter(row).count()
    };
    // The folder list behind the dialog names the file too: the plan's row is waited for.
    gui.wait_until("the plan", |g| rows(g) > 0);
    assert_eq!(rows(&gui), 1, "the row is not named once, in full");
    // Choosing another direction keeps the dialog as it is, buttons and all, while the new
    // plan is worked out: it does not close up to a line and open again.
    gui.click(tr("folder_sync.update_left"));
    assert!(gui.shows(tr("folder_sync.apply")), "the preview went away");
    assert!(gui.shows(tr("folder_sync.export")), "the preview went away");
    gui.wait_until("the new plan", |g| {
        !g.shows_text(tr("folder_sync.planning"))
    });
    assert!(gui.shows(tr("folder_sync.apply")));
    // The new plan changes the dialog's height, and it recenters over the next frames. A click
    // taken before that lands beside Close and leaves the preview up.
    assert!(gui.resting_rect(tr("btn.close")).is_some());
    gui.click(tr("btn.close"));
    assert!(!gui.shows_text(tr("folder_sync.preview_only")));
}

#[test]
fn folder_merges_leave_alone_what_changed_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let roots = merge_folders(dir.path());
    let mut gui = Gui::start("folder_merge_stale", compare_folders(&roots));

    // An item gone since the compare stops the merge until compared again.
    std::fs::remove_file(roots[0].join("gone.txt")).unwrap();
    gui.menu(&[tr("menu.merge"), tr("cmd.folder_merge")]);
    let stale = trf(
        "msg.folder_merge_stale",
        &[("n", "1".into()), ("file", "gone.txt".into())],
    );
    let status = gui.app.tabs[0].status_line();
    assert!(status.contains(&stale), "{status}");
    // Menu bar also says Merge; the confirm dialog heading is the command without ellipsis.
    assert!(
        !gui.shows(tr("cmd.folder_merge").trim_end_matches(['.', '…'])),
        "a merge was offered"
    );

    // A file changed between the preview and Merge is named, and nothing is merged.
    gui.key(Modifiers::NONE, Key::F5);
    gui.click(tr("cmd.folder_merge"));
    let target = roots[1].join("changed.txt");
    std::fs::write(&target, "mine\n").unwrap();
    touch_later(&target, 5);
    gui.click(tr("btn.merge"));
    assert_eq!(read(&target), "mine\n");
    assert!(!roots[1].join("sub/added.txt").exists());
    assert!(roots[1].join("gone.txt").exists());
    let status = gui.app.tabs[0].status_line();
    assert!(
        status.contains(tr("status.error"))
            && status.contains("changed.txt")
            && status.contains(tr("msg.folder_merge_not_applied")),
        "{status}"
    );
}

#[test]
fn formatted_web_pages_step_on_to_the_next_file() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/one.html", "<p>one</p><p>left</p>"),
            ("right/one.html", "<p>one</p><p>right</p>"),
            ("left/two.html", "<p>two</p><p>left</p>"),
            ("right/two.html", "<p>two</p><p>right</p>"),
        ],
    );
    let mut cfg = config();
    cfg.web_mode = crate::core::web::WebMode::Html;
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("web_step_file", cfg, compare_folders(&roots));
    let shown = |gui: &mut Gui| {
        let start = Instant::now();
        loop {
            gui.frame();
            if let Content::Web(w) = &gui.app.tabs[gui.app.active].content {
                if w.formatted.is_some() {
                    return w.urls[0].path().to_string();
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(60),
                "the pages never loaded"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    gui.click("one.html");
    gui.key(Modifiers::NONE, Key::Enter);
    assert!(shown(&mut gui).ends_with("/one.html"));
    gui.key(ALT, Key::ArrowDown);
    gui.key(ALT, Key::ArrowDown);
    assert!(shown(&mut gui).ends_with("/two.html"));
    assert_eq!(gui.app.cfg.web_mode, crate::core::web::WebMode::Html);
}

/// A Word document and a spreadsheet, built as the real formats are, so that the window is
/// driven over files OxideMerge has to read for itself.
#[cfg(test)]
fn zipped_document(path: &Path, parts: &[(&str, String)]) {
    let file = std::fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options: zip::write::FileOptions<()> =
        zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    for (entry, text) in parts {
        zip.start_file(*entry, options).unwrap();
        std::io::Write::write_all(&mut zip, text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// Documents and spreadsheets are compared as the text in them, without another program, and
/// what is shown cannot be written back over the file it was read from.
#[test]
fn documents_and_spreadsheets_are_compared_as_their_text_and_stay_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let w = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
    let document = |second: &str| {
        (
            "word/document.xml",
            format!(
                "<w:document xmlns:w=\"{w}\"><w:body>\
                 <w:p><w:r><w:t>Shared opening line</w:t></w:r></w:p>\
                 <w:p><w:r><w:t>{second}</w:t></w:r></w:p>\
                 </w:body></w:document>"
            ),
        )
    };
    zipped_document(&d.join("left.docx"), &[document("the left wording")]);
    zipped_document(&d.join("right.docx"), &[document("the right wording")]);

    let mut gui = Gui::start(
        "extract_docx",
        compare(&[d.join("left.docx"), d.join("right.docx")]),
    );
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let v = gui.text_view();
    assert_eq!(
        v.panes[0].doc.text(),
        "Shared opening line\nthe left wording\n"
    );
    assert_eq!(
        v.panes[1].doc.text(),
        "Shared opening line\nthe right wording\n"
    );
    // Read from the file, not the file itself: it cannot be edited or saved over.
    assert!(v.panes.iter().all(|p| p.doc.read_only), "not read-only");
    assert!(
        v.panes[0]
            .doc
            .description
            .as_ref()
            .is_some_and(|t| t.contains(tr("label.extracted_document"))),
        "{:?}",
        v.panes[0].doc.description
    );
    assert_eq!(gui.app.tabs[0].title(), "left.docx ↔ right.docx");
    // One block differs, which is the point of reading the words rather than the bytes.
    assert_eq!(v.diff.significant_blocks(), 1, "{} rows", v.diff.rows.len());
}

#[test]
fn powerpoint_presentations_are_compared_as_their_text_and_stay_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let p = "http://schemas.openxmlformats.org/presentationml/2006/main";
    let a = "http://schemas.openxmlformats.org/drawingml/2006/main";
    let r = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
    let deck = |second: &str| -> Vec<(&str, String)> {
        vec![
            (
                "ppt/presentation.xml",
                format!(
                    r#"<p:presentation xmlns:p="{p}" xmlns:r="{r}"><p:sldIdLst>
                    <p:sldId id="256" r:id="rId1"/></p:sldIdLst></p:presentation>"#
                ),
            ),
            (
                "ppt/_rels/presentation.xml.rels",
                format!(
                    r#"<Relationships xmlns="{rels}">
                    <Relationship Id="rId1" Type="{r}/slide" Target="slides/slide1.xml"/>
                    </Relationships>"#
                ),
            ),
            (
                "ppt/slides/slide1.xml",
                format!(
                    r#"<p:sld xmlns:p="{p}" xmlns:a="{a}">
                    <p:cSld><p:spTree><p:sp><p:txBody>
                    <a:p><a:r><a:t>Shared</a:t></a:r></a:p>
                    <a:p><a:r><a:t>{second}</a:t></a:r></a:p>
                    </p:txBody></p:sp></p:spTree></p:cSld></p:sld>"#
                ),
            ),
        ]
    };
    zipped_document(&d.join("left.pptx"), &deck("left wording"));
    zipped_document(&d.join("right.pptx"), &deck("right wording"));

    let mut gui = Gui::start(
        "extract_pptx",
        compare(&[d.join("left.pptx"), d.join("right.pptx")]),
    );
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let v = gui.text_view();
    assert_eq!(v.panes[0].doc.text(), "Shared\nleft wording\n");
    assert_eq!(v.panes[1].doc.text(), "Shared\nright wording\n");
    assert!(v.panes.iter().all(|p| p.doc.read_only), "not read-only");
    assert!(
        v.panes[0]
            .doc
            .description
            .as_ref()
            .is_some_and(|t| t.contains(tr("label.extracted_presentation"))),
        "{:?}",
        v.panes[0].doc.description
    );
    assert_eq!(v.diff.significant_blocks(), 1, "{} rows", v.diff.rows.len());
}

#[test]
fn spreadsheets_are_compared_as_tables() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let ns = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    let rels = "http://schemas.openxmlformats.org/package/2006/relationships";
    let book = |amount: &str| {
        vec![
            (
                "xl/workbook.xml",
                format!(
                    "<workbook xmlns=\"{ns}\" xmlns:r=\"{rels}\"><sheets>\
                     <sheet name=\"Prices\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
                ),
            ),
            (
                "xl/_rels/workbook.xml.rels",
                format!(
                    "<Relationships xmlns=\"{rels}\">\
                     <Relationship Id=\"rId1\" Target=\"worksheets/sheet1.xml\"/></Relationships>"
                ),
            ),
            (
                "xl/sharedStrings.xml",
                format!(
                    "<sst xmlns=\"{ns}\"><si><t>item</t></si><si><t>price</t></si>\
                         <si><t>apple</t></si></sst>"
                ),
            ),
            (
                "xl/worksheets/sheet1.xml",
                format!(
                    "<worksheet xmlns=\"{ns}\"><sheetData>\
                     <row r=\"1\"><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"B1\" t=\"s\"><v>1</v></c></row>\
                     <row r=\"2\"><c r=\"A2\" t=\"s\"><v>2</v></c><c r=\"B2\"><v>{amount}</v></c></row>\
                     </sheetData></worksheet>"
                ),
            ),
        ]
    };
    for (name, amount) in [("left.xlsx", "10"), ("right.xlsx", "12")] {
        zipped_document(&d.join(name), &book(amount));
    }
    let mut gui = Gui::start(
        "extract_xlsx",
        compare(&[d.join("left.xlsx"), d.join("right.xlsx")]),
    );
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let v = gui.text_view();
    assert_eq!(v.panes[0].doc.text(), "item,price\napple,10\n");
    assert!(v.panes.iter().all(|p| p.doc.read_only));
    // A spreadsheet is read as records, so the compare opens as a table with its columns.
    assert_eq!(v.table_delim, Some(','), "not compared as a table");
}

/// A page of tables is far taller than the estimate a row starts with, so scrolling through it
/// measures rows and moves everything below them. The difference marks beside the pages must
/// stay where they are all the same.
#[test]
fn the_formatted_overview_does_not_move_while_the_pages_are_scrolled() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let table = |n: usize, last: &str| {
        let mut t = String::from("<table>\n");
        for r in 0..n {
            let cell = if r + 1 == n { last } else { "same" };
            t.push_str(&format!("<tr><td>row {r}</td><td>{cell}</td></tr>\n"));
        }
        t.push_str("</table>\n");
        t
    };
    let page = |last: &str| {
        let mut p = String::from("<!DOCTYPE html>\n<html><body>\n<p>first</p>\n");
        for _ in 0..6 {
            p.push_str(&table(20, "same"));
            p.push_str("<p>between the tables</p>\n");
        }
        p.push_str(&table(20, last));
        p.push_str("<p>last</p>\n</body></html>\n");
        p
    };
    write(
        d,
        &[
            ("left/tables.html", &page("left")),
            ("right/tables.html", &page("right")),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("formatted_overview", config(), compare_folders(&roots));
    gui.click("tables.html");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.wait_until(
        "the pages",
        |g| matches!(&g.app.tabs[g.app.active].content, Content::Web(w) if w.formatted.is_some()),
    );
    gui.frames(5);
    let c = crate::ui::theme::colors(false);
    let marks = |g: &Gui| {
        let Content::Web(w) = &g.app.tabs[g.app.active].content else {
            panic!("not a web compare");
        };
        let v = w.formatted.as_ref().expect("no formatted view");
        v.location_marks(&c)
            .iter()
            .map(|m| (m.start, m.len))
            .collect::<Vec<_>>()
    };
    let before = marks(&gui);
    assert!(!before.is_empty(), "no difference was marked");

    // Scroll to the end, which lays out and measures every table on the way.
    let middle = Pos2::new(SCREEN.x / 2.0, SCREEN.y / 2.0);
    for _ in 0..40 {
        gui.events.push(Event::PointerMoved(middle));
        gui.events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -400.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        gui.frames(2);
    }
    gui.frames(5);
    let Content::Web(w) = &gui.app.tabs[gui.app.active].content else {
        panic!("not a web compare");
    };
    let v = w.formatted.as_ref().unwrap();
    assert!(
        v.heights.iter().any(|&h| h > 200.0),
        "no table was measured, so nothing was proved: {:?}",
        &v.heights[..v.heights.len().min(8)]
    );
    assert_eq!(
        marks(&gui),
        before,
        "the overview moved as the pages scrolled"
    );
}

/// HTML is not one of the formats the Semantic and Tree views can read, so a compare of HTML
/// source must not offer them.
#[test]
fn html_source_does_not_offer_the_semantic_and_tree_views() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let page = |head: &str, cell: &str| {
        format!("{head}<html><body>\n<table><tr><td>{cell}</td></tr></table>\n</body></html>\n")
    };
    // A plain page, and one opening with an XML declaration, as an XHTML page does.
    let heads = [
        ("plain", "<!DOCTYPE html>\n"),
        (
            "xhtml",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE html>\n",
        ),
    ];
    for (name, head) in heads {
        write(
            d,
            &[
                (&format!("left/{name}.html"), &page(head, "left")),
                (&format!("right/{name}.html"), &page(head, "right")),
            ],
        );
    }
    let roots = [d.join("left"), d.join("right")];
    for (name, _) in heads {
        let mut gui = Gui::with_config("html_source_tabs", config(), compare_folders(&roots));
        gui.click(&format!("{name}.html"));
        gui.key(Modifiers::NONE, Key::Enter);
        gui.wait_until("the pages", |g| {
            matches!(&g.app.tabs[g.app.active].content, Content::Web(w) if w.formatted.is_some())
        });
        gui.click(tr("web.html"));
        gui.wait_until("the HTML source", |g| {
            matches!(&g.app.tabs[g.app.active].content,
                     Content::Web(w) if matches!(w.inner.as_deref(), Some(Content::Text(_))))
        });
        assert!(
            !gui.shows(tr("view.mode_semantic")),
            "{name}.html source offers the Semantic view"
        );
        assert!(
            !gui.shows(tr("view.mode_tree")),
            "{name}.html source offers the Tree view"
        );
        // The source itself is still there to compare as text.
        let Content::Web(w) = &gui.app.tabs[gui.app.active].content else {
            panic!("{name}.html is not a web compare");
        };
        let Some(Content::Text(v)) = w.inner.as_deref() else {
            panic!("{name}.html has no text compare");
        };
        assert!(
            v.panes[0].doc.text().contains("<td>left</td>"),
            "{name}.html lost its source"
        );
    }
}

#[test]
fn the_docked_file_compare_steps_through_differences_and_on_to_other_files() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "1\nx\n3\n4\n5\n6\n7\n8\ny\n10\n"),
            ("right/a.txt", "1\nX\n3\n4\n5\n6\n7\n8\nY\n10\n"),
            ("left/b.txt", "same\n"),
            ("right/b.txt", "same\n"),
            ("left/c.txt", "one\n"),
            ("right/c.txt", "two\n"),
        ],
    );
    let cfg = Config {
        folder_file_pane: true,
        ..config()
    };
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("dock_steps", cfg, compare_folders(&roots));
    let docked = |gui: &mut Gui, rel: &str| {
        let start = Instant::now();
        loop {
            gui.frame();
            if let Content::Folder(f) = &gui.app.tabs[0].content {
                if let Some((shown, pos)) = f.docked().filter(|(shown, _)| shown == rel) {
                    assert_eq!(shown, rel);
                    return pos;
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "{rel} was never docked"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    gui.click("a.txt");
    assert_eq!(docked(&mut gui, "a.txt"), Some(0));
    gui.key(ALT, Key::ArrowDown);
    assert_eq!(docked(&mut gui, "a.txt"), Some(1));
    gui.frames(2);
    assert!(gui.shows_text("File 1 / 2 · Difference 2 / 2"));
    // Past the last difference, the identical b.txt is skipped.
    gui.key(ALT, Key::ArrowDown);
    assert_eq!(docked(&mut gui, "c.txt"), Some(0));
    gui.key(ALT, Key::ArrowDown);
    assert!(
        gui.toasts()
            .contains(&(false, tr("msg.no_next_file").to_string())),
        "{:?}",
        gui.toasts()
    );
    gui.key(ALT, Key::ArrowUp);
    assert_eq!(docked(&mut gui, "a.txt"), Some(1));

    // The docked compare's own buttons step on to the next file too.
    gui.click_a(accesskit::Role::Button, tr("cmd.next_diff"));
    assert_eq!(docked(&mut gui, "c.txt"), Some(0));
    gui.click_a(accesskit::Role::Button, tr("cmd.prev_diff"));
    assert_eq!(docked(&mut gui, "a.txt"), Some(1));
    gui.click_a(accesskit::Role::Button, tr("cmd.prev_diff"));
    assert_eq!(docked(&mut gui, "a.txt"), Some(0));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());

    // All differences opens at the file and difference shown, and the folder compare follows
    // the file it moves to.
    gui.key(ALT, Key::ArrowDown);
    assert_eq!(docked(&mut gui, "a.txt"), Some(1));
    gui.app.run(Cmd::AllDiffs, &gui.ctx);
    let diffs_status = |gui: &Gui| match &gui.app.tabs[1].content {
        Content::Diffs(v) => v.status_line(),
        _ => String::new(),
    };
    let start = Instant::now();
    while !diffs_status(&gui).starts_with("File 1 / 2 · Difference 2 / 2  |  2 file(s)") {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "{}",
            diffs_status(&gui)
        );
        std::thread::sleep(Duration::from_millis(5));
        gui.frame();
    }
    gui.app.run(Cmd::NextDiff, &gui.ctx);
    gui.frames(2);
    assert!(gui.shows_text("File 2 / 2 · Difference 1 / 1"));
    gui.app.active = 0;
    assert_eq!(docked(&mut gui, "c.txt"), Some(0));

    // A file opened in its own tab tells where it is among the files too.
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert!(gui.shows_text("File 2 / 2 · Difference 1 / 1"));
}

#[test]
fn next_conflict_in_a_tab_opened_from_a_folder_goes_on_to_files_with_open_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let far = |v: [&str; 2]| v.join(&format!("\n{}", "same\n".repeat(12))) + "\n";
    let files = [
        (
            "a.txt",
            [far(["L1", "L2"]), far(["1", "2"]), far(["R1", "R2"])],
        ),
        (
            "b.txt",
            [far(["L1", "2"]), far(["1", "2"]), far(["1", "R2"])],
        ),
        ("c.txt", ["L\n".into(), "m\n".into(), "m\n".into()]),
        ("d.txt", ["L\n".into(), "m\n".into(), "R\n".into()]),
    ];
    let sides = ["left", "middle", "right"];
    for (name, texts) in &files {
        for (side, text) in sides.iter().zip(texts) {
            write(d, &[(&format!("{side}/{name}"), text.as_str())]);
        }
    }
    let roots: Vec<PathBuf> = sides.iter().map(|s| d.join(s)).collect();
    let mut gui = Gui::start("tab_conflicts", compare_folders(&roots));
    let shown = |gui: &Gui| {
        let v = gui.text_view();
        let name = v.titles()[0]
            .rsplit(['/', '\\'])
            .next()
            .unwrap()
            .to_string();
        (name, v.diff_position())
    };

    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert_eq!(shown(&gui).0, "a.txt");
    // Through the two conflicts of a.txt, then on.
    for _ in 0..3 {
        if shown(&gui).0 != "a.txt" {
            break;
        }
        gui.key(ALT, Key::PageDown);
        gui.frames(2);
    }
    // b.txt merges cleanly, so the conflict of d.txt is next, a frame later.
    assert_eq!(shown(&gui), ("d.txt".into(), (Some(0), 1)));
    let passed = trf("msg.file_switched", &[("file", "b.txt".into())]);
    assert!(!gui.toasts().iter().any(|(_, t)| *t == passed));
    gui.key(ALT, Key::PageDown);
    gui.frames(2);
    assert!(gui
        .toasts()
        .contains(&(false, tr("msg.no_next_conflict_file").to_string())));
    gui.key(ALT, Key::PageUp);
    gui.frames(2);
    assert_eq!(shown(&gui), ("a.txt".into(), (Some(1), 2)));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// *Save* in the tab that compares two archives writes what was copied in its list, from the menu
/// and with the key, also into an archive slow to write, which another thread does.
#[test]
fn save_writes_the_archives_of_the_tab_that_compares_them() {
    let dir = tempfile::tempdir().unwrap();
    let pack = |name: &str, content: &str| {
        let folder = dir.path().join(format!("{name}-{}", content.trim()));
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), content).unwrap();
        let mut tar = tar::Builder::new(Vec::new());
        tar.append_dir_all(".", &folder).unwrap();
        let tar = tar.into_inner().unwrap();
        let path = dir.path().join(format!("{}-{name}", content.trim()));
        let bytes = if name.ends_with(".xz") {
            let mut xz = Vec::new();
            lzma_rs::xz_compress(&mut tar.as_slice(), &mut xz).unwrap();
            xz
        } else {
            tar
        };
        std::fs::write(&path, bytes).unwrap();
        path
    };
    let can_save = |gui: &Gui| gui.app.menus().enabled(Cmd::Save);
    for (name, by_key) in [("a.tar", false), ("b.tar", true), ("c.tar.xz", true)] {
        let files = [pack(name, "left\n"), pack(name, "right\n")];
        let before = files.each_ref().map(|p| std::fs::read(p).unwrap());
        let mut gui = Gui::start("archive_tab_save", compare(&files));
        gui.settle();
        assert!(!can_save(&gui), "{name}: nothing to save yet");
        gui.click("a.txt");
        press(&mut gui, Cmd::CopyRight);
        gui.settle();
        gui.click(tr("btn.copy"));
        gui.settle();
        assert!(gui.app.tabs[0].is_modified(), "{name}: {}", gui.describe());
        assert_eq!(std::fs::read(&files[1]).unwrap(), before[1], "{name}");
        assert!(can_save(&gui), "{name}");
        if by_key {
            press(&mut gui, Cmd::Save);
        } else {
            gui.menu(&[tr("menu.file"), tr(Cmd::Save.label())]);
        }
        gui.settle();
        let after = archive::extract_to_temp(&files[1]).unwrap();
        assert_eq!(read(&after.path().join("a.txt")), "left\n", "{name}");
        assert_eq!(std::fs::read(&files[0]).unwrap(), before[0], "{name}");
        assert!(!gui.app.tabs[0].is_modified(), "{name}");
        assert!(!can_save(&gui), "{name}: all is saved");
        assert!(gui.errors().is_empty(), "{name}: {:?}", gui.errors());
    }
}

/// A plain folder is written as it is changed, so its tab never has anything to save.
#[test]
fn save_is_off_in_the_tab_of_two_plain_folders() {
    let dir = tempfile::tempdir().unwrap();
    let sides = ["left", "right"].map(|side| {
        let folder = dir.path().join(side);
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), side).unwrap();
        folder
    });
    let mut gui = Gui::start("folder_tab_save", compare(&sides));
    gui.settle();
    gui.click("a.txt");
    press(&mut gui, Cmd::CopyRight);
    gui.settle();
    gui.click(tr("btn.copy"));
    gui.settle();
    assert_eq!(read(&sides[1].join("a.txt")), "left");
    assert!(!gui.app.menus().enabled(Cmd::Save));
}

#[test]
fn saving_a_file_opened_from_an_archive_compare_repacks_the_archive_right_away() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let make_zip = |path: &Path, content: &str| {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zw.start_file("a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zw, content.as_bytes()).unwrap();
        zw.finish().unwrap();
    };
    let left_zip = d.join("left.zip");
    let right_zip = d.join("right.zip");
    make_zip(&left_zip, "left\n");
    make_zip(&right_zip, "right\n");

    let mut gui = Gui::start(
        "archive_save_repacks",
        compare(&[left_zip.clone(), right_zip.clone()]),
    );
    gui.settle();
    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert_eq!(
        gui.text_view().titles()[0].rsplit(['/', '\\']).next(),
        Some("a.txt")
    );

    // Make the right pane match the left, then save only this file tab — never the folder
    // tab itself. Saving the file alone must still repack `right.zip` right away, not only
    // once the folder tab is saved separately (see `App::save_origin_folder_archive`).
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.settle();

    let repacked = archive::extract_to_temp(&right_zip).unwrap();
    assert_eq!(read(&repacked.path().join("a.txt")), "left\n");
    // The left archive was not touched by this edit.
    let left_after = archive::extract_to_temp(&left_zip).unwrap();
    assert_eq!(read(&left_after.path().join("a.txt")), "left\n");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// An encrypted archive asks for its password, again when it was wrong, opens with the right
/// one, and is written back still encrypted.
#[test]
fn a_password_protected_archive_asks_for_its_password_and_saves_encrypted() {
    use zip::{write::SimpleFileOptions, AesMode};
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let make_zip = |path: &Path, content: &str, o: SimpleFileOptions| {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zw.start_file("a.txt", o).unwrap();
        std::io::Write::write_all(&mut zw, content.as_bytes()).unwrap();
        zw.finish().unwrap();
    };
    let left_zip = d.join("left.zip");
    let right_zip = d.join("right.zip");
    make_zip(&left_zip, "left\n", SimpleFileOptions::default());
    let locked = SimpleFileOptions::default().with_aes_encryption(AesMode::Aes256, "sesame");
    make_zip(&right_zip, "right\n", locked);

    let mut gui = Gui::start(
        "archive_password",
        compare(&[left_zip.clone(), right_zip.clone()]),
    );
    let file = || ("file", right_zip.display().to_string());
    assert!(gui.shows(tr("label.archive_password_title")));
    assert!(gui.shows_text(&trf("msg.archive_password_needed", &[file()])));
    assert!(!gui.widget(tr("btn.ok")).enabled);
    gui.type_text("open");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.settle();
    assert!(gui.shows_text(&trf("msg.archive_password_wrong", &[file()])));
    gui.type_text("sesame");
    gui.click(tr("btn.ok"));
    gui.settle();
    assert!(!gui.shows(tr("label.archive_password_title")));

    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());

    let mut ar = zip::ZipArchive::new(std::fs::File::open(&right_zip).unwrap()).unwrap();
    assert!(ar.by_index_raw(0).unwrap().encrypted());
    let mut text = String::new();
    std::io::Read::read_to_string(&mut ar.by_index_decrypt(0, b"sesame").unwrap(), &mut text)
        .unwrap();
    assert_eq!(text, "left\n");
}

#[test]
fn saving_a_file_still_repacks_its_archive_after_the_folder_tab_closed() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let make_zip = |path: &Path, content: &str| {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zw.start_file("a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zw, content.as_bytes()).unwrap();
        zw.finish().unwrap();
    };
    let left_zip = d.join("left.zip");
    let right_zip = d.join("right.zip");
    make_zip(&left_zip, "left\n");
    make_zip(&right_zip, "right\n");

    let mut gui = Gui::start(
        "archive_save_after_folder_closed",
        compare(&[left_zip.clone(), right_zip.clone()]),
    );
    gui.settle();
    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert_eq!(
        gui.text_view().titles()[0].rsplit(['/', '\\']).next(),
        Some("a.txt")
    );
    assert_eq!(gui.app.tabs.len(), 2);

    // Close the folder tab the file was opened from, keeping only the file tab open.
    gui.app.close_tab(0, true);
    assert_eq!(gui.app.tabs.len(), 1);
    assert!(matches!(gui.app.tabs[0].content, Content::Text(_)));

    // Saving the file must still repack `right.zip`: there is no folder tab left to ask,
    // so this relies on the root and archive path `Origin` recorded when it was opened.
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.settle();

    let repacked = archive::extract_to_temp(&right_zip).unwrap();
    assert_eq!(read(&repacked.path().join("a.txt")), "left\n");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn opening_the_same_folder_file_again_jumps_to_its_tab() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "left a\n"),
            ("right/a.txt", "right a\n"),
            ("left/b.txt", "left b\n"),
            ("right/b.txt", "right b\n"),
        ],
    );
    let mut gui = Gui::start(
        "folder_reopen_jumps",
        compare(&[d.join("left"), d.join("right")]),
    );
    gui.settle();
    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert_eq!(gui.app.tabs.len(), 2);
    let file_id = gui.app.tabs[1].id;

    gui.app.active = 0;
    gui.frame();
    gui.click("b.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert_eq!(gui.app.tabs.len(), 3);

    gui.app.active = 0;
    gui.frame();
    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert_eq!(gui.app.tabs.len(), 3, "reopening must not add another tab");
    assert_eq!(gui.app.active, 1);
    assert_eq!(gui.app.tabs[gui.app.active].id, file_id);
}

#[test]
fn saving_a_file_from_a_tar_xz_writes_it_back_on_another_thread() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let make_txz = |path: &Path, content: &str| {
        let mut tar = tar::Builder::new(Vec::new());
        let mut h = tar::Header::new_gnu();
        h.set_size(content.len() as u64);
        h.set_mode(0o644);
        tar.append_data(&mut h, "a.txt", content.as_bytes())
            .unwrap();
        let mut xz = Vec::new();
        lzma_rs::xz_compress(&mut tar.into_inner().unwrap().as_slice(), &mut xz).unwrap();
        std::fs::write(path, xz).unwrap();
    };
    let left = d.join("left.tar.xz");
    let right = d.join("right.tar.xz");
    make_txz(&left, "left\n");
    make_txz(&right, "right\n");

    let mut gui = Gui::start("archive_save_slow", compare(&[left.clone(), right.clone()]));
    gui.settle();
    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.app.run(Cmd::Save, &gui.ctx);
    // Left to another thread, the folder tab still has it to write meanwhile.
    assert!(gui.app.repack.is_some());
    assert!(gui.app.tabs[0].is_modified());
    gui.settle();

    assert!(gui.app.repack.is_none());
    assert!(!gui.app.tabs[0].is_modified());
    let repacked = archive::extract_to_temp(&right).unwrap();
    assert_eq!(read(&repacked.path().join("a.txt")), "left\n");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn save_all_with_several_files_from_the_same_archive_repacks_it_once_with_every_edit() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let make_zip = |path: &Path, files: &[(&str, &str)]| {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (name, content) in files {
            zw.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            std::io::Write::write_all(&mut zw, content.as_bytes()).unwrap();
        }
        zw.finish().unwrap();
    };
    let left_zip = d.join("left.zip");
    let right_zip = d.join("right.zip");
    make_zip(&left_zip, &[("a.txt", "left a\n"), ("b.txt", "left b\n")]);
    make_zip(
        &right_zip,
        &[("a.txt", "right a\n"), ("b.txt", "right b\n")],
    );

    let mut gui = Gui::start(
        "archive_save_all_once",
        compare(&[left_zip.clone(), right_zip.clone()]),
    );
    gui.settle();

    // Open both files from the same folder compare (so both tabs share one `Origin::folder`
    // and one archive side each), make each tab's right pane match its left, then save both
    // at once with `SaveAll` rather than one at a time. This exercises the dedup in
    // `App::save_origin_folder_archives`: the archive must be repacked with both edits, not
    // only the one from whichever tab happened to run last.
    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    gui.app.run(Cmd::CopyRight, &gui.ctx);

    // Back to the folder tab to open the second file (clicking a row only works on the
    // currently active tab's own widgets).
    gui.app.active = 0;
    gui.frame();
    gui.click("b.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    gui.app.run(Cmd::CopyRight, &gui.ctx);

    assert_eq!(gui.app.tabs.len(), 3);
    gui.app.run(Cmd::SaveAll, &gui.ctx);
    gui.settle();

    let repacked = archive::extract_to_temp(&right_zip).unwrap();
    assert_eq!(read(&repacked.path().join("a.txt")), "left a\n");
    assert_eq!(read(&repacked.path().join("b.txt")), "left b\n");
    let left_after = archive::extract_to_temp(&left_zip).unwrap();
    assert_eq!(read(&left_after.path().join("a.txt")), "left a\n");
    assert_eq!(read(&left_after.path().join("b.txt")), "left b\n");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn a_workspace_saves_the_open_tabs_by_name_and_reopens_them_later() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let mut gui = Gui::start(
        "workspace_save_and_open",
        compare(&[d.join("a.txt"), d.join("a.txt")]),
    );
    gui.settle();
    gui.app.open(OpenRequest {
        paths: vec![d.join("b.txt"), d.join("b.txt")],
        ..Default::default()
    });
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 2);

    // Save the two open tabs as a named workspace, through the dialog.
    gui.app.run(Cmd::SaveWorkspace, &gui.ctx);
    gui.frames(2);
    gui.app.workspace_save_dlg.as_mut().unwrap().0 = "QA pass".to_string();
    gui.frame();
    gui.click(tr("btn.save"));
    assert!(gui.app.workspace_save_dlg.is_none());
    assert_eq!(gui.app.cfg.workspaces.len(), 1);
    assert_eq!(gui.app.cfg.workspaces[0].name, "QA pass");
    assert_eq!(gui.app.cfg.workspaces[0].tabs.len(), 2);

    // Close everything, then reopen the workspace by name: both tabs come back.
    gui.app.run(Cmd::CloseAllTabs, &gui.ctx);
    assert!(gui.app.tabs.is_empty());
    gui.app.run(Cmd::OpenWorkspace(0), &gui.ctx);
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 2);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());

    // Saving again under the same name, in any case, says so and replaces it once Replace is
    // clicked, rather than adding a second entry.
    gui.app.run(Cmd::SaveWorkspace, &gui.ctx);
    gui.frames(2);
    gui.app.workspace_save_dlg.as_mut().unwrap().0 = "qa PASS".to_string();
    // The message that appears grows the dialog, which centers itself again a frame later.
    gui.frames(2);
    assert!(gui.shows(&trf("msg.workspace_exists", &[("name", "QA pass".into())])));
    gui.click(tr("btn.replace"));
    assert_eq!(gui.app.cfg.workspaces.len(), 1);
    assert_eq!(gui.app.cfg.workspaces[0].name, "qa PASS");

    // Trash in Manage workspaces deletes; the card open hit must not steal that click.
    gui.app.run(Cmd::ManageWorkspaces, &gui.ctx);
    gui.frames(2);
    assert!(gui.app.manage_workspaces);
    gui.click(tr("cmd.delete"));
    assert!(gui.app.cfg.workspaces.is_empty());
    assert!(gui.app.manage_workspaces);
    gui.frames(3);
    gui.click(tr("cmd.undo"));
    assert_eq!(gui.app.cfg.workspaces.len(), 1);
    gui.app.manage_workspaces = false;

    // A tab whose file is gone is not reopened as a compare with an empty side, and is
    // counted in a message.
    std::fs::remove_file(d.join("b.txt")).unwrap();
    gui.app.run(Cmd::CloseAllTabs, &gui.ctx);
    gui.app.run(Cmd::OpenWorkspace(0), &gui.ctx);
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 1);
    let want = trf(
        "msg.workspace_not_reopened",
        &[("n", "1".into()), ("total", "2".into())],
    );
    assert!(gui.errors().contains(&want), "{:?}", gui.errors());
}

#[test]
fn a_workspace_leaves_out_temporary_copies_and_is_not_saved_empty() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let zip_path = d.join("a.zip");
    {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(&zip_path).unwrap());
        zw.start_file("in.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zw, b"x\n").unwrap();
        zw.finish().unwrap();
    }
    let mut gui = Gui::start(
        "workspace_temporary_copies",
        compare(&[zip_path.clone(), zip_path.clone()]),
    );
    gui.settle();
    // A file tab opened from inside the extracted archive.
    let inner = match &gui.app.tabs[0].content {
        Content::Folder(v) => v.roots[0].join("in.txt"),
        _ => panic!("not a folder compare"),
    };
    gui.app.open(OpenRequest {
        paths: vec![inner.clone(), inner],
        ..Default::default()
    });
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 2);
    let saved = gui.app.session_tabs();
    assert_eq!(saved.len(), 1, "{saved:?}");
    assert_eq!(saved[0].paths[0], zip_path.display().to_string());

    // With nothing open that can be saved, the dialog says so and nothing is saved.
    gui.app.run(Cmd::CloseAllTabs, &gui.ctx);
    gui.app.run(Cmd::SaveWorkspace, &gui.ctx);
    gui.frames(2);
    gui.app.workspace_save_dlg.as_mut().unwrap().0 = "Empty".to_string();
    gui.frame();
    assert!(gui.shows(tr("msg.workspace_nothing")));
    gui.app.workspace_save_dlg = None;
    gui.app.save_workspace("Empty".into(), &gui.ctx);
    assert!(gui.app.cfg.workspaces.is_empty());
    assert!(gui
        .errors()
        .contains(&tr("msg.workspace_nothing").to_string()));
}

/// *View → Focus on differences* hides the tabs and the location pane; Escape brings back what
/// was shown, and only then closes the tab.
#[test]
fn focus_on_differences_hides_the_tabs_until_escape() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\n2\n")]);
    let mut gui = Gui::start("focus", compare(&[d.join("a.txt"), d.join("b.txt")]));
    let tab = "Close — a.txt ↔ b.txt";
    let shown = |gui: &Gui| (gui.shows(tab), gui.app.cfg.show_location_pane);
    assert_eq!(shown(&gui), (true, true), "{}", gui.describe());
    gui.key(ALT, Key::F);
    assert_eq!(shown(&gui), (false, false), "{}", gui.describe());
    gui.key(Modifiers::NONE, Key::Escape);
    assert_eq!(shown(&gui), (true, true), "{}", gui.describe());
    assert_eq!(gui.app.tabs.len(), 1);
}

#[test]
fn compare_clipboard_opens_the_clipboard_text_on_the_left_and_a_blank_right_side() {
    set_test_clipboard(Ok("one\ntwo\n"));
    let mut gui = Gui::start("compare_clipboard", None);
    gui.app.run(Cmd::CompareClipboard, &gui.ctx);
    gui.settle();

    let Content::Text(v) = &gui.app.tabs[0].content else {
        panic!("Expected a text compare");
    };
    assert_eq!(
        v.panes[0].doc.lines,
        vec!["one".to_string(), "two".to_string()]
    );
    assert_eq!(v.panes[1].doc.lines, vec![String::new()]);
    assert!(!v.panes[0].doc.modified && !v.panes[1].doc.modified);
    assert_eq!(v.panes[0].doc.path, None);
    assert!(gui.shows_text(tr("label.clipboard")));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());

    // The blank right side has the keys, so Ctrl+V right away pastes the second text there
    // (not a second copy of the clipboard into the left side), and the two are compared.
    let Content::Text(v) = &gui.app.tabs[0].content else {
        panic!("Expected a text compare");
    };
    assert_eq!(v.active_pane, 1);
    // The blank side says what to do, to screen readers too.
    let hint = trf("text.paste_here", &[("key", widgets::key_text("Ctrl+V"))]);
    assert!(gui.shows_text(&hint), "{hint:?} is not shown");
    gui.events.push(Event::Paste("one\nTWO\n".into()));
    gui.frames(2);
    let Content::Text(v) = &gui.app.tabs[0].content else {
        panic!("Expected a text compare");
    };
    assert_eq!(
        v.panes[0].doc.lines,
        vec!["one".to_string(), "two".to_string()]
    );
    assert_eq!(
        v.panes[1].doc.lines,
        vec!["one".to_string(), "TWO".to_string()]
    );
    assert_eq!(v.diff.blocks.len(), 1);
}

#[test]
fn compare_clipboard_reports_an_empty_clipboard_instead_of_opening_a_tab() {
    set_test_clipboard(Err("nope"));
    let mut gui = Gui::start("compare_clipboard_empty", None);
    gui.app.run(Cmd::CompareClipboard, &gui.ctx);
    gui.frames(2);

    assert!(gui.app.tabs.is_empty());
    assert!(gui.errors().iter().any(|e| e.contains("nope")));

    // Text that is there but empty is said to be empty, the same as no text at all.
    set_test_clipboard(Ok(""));
    gui.app.run(Cmd::CompareClipboard, &gui.ctx);
    gui.frames(2);
    assert!(gui.app.tabs.is_empty());
    assert!(gui
        .errors()
        .contains(&tr("msg.clipboard_empty").to_string()));
}

#[test]
fn compare_over_sftp_fetches_both_sides_edits_one_and_saves_it_back_to_the_server() {
    remote::fake::install(
        remote::fake::Server::new()
            .file("/srv/left.txt", "one\ntwo\n")
            .file("/srv/right.txt", "one\nTWO\n"),
    );
    let mut gui = Gui::start("compare_over_sftp", None);

    // File → Compare over SFTP opens the Open dialog and a connection dialog for its left side.
    gui.app.run(Cmd::OpenRemote, &gui.ctx);
    assert!(gui.app.open_dlg.is_some());
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/srv/left.txt".to_string();
    }
    gui.frame();
    gui.click(tr("btn.connect"));
    assert!(gui.app.remote_dlg.is_none());
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let left_staged = gui.app.open_dlg.as_ref().unwrap().paths[0].clone();
    assert!(!left_staged.is_empty());
    assert!(!gui.app.open_dlg.as_ref().unwrap().read_only[0]);

    // A second connection, straight on the dialog (as the per-side "Browse a server over
    // SFTP" button would start it), fills in the right side the same way. (Side 2, not 1:
    // slot 1 is the hidden middle path of a 3-way compare, which this dialog is not.)
    gui.app.start_remote_connect(RemoteTarget::Open(2));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/srv/right.txt".to_string();
    }
    gui.frame();
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());

    gui.click(tr("btn.compare"));
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 1);
    let Content::Text(v) = &gui.app.tabs[0].content else {
        panic!("Expected a text compare");
    };
    assert_eq!(v.panes[0].doc.lines, vec!["one", "two"]);
    assert_eq!(v.panes[1].doc.lines, vec!["one", "TWO"]);
    assert!(!v.panes[0].doc.read_only);

    // Editing the left (remote) side and saving uploads it back to the server, over a fresh
    // connection, leaving the unchanged right side alone.
    assert_eq!(remote::fake::upload_count("/srv/left.txt"), 0);
    text_view_mut(&mut gui).place_caret(0, (1, 3), false);
    gui.events.push(Event::Text("-edited".into()));
    gui.frames(2);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.frame();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(remote::fake::upload_count("/srv/left.txt"), 1);
    let uploaded = remote::fake::uploaded("/srv/left.txt").unwrap();
    assert_eq!(String::from_utf8(uploaded).unwrap(), "one\ntwo-edited\n");
    assert_eq!(remote::fake::upload_count("/srv/right.txt"), 0);

    remote::fake::uninstall();
}

/// Fetches `remote_path` from the fake server into the start page's side `side`.
fn fetch_to_start_page(gui: &mut Gui, side: usize, remote_path: &str) {
    fetch_to_start_page_with_listing(gui, side, remote_path, true);
}

fn fetch_to_start_page_with_listing(
    gui: &mut Gui,
    side: usize,
    remote_path: &str,
    list_folder: bool,
) {
    gui.app.start_remote_connect(RemoteTarget::Start(side));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = remote_path.to_string();
        d.list_folder = list_folder;
    }
    gui.frame();
    gui.click(tr("btn.connect"));
    gui.settle();
}

/// Compares the remote file `/srv/a.txt` with a local one, from the start page.
fn compare_remote_with_local(gui: &mut Gui, local: &Path) {
    fetch_to_start_page(gui, 0, "/srv/a.txt");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    gui.app.start_paths[2] = local.display().to_string();
    gui.frame();
    gui.click(tr("btn.compare"));
    assert_eq!(gui.app.tabs.len(), 1);
}

#[test]
fn an_unknown_server_asks_to_trust_its_fingerprint_before_fetching() {
    remote::fake::install(
        remote::fake::Server::new()
            .file("/srv/a.txt", "a")
            .unknown_host(),
    );
    let mut gui = Gui::start("sftp_unknown_host", None);
    fetch_to_start_page(&mut gui, 0, "/srv/a.txt");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(gui.app.start_paths[0].is_empty(), "nothing fetched yet");
    assert!(gui.app.host_prompt.is_some());
    gui.frame();
    assert!(gui.shows_text("SHA256:fake"));

    gui.click(tr("btn.trust_connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(gui.app.host_prompt.is_none());
    assert!(Path::new(&gui.app.start_paths[0]).is_file());
    remote::fake::uninstall();
}

#[test]
fn a_file_changed_on_the_server_is_not_overwritten_and_its_tab_stays_unsaved() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "one\n")]);
    remote::fake::install(remote::fake::Server::new().file("/srv/a.txt", "one\n"));
    let mut gui = Gui::start("sftp_conflict", None);
    compare_remote_with_local(&mut gui, &dir.path().join("b.txt"));

    remote::fake::change("/srv/a.txt", "theirs\n");
    text_view_mut(&mut gui).place_caret(0, (0, 3), false);
    gui.events.push(Event::Text("-mine".into()));
    gui.frames(2);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.frames(2);
    assert_eq!(remote::fake::upload_count("/srv/a.txt"), 0);
    assert!(
        gui.errors().iter().any(|e| e.contains("/srv/a.txt")),
        "{:?}",
        gui.errors()
    );
    assert!(
        gui.app.tabs[0].is_modified(),
        "the edit is not on the server"
    );
    remote::fake::uninstall();
}

#[test]
fn a_remote_file_written_half_way_is_finished_by_saving_again() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "one\n")]);
    remote::fake::install(
        remote::fake::Server::new()
            .file("/srv/a.txt", "one\n")
            .partly_fails("/srv/a.txt"),
    );
    let mut gui = Gui::start("sftp_partly_written", None);
    compare_remote_with_local(&mut gui, &dir.path().join("b.txt"));

    text_view_mut(&mut gui).place_caret(0, (0, 3), false);
    gui.events.push(Event::Text("-mine".into()));
    gui.frames(2);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.frames(3);
    let partly = trf(
        "msg.remote_partly_written",
        &[("path", "/srv/a.txt".into())],
    );
    assert!(
        gui.errors().iter().any(|e| e.contains(&partly)),
        "{:?}",
        gui.errors()
    );
    assert_eq!(
        remote::fake::entry("/srv/a.txt"),
        Some(Some(b"one-".to_vec()))
    );
    assert!(gui.app.tabs[0].is_modified());

    gui.app.run(Cmd::Save, &gui.ctx);
    gui.frames(3);
    assert_eq!(
        remote::fake::entry("/srv/a.txt"),
        Some(Some(b"one-mine\n".to_vec()))
    );
    assert!(!gui.app.tabs[0].is_modified());
    remote::fake::uninstall();
}

#[test]
fn reload_from_server_replaces_the_unsaved_edits_of_a_remote_file_only() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "one\n")]);
    remote::fake::install(remote::fake::Server::new().file("/srv/a.txt", "one\n"));
    let mut gui = Gui::start("sftp_reload_text", None);
    compare_remote_with_local(&mut gui, &dir.path().join("b.txt"));

    for pane in [0, 1] {
        text_view_mut(&mut gui).place_caret(pane, (0, 3), false);
        gui.events.push(Event::Text("-mine".into()));
        gui.frames(2);
    }
    remote::fake::change("/srv/a.txt", "theirs\n");
    gui.app.run(Cmd::ReloadRemote, &gui.ctx);
    gui.frames(2);
    assert!(gui.shows(tr("msg.reload_remote_discards")));
    gui.click(tr("btn.reload_remote"));
    gui.frames(3);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let v = text_view_mut(&mut gui);
    assert_eq!(v.panes[0].doc.lines, vec!["theirs"]);
    assert!(!v.panes[0].doc.modified);
    assert_eq!(v.panes[1].doc.lines, vec!["one-mine"], "not the server's");
    assert!(v.panes[1].doc.modified);
    remote::fake::uninstall();
}

/// A save made while an upload of the same file is still under way waits for it, then
/// expects the server's file as that upload left it, not as it was fetched.
#[test]
fn saving_a_remote_tab_again_while_it_uploads_is_not_taken_for_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "one\n")]);
    remote::fake::install(remote::fake::Server::new().file("/srv/a.txt", "one\n"));
    let mut gui = Gui::start("sftp_save_twice", None);
    compare_remote_with_local(&mut gui, &dir.path().join("b.txt"));

    text_view_mut(&mut gui).place_caret(0, (0, 3), false);
    gui.events.push(Event::Text("-mine".into()));
    gui.frames(2);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.frames(3);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(remote::fake::upload_count("/srv/a.txt"), 2);
    assert!(!gui.app.tabs[0].is_modified());
    remote::fake::uninstall();
}

/// A side that was saved is uploaded even when the other side could not be saved.
#[cfg(unix)]
#[test]
fn a_remote_side_saved_is_uploaded_though_the_other_side_failed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "one\n")]);
    remote::fake::install(remote::fake::Server::new().file("/srv/a.txt", "one\n"));
    let mut gui = Gui::start("sftp_partial_save", None);
    let local = dir.path().join("b.txt");
    compare_remote_with_local(&mut gui, &local);

    for pane in [0, 1] {
        text_view_mut(&mut gui).place_caret(pane, (0, 3), false);
        gui.events.push(Event::Text("-edited".into()));
        gui.frames(2);
    }
    std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o444)).unwrap();
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.frames(3);
    std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        gui.errors().iter().any(|e| e.contains("b.txt")),
        "{:?}",
        gui.errors()
    );
    assert_eq!(std::fs::read_to_string(&local).unwrap(), "one\n");
    assert_eq!(remote::fake::upload_count("/srv/a.txt"), 1);
    let uploaded = remote::fake::uploaded("/srv/a.txt").unwrap();
    assert_eq!(String::from_utf8(uploaded).unwrap(), "one-edited\n");
    remote::fake::uninstall();
}

#[test]
fn saving_a_remote_tab_while_closing_it_uploads_before_it_closes() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "one\n")]);
    remote::fake::install(remote::fake::Server::new().file("/srv/a.txt", "one\n"));
    let mut gui = Gui::start("sftp_save_on_close", None);
    compare_remote_with_local(&mut gui, &dir.path().join("b.txt"));

    text_view_mut(&mut gui).place_caret(0, (0, 3), false);
    gui.events.push(Event::Text("-edited".into()));
    gui.frames(2);
    gui.key(CMD, Key::W);
    assert!(gui.shows(tr("dlg.unsaved")));
    gui.click(tr("btn.save"));
    gui.frames(3);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        remote::fake::uploaded("/srv/a.txt").as_deref(),
        Some(&b"one-edited\n"[..])
    );
    assert!(gui.app.tabs.is_empty());
    remote::fake::uninstall();
}

fn active_text_view_mut(gui: &mut Gui) -> &mut TextView {
    let active = gui.app.active;
    match gui.app.tabs[active].content.view_mut() {
        Content::Text(v) => v,
        _ => panic!("Expected a text compare"),
    }
}

fn remote_folder_view(gui: &mut Gui) -> &mut FolderView {
    match gui.app.tabs[0].content.view_mut() {
        Content::Folder(v) => v,
        _ => panic!("Expected a folder compare"),
    }
}

#[test]
fn live_sftp_folder_lists_then_opens_and_verifies_only_requested_files() {
    let local = tempfile::tempdir().unwrap();
    write(local.path(), &[("a.txt", "local"), ("b.txt", "same")]);
    remote::fake::install(
        remote::fake::Server::new()
            .dir("/srv/data")
            .file("/srv/data/a.txt", "other")
            .file("/srv/data/b.txt", "same")
            .file("/srv/data/remote-only.txt", "never read"),
    );
    let mut gui = Gui::start("live_sftp_folder", None);
    fetch_to_start_page(&mut gui, 0, "/srv/data");
    assert!(gui.shows("sftp://ann@example.com:22/srv/data"));
    assert!(!gui.shows_text("oxidemerge-sftp-"));
    gui.app.start_paths[2] = local.path().display().to_string();
    gui.frame();
    gui.click(tr("btn.compare"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(matches!(gui.app.tabs[0].content, Content::RemoteFolder(_)));
    assert!(gui.shows("remote-only.txt"));
    assert!(remote::fake::opened_paths().is_empty());

    // The list is a table: every row is as wide as the list, and each row's state starts at
    // the same place, whatever the length of its name.
    let cells = |gui: &Gui, role: accesskit::Role, names: &[&str]| -> Vec<Rect> {
        gui.widgets
            .iter()
            .filter(|w| w.role == role && names.iter().any(|n| named(w, n)))
            .map(|w| w.rect)
            .collect()
    };
    let rows = cells(
        &gui,
        accesskit::Role::Button,
        &["a.txt", "b.txt", "remote-only.txt"],
    );
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|r| r.x_range() == rows[0].x_range()));
    let states = cells(
        &gui,
        accesskit::Role::Label,
        &[
            tr("remote_compare.left_only"),
            tr("remote_compare.right_only"),
            tr("remote_compare.unverified"),
            tr("remote_compare.metadata_match"),
            tr("remote_compare.metadata_different"),
        ],
    );
    assert_eq!(states.len(), 3, "a state for each row");
    assert!(
        states.iter().all(|r| r.x_range() == states[0].x_range()),
        "{states:?}"
    );

    gui.click("a.txt");
    gui.click(tr("remote_compare.verify_selected"));
    gui.settle();
    assert!(gui.shows(tr("remote_compare.content_different")));
    // The files in each state are counted over the list.
    assert!(gui.shows_text(&format!("1  {}", tr("remote_compare.content_different"))));
    assert_eq!(remote::fake::opened_paths(), ["/srv/data/a.txt"]);

    gui.click(tr("remote_compare.verify_all"));
    gui.settle();
    assert!(gui.shows(tr("remote_compare.content_match")));
    // A file verified since the last refresh is not read again, and the result is said
    // over the list.
    let read_once = ["/srv/data/a.txt", "/srv/data/b.txt"];
    assert_eq!(remote::fake::opened_paths(), read_once);
    gui.click(tr("remote_compare.verify_all"));
    gui.settle();
    assert_eq!(remote::fake::opened_paths(), read_once);
    assert!(gui.shows_text(&format!(
        "1 {}  ·  1 {}",
        tr("remote_compare.content_different"),
        tr("remote_compare.content_match")
    )));

    // Opening a verified pair uses the copy the verification fetched.
    gui.click(tr("remote_compare.open"));
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 2);
    assert_eq!(remote::fake::opened_paths(), read_once);
    let tab = &gui.app.tabs[1];
    assert!(matches!(tab.content, Content::Text(_)));
    assert_eq!(
        tab.remote[0].as_ref().unwrap().remote_path,
        "/srv/data/a.txt"
    );
    assert!(tab.remote[0].as_ref().unwrap().manifest.is_none());
    assert!(!tab.is_modified());
    active_text_view_mut(&mut gui).place_caret(0, (0, 5), false);
    gui.events.push(Event::Text("-edited".into()));
    gui.frames(2);
    gui.key(CMD, Key::S);
    gui.frames(3);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        remote::fake::entry("/srv/data/a.txt"),
        Some(Some(b"other-edited".to_vec()))
    );
    assert!(!gui.app.tabs[1].is_modified());
    gui.app.active = 0;
    gui.frames(2);
    assert!(gui.shows(tr("remote_compare.unverified")));
    assert!(!gui.shows(tr("remote_compare.content_different")));
    assert!(gui.shows(tr("remote_compare.content_match")));
    gui.app.cfg.diff.ignore_case = !gui.app.cfg.diff.ignore_case;
    gui.frames(2);
    assert!(!gui.shows(tr("remote_compare.content_match")));
    gui.click(tr("remote_compare.verify_selected"));
    gui.settle();
    assert!(gui.shows(tr("remote_compare.content_different")));
    assert!(!gui.shows(tr("remote_compare.content_match")));

    // *Refresh* asks the server afresh: everything is read again after it.
    gui.click(tr("remote_compare.verify_all"));
    gui.settle();
    let before = remote::fake::opened_paths().len();
    gui.click(tr("remote_compare.verify_all"));
    gui.settle();
    assert_eq!(remote::fake::opened_paths().len(), before);
    gui.click_a(accesskit::Role::Button, tr("cmd.refresh"));
    gui.settle();
    gui.click(tr("remote_compare.verify_all"));
    gui.settle();
    assert_eq!(remote::fake::opened_paths().len(), before + 2);
    remote::fake::uninstall();
}

#[test]
fn a_partial_sftp_upload_invalidates_the_verified_folder_row() {
    remote::fake::install(
        remote::fake::Server::new()
            .dir("/left")
            .dir("/right")
            .file("/left/a.txt", "one\n")
            .file("/right/a.txt", "one\n")
            .partly_fails("/left/a.txt"),
    );
    let mut gui = Gui::start("live_sftp_partial_upload", None);
    fetch_to_start_page(&mut gui, 0, "/left");
    assert!(gui.app.tabs.is_empty(), "the other side is still to choose");
    // The fetch that fills the last empty field starts the comparison.
    fetch_to_start_page(&mut gui, 2, "/right");
    assert_eq!(gui.app.tabs.len(), 1);
    gui.click("a.txt");
    gui.click(tr("remote_compare.verify_selected"));
    gui.settle();
    assert!(gui.shows(tr("remote_compare.content_match")));
    gui.click(tr("remote_compare.open"));
    gui.settle();
    active_text_view_mut(&mut gui).place_caret(0, (0, 3), false);
    gui.events.push(Event::Text("-mine".into()));
    gui.frames(2);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.frames(3);
    assert_eq!(
        remote::fake::entry("/left/a.txt"),
        Some(Some(b"one-".to_vec()))
    );
    gui.app.active = 0;
    gui.frames(2);
    assert!(gui.shows(tr("remote_compare.unverified")));
    assert!(!gui.shows(tr("remote_compare.content_match")));
    remote::fake::uninstall();
}

#[test]
fn a_folder_fetched_from_the_start_page_is_written_back_on_save_and_reloads_from_the_server() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("a.txt", "local")]);
    remote::fake::install(
        remote::fake::Server::new()
            .dir("/srv/data")
            .file("/srv/data/a.txt", "remote")
            .file("/srv/data/old.txt", "old"),
    );
    let mut gui = Gui::start("sftp_start_page_folder", None);
    fetch_to_start_page_with_listing(&mut gui, 0, "/srv/data", false);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    gui.app.start_paths[2] = dir.path().display().to_string();
    gui.frame();
    gui.click(tr("btn.compare"));
    gui.settle();
    let v = remote_folder_view(&mut gui);
    assert!(!v.read_only[0], "the fetched folder can be written back");
    assert!(v.is_remote_side(0) && !v.is_remote_side(1));
    assert!(
        gui.app.session_tabs().is_empty(),
        "a staged folder is not saved in the session"
    );
    assert!(!gui.app.tabs[0].is_modified());

    // Changes made here are written back by Save, and only those.
    let root = gui.app.tabs[0].source[0].clone();
    std::fs::write(root.join("a.txt"), "edited here").unwrap();
    std::fs::write(root.join("new.txt"), "new").unwrap();
    std::fs::remove_file(root.join("old.txt")).unwrap();
    assert!(!gui.app.menus().enabled(Cmd::Save), "nothing to save yet");
    remote_folder_view(&mut gui).mark_remote_dirty(0);
    assert!(gui.app.tabs[0].is_modified());
    press(&mut gui, Cmd::Save);
    gui.frames(3);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        remote::fake::entry("/srv/data/a.txt"),
        Some(Some(b"edited here".to_vec()))
    );
    assert_eq!(
        remote::fake::entry("/srv/data/new.txt"),
        Some(Some(b"new".to_vec()))
    );
    assert!(remote::fake::was_removed("/srv/data/old.txt"));
    assert!(!gui.app.tabs[0].is_modified());

    // Reload from server shows what changed there since.
    remote::fake::change("/srv/data/a.txt", "theirs");
    gui.app.run(Cmd::ReloadRemote, &gui.ctx);
    gui.frames(3);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "theirs"
    );

    // Changes not saved to the server yet are replaced only once agreed to.
    std::fs::write(root.join("a.txt"), "mine").unwrap();
    remote_folder_view(&mut gui).mark_remote_dirty(0);
    gui.app.run(Cmd::ReloadRemote, &gui.ctx);
    gui.frames(2);
    assert!(gui.shows(tr("msg.reload_remote_discards")));
    gui.click(tr("btn.cancel"));
    gui.frames(2);
    assert_eq!(std::fs::read_to_string(root.join("a.txt")).unwrap(), "mine");
    gui.app.run(Cmd::ReloadRemote, &gui.ctx);
    gui.frames(2);
    gui.click(tr("btn.reload_remote"));
    gui.frames(3);
    assert_eq!(
        std::fs::read_to_string(root.join("a.txt")).unwrap(),
        "theirs"
    );
    assert!(!gui.app.tabs[0].is_modified());
    remote::fake::uninstall();
}

#[test]
fn a_file_opened_from_a_remote_folder_is_uploaded_when_saved_also_once_the_folder_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("a.txt", "local\n")]);
    remote::fake::install(
        remote::fake::Server::new()
            .dir("/srv/data")
            .file("/srv/data/a.txt", "remote\n"),
    );
    let mut gui = Gui::start("remote_folder_child_save", None);
    fetch_to_start_page_with_listing(&mut gui, 0, "/srv/data", false);
    gui.app.start_paths[2] = dir.path().display().to_string();
    gui.frame();
    gui.click(tr("btn.compare"));
    gui.settle();
    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert_eq!(gui.app.tabs.len(), 2);

    let Content::Text(v) = gui.app.tabs[1].content.view_mut() else {
        panic!("Expected the file in a text compare");
    };
    v.place_caret(0, (0, 6), false);
    gui.events.push(Event::Text("-edited".into()));
    gui.frames(2);
    gui.key(CMD, Key::S);
    gui.frames(3);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        remote::fake::entry("/srv/data/a.txt"),
        Some(Some(b"remote-edited\n".to_vec()))
    );
    assert!(!gui.app.tabs.iter().any(Tab::is_modified));

    gui.app.close_tab(0, false);
    gui.frames(2);
    assert_eq!(gui.app.tabs.len(), 1);
    active_text_view_mut(&mut gui).place_caret(0, (0, 13), false);
    gui.events.push(Event::Text("!".into()));
    gui.frames(2);
    gui.key(CMD, Key::S);
    gui.frames(3);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        remote::fake::entry("/srv/data/a.txt"),
        Some(Some(b"remote-edited!\n".to_vec()))
    );
    remote::fake::uninstall();
}

/// With *Exclude Source Control* chosen, a folder fetched over SFTP comes without its `.git`
/// and `.svn` folders, which are never downloaded; the folder compare of it shows none on
/// either side, also once another filter is chosen, as the server's side has none to show.
#[test]
fn a_folder_is_fetched_without_what_the_filter_leaves_out() {
    remote::fake::install(
        remote::fake::Server::new()
            .dir("/srv")
            .dir("/srv/proj")
            .file("/srv/proj/main.c", "int main;\n")
            .dir("/srv/proj/.git")
            .file("/srv/proj/.git/HEAD", "ref: refs/heads/main\n")
            .dir("/srv/proj/lib")
            .file("/srv/proj/lib/util.c", "int util;\n")
            .dir("/srv/proj/lib/.svn")
            .file("/srv/proj/lib/.svn/entries", "12\n"),
    );
    let mut gui = Gui::start("sftp_fetch_filtered", None);
    gui.app.cfg.filter = "[F] Exclude Source Control".to_string();
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/srv/proj".to_string();
    }
    gui.frames(2);
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let copy = PathBuf::from(&gui.app.start_paths[0]);
    assert!(copy.join("main.c").is_file() && copy.join("lib/util.c").is_file());
    assert!(!copy.join(".git").exists() && !copy.join("lib/.svn").exists());
    let read = remote::fake::opened_paths();
    assert!(
        read.iter()
            .all(|p| !p.contains("/.git") && !p.contains("/.svn")),
        "{read:?}"
    );

    // Compared with a local copy that has its `.git`: not shown, whatever the filter.
    let local = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(local.path().join(".git")).unwrap();
    std::fs::write(local.path().join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(local.path().join("main.c"), "int main;\n").unwrap();
    gui.app.start_paths[2] = local.path().display().to_string();
    gui.app.submit_start();
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let at = gui.app.tabs.len() - 1;
    let names = |gui: &Gui| -> Vec<String> {
        let Content::Folder(v) = gui.app.tabs[at].content.view() else {
            panic!("a folder compare");
        };
        v.items.iter().map(|it| it.rel_path()).collect()
    };
    assert!(names(&gui).iter().any(|n| n == "main.c"));
    assert!(
        !names(&gui).iter().any(|n| n.contains(".git")),
        "{:?}",
        names(&gui)
    );
    {
        let app = &mut gui.app;
        let Content::Folder(v) = &mut app.tabs[at].content else {
            panic!("a folder compare");
        };
        v.filter_spec = "*.*".to_string();
        v.refresh(&app.cfg, &app.named_filters);
    }
    gui.settle();
    let fetched = ("filter", "[F] Exclude Source Control".to_string());
    assert!(
        gui.shows_text(&trf("folder.fetched_filter", &[fetched])),
        "the list says why"
    );
    assert!(names(&gui).iter().any(|n| n == "main.c"));
    assert!(
        !names(&gui).iter().any(|n| n.contains(".git")),
        "the server's side has no .git to compare: {:?}",
        names(&gui)
    );

    // A folder copied to the server's side is copied without what the fetch left out.
    std::fs::create_dir_all(local.path().join("lib/.svn")).unwrap();
    std::fs::write(
        local.path().join("lib/.svn/entries"),
        "13
",
    )
    .unwrap();
    std::fs::write(
        local.path().join("lib/util.c"),
        "int util2;
",
    )
    .unwrap();
    gui.app.cfg.confirm_operations = false;
    {
        let app = &mut gui.app;
        let Content::Folder(v) = &mut app.tabs[at].content else {
            panic!("a folder compare");
        };
        v.refresh(&app.cfg, &app.named_filters);
    }
    gui.settle();
    {
        let app = &mut gui.app;
        let Content::Folder(v) = &mut app.tabs[at].content else {
            panic!("a folder compare");
        };
        v.select_matching("lib", &app.cfg);
        v.copy_selected(false, &app.cfg);
    }
    gui.settle();
    assert_eq!(
        std::fs::read_to_string(copy.join("lib/util.c")).unwrap(),
        "int util2;
"
    );
    assert!(
        !copy.join("lib/.svn").exists(),
        "left out of the copy as of the fetch"
    );
    remote::fake::uninstall();
}

/// Two sides fetched with the same filter as the comparison's: nothing says another filter is
/// chosen, as none is.
#[test]
fn two_sides_fetched_with_the_comparisons_filter_say_nothing_of_it() {
    remote::fake::install(
        remote::fake::Server::new()
            .dir("/srv")
            .dir("/srv/a")
            .file("/srv/a/main.c", "int a;\n")
            .dir("/srv/a/.git")
            .file("/srv/a/.git/HEAD", "ref\n")
            .dir("/srv/b")
            .file("/srv/b/main.c", "int b;\n"),
    );
    let mut gui = Gui::start("sftp_two_filtered", None);
    let spec = "[F] Exclude Source Control".to_string();
    gui.app.cfg.filter = spec.clone();
    for (slot, path) in [(0, "/srv/a"), (2, "/srv/b")] {
        gui.app.start_remote_connect(RemoteTarget::Start(slot));
        gui.frames(2);
        {
            let d = gui.app.remote_dlg.as_mut().unwrap();
            d.host = "example.com".to_string();
            d.user = "ann".to_string();
            d.remote_path = path.to_string();
        }
        gui.frames(2);
        gui.click(tr("btn.connect"));
        gui.settle();
        assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    }
    // The second fetch filled the last field, which compares at once.
    let Some(Content::Folder(v)) = gui.app.tabs.last().map(|t| t.content.view()) else {
        panic!("a folder compare");
    };
    assert!(v.items.iter().any(|it| it.name == "main.c"));
    assert!(!v.items.iter().any(|it| it.name == ".git"));
    // Whatever filter it would name: the words before the name.
    let notice = tr("folder.fetched_filter")
        .split("{filter}")
        .next()
        .unwrap();
    assert!(
        !notice.is_empty() && !gui.shows_text(notice),
        "nothing to say: {spec}"
    );
    remote::fake::uninstall();
}

/// A folder compared without subfolders is fetched without what they hold; the comparison
/// stays without them once *Include subfolders* is turned on, and says why.
#[test]
fn a_folder_compared_without_subfolders_is_fetched_without_them() {
    remote::fake::install(
        remote::fake::Server::new()
            .dir("/srv")
            .dir("/srv/proj")
            .file("/srv/proj/main.c", "int main;\n")
            .dir("/srv/proj/lib")
            .file("/srv/proj/lib/util.c", "int util;\n")
            .dir("/srv/proj/extra")
            .file("/srv/proj/extra/e.c", "int e;\n"),
    );
    let mut gui = Gui::start("sftp_fetch_shallow", None);
    gui.app.cfg.folder.recursive = false;
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/srv/proj".to_string();
    }
    gui.frames(2);
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let copy = PathBuf::from(&gui.app.start_paths[0]);
    assert!(copy.join("main.c").is_file() && copy.join("lib").is_dir());
    assert!(!copy.join("lib/util.c").exists());
    assert_eq!(remote::fake::opened_paths(), ["/srv/proj/main.c"]);

    let local = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(local.path().join("lib")).unwrap();
    std::fs::write(local.path().join("lib/util.c"), "int util;\n").unwrap();
    std::fs::write(local.path().join("main.c"), "int main;\n").unwrap();
    gui.app.start_paths[2] = local.path().display().to_string();
    gui.app.submit_start();
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let at = gui.app.tabs.len() - 1;
    let names = |gui: &Gui| -> Vec<String> {
        let Content::Folder(v) = gui.app.tabs[at].content.view() else {
            panic!("a folder compare");
        };
        v.items.iter().map(|it| it.rel_path()).collect()
    };
    assert!(names(&gui).iter().any(|n| n == "lib") && names(&gui).iter().any(|n| n == "main.c"));
    assert!(!names(&gui).iter().any(|n| n == "lib/util.c"));
    {
        let Content::Folder(v) = &mut gui.app.tabs[at].content else {
            panic!("a folder compare");
        };
        v.set_recursive(true);
        v.start_compare();
    }
    gui.settle();
    assert!(names(&gui).iter().any(|n| n == "lib") && names(&gui).iter().any(|n| n == "main.c"));
    assert!(
        !names(&gui).iter().any(|n| n == "lib/util.c"),
        "the server's side has no subfolders to compare: {:?}",
        names(&gui)
    );
    let option = ("option", tr("label.recursive").to_string());
    assert!(gui.shows_text(&trf(
        "folder.fetched_shallow",
        std::slice::from_ref(&option)
    )));

    // Nothing is copied into a folder the server's side has only as an empty one, nor from
    // it, as an empty folder for one that is not; the status says why, also once the folders
    // are compared again.
    gui.app.cfg.confirm_operations = false;
    let refused = trf("folder.copy_shallow", &[option]);
    let copy_named = |gui: &mut Gui, name: &str, to_right: bool| -> String {
        {
            let app = &mut gui.app;
            let Content::Folder(v) = &mut app.tabs[at].content else {
                panic!("a folder compare");
            };
            v.select_matching(name, &app.cfg);
            v.copy_selected(to_right, &app.cfg);
        }
        gui.settle();
        let Content::Folder(v) = gui.app.tabs[at].content.view() else {
            panic!("a folder compare");
        };
        v.status.clone()
    };
    let status = copy_named(&mut gui, "lib", false);
    assert!(!copy.join("lib/util.c").exists());
    assert_eq!(
        status.matches(refused.as_str()).count(),
        1,
        "said once: {status}"
    );
    let status = copy_named(&mut gui, "extra", true);
    assert!(
        !local.path().join("extra").exists(),
        "no empty folder for the server's"
    );
    assert!(status.contains(&refused), "{status}");
    remote::fake::uninstall();
}

/// Software renderers are told apart from the hardware ones by their names.
#[test]
fn software_opengl_is_told_from_hardware_by_its_name() {
    for name in [
        "llvmpipe (LLVM 10.0.1, 256 bits)",
        "Gallium 0.4 on softpipe",
        "Mesa DRI swrast",
        "LLVMPIPE",
    ] {
        assert!(software_renderer(name), "{name}");
    }
    for name in [
        "Mesa Intel(R) UHD Graphics 630 (CFL GT2)",
        "NVIDIA GeForce RTX 3080/PCIe/SSE2",
        "AMD Radeon RX 6800 (radeonsi, navi21, LLVM 15.0.7, DRM 3.49)",
        "",
    ] {
        assert!(!software_renderer(name), "{name}");
    }
}

/// An X11 display sent across the network is told by a `DISPLAY` that names a host, as
/// `ssh -X` sets it up, in the SSH session or out of it, as under `sudo`; a local server's
/// socket, Wayland and an X server on Windows seen from WSL are not.
#[test]
fn remote_x11_displays_are_told_apart() {
    for display in [
        "localhost:10.0",
        "192.0.2.10:20.0",
        "myhost:10",
        "[::1]:10.0",
    ] {
        for ssh in [true, false] {
            assert!(
                remote_x11(Some(display), None, false, ssh),
                "{display} {ssh}"
            );
        }
    }
    assert!(
        remote_x11(Some("localhost:10.0"), None, true, true),
        "ssh -X into WSL"
    );
    for (display, wayland) in [
        (Some(":0"), None),
        (Some(":20.0"), None),
        (Some("unix:0"), None),
        (Some("localhost:10.0"), Some("wayland-0")),
        (None, None),
    ] {
        for ssh in [true, false] {
            assert!(
                !remote_x11(display, wayland, false, ssh),
                "{display:?} {wayland:?} {ssh}"
            );
        }
    }
    assert!(
        !remote_x11(Some("192.0.2.1:0"), None, true, false),
        "VcXsrv on Windows, seen from WSL"
    );
    assert!(
        remote_x11(Some("localhost:10.0"), Some(""), false, true),
        "an empty WAYLAND_DISPLAY"
    );
    // WSL is told by its kernel too, as `sudo` drops its variables.
    assert!(wsl_release("5.15.167.4-microsoft-standard-WSL2\n"));
    assert!(wsl_release("4.4.0-19041-Microsoft"));
    assert!(!wsl_release("6.8.0-45-generic"));
}

/// A frame that answers input waits only for the last frame that did, so a key pressed while a
/// spinner's frame waited is not held for a second wait; other frames wait for any frame.
#[test]
fn frames_that_answer_input_wait_for_input_frames_only() {
    let ms = Duration::from_millis;
    let floor = REMOTE_FRAME_FLOOR;
    // A spinner's frame drew 5 ms ago; the last key was answered a second ago.
    assert_eq!(frame_wait(floor, true, Some(ms(5)), Some(ms(1000))), None);
    assert_eq!(
        frame_wait(floor, true, Some(ms(5)), None),
        None,
        "the first key"
    );
    // Keys a moment apart still share the frames sent across the network.
    assert_eq!(
        frame_wait(floor, true, Some(ms(5)), Some(ms(30))),
        Some(ms(70))
    );
    // A spinner's frame waits for the frame before it, whatever that answered.
    assert_eq!(
        frame_wait(floor, false, Some(ms(50)), Some(ms(50))),
        Some(ms(200))
    );
    assert_eq!(frame_wait(floor, false, Some(ms(300)), None), None);
}

/// A pass egui runs again within one frame, for a layout that needs it, does not wait again.
#[test]
fn a_frame_run_again_for_its_layout_waits_once() {
    let ms = Duration::from_millis;
    let mut gui = Gui::start("frame_discard", None);
    gui.frame();
    gui.app.frame_floor = Some(Some(FrameFloor {
        input: ms(300),
        idle: ms(300),
    }));
    gui.app.last_frame = None;
    gui.app.last_input_frame = None;
    let start = Instant::now();
    let (app, frame) = (&mut gui.app, &mut gui.frame);
    let mut passes = 0;
    let _ = gui.ctx.run_ui(egui::RawInput::default(), |ui| {
        passes += 1;
        eframe::App::ui(app, ui, frame);
        if ui.ctx().current_pass_index() == 0 {
            ui.ctx().request_discard("test");
        }
    });
    assert_eq!(passes, 2);
    assert!(
        start.elapsed() < ms(300),
        "two passes in {:?}",
        start.elapsed()
    );
}

/// Drawn in software, frames are kept one 60 Hz frame apart: the next waits for the rest of it,
/// and none waits after the window was idle that long, or with OpenGL on a graphics card.
#[test]
fn frames_drawn_in_software_are_kept_apart() {
    use std::time::Duration;
    let ms = Duration::from_millis;
    let software = frame_floor("llvmpipe (LLVM 10.0.1, 256 bits)", false).unwrap();
    assert_eq!(software.of(true), Duration::from_micros(16_667));
    assert_eq!(
        software.of(false),
        Duration::from_micros(33_333),
        "a spinner"
    );
    let floor = Some(software.of(true));
    assert_eq!(
        frame_floor("NVIDIA GeForce RTX 3080/PCIe/SSE2", false),
        None
    );
    // Sent across the network, frames are a tenth of a second apart, whatever draws them, and
    // a quarter of one when no input asked for them.
    for renderer in [
        "llvmpipe (LLVM 11.0.0, 256 bits)",
        "NVIDIA GeForce RTX 3080/PCIe/SSE2",
    ] {
        let remote = frame_floor(renderer, true).unwrap();
        assert_eq!(
            (remote.of(true), remote.of(false)),
            (ms(100), ms(250)),
            "{renderer}"
        );
    }
    assert_eq!(frame_pause(floor, None), None, "the first frame");
    assert_eq!(
        frame_pause(floor, Some(ms(4))),
        Some(Duration::from_micros(12_667))
    );
    assert_eq!(
        frame_pause(floor, Some(ms(17))),
        None,
        "after an idle while"
    );
    assert_eq!(frame_pause(None, Some(ms(1))), None, "on a graphics card");

    // In the window: frames asked for one after another are held that far apart.
    let mut gui = Gui::start("frame_floor", None);
    gui.app.frame_floor = Some(Some(FrameFloor {
        input: ms(40),
        idle: ms(40),
    }));
    gui.frame();
    let start = gui.app.last_frame.unwrap();
    gui.frames(3);
    let elapsed = gui.app.last_frame.unwrap().duration_since(start);
    assert!(elapsed >= ms(120), "three frame starts in {elapsed:?}");
    // A frame with no input, such as a spinner's, is told apart from one that answers a key.
    let mut raw = egui::RawInput::default();
    eframe::App::raw_input_hook(&mut gui.app, &gui.ctx, &mut raw);
    assert!(!gui.app.input_frame);
    raw.events.push(egui::Event::Key {
        key: egui::Key::ArrowDown,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::ALT,
    });
    eframe::App::raw_input_hook(&mut gui.app, &gui.ctx, &mut raw);
    assert!(gui.app.input_frame);
    // Animations, such as the scroll to a difference far away, are turned off there.
    assert_eq!(gui.ctx.global_style().animation_time, 0.0);
    assert!(!gui.app.cfg.reduce_motion, "the setting is left as it is");
}

#[test]
fn the_sftp_password_can_be_shown_and_hidden_again() {
    let mut gui = Gui::start("sftp_password_visibility", None);
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    let dialog = gui.app.remote_dlg.as_mut().unwrap();
    dialog.password = "test-password".into();
    gui.frames(2);
    let masked = |g: &Gui| {
        g.widgets
            .iter()
            .any(|w| w.role == accesskit::Role::PasswordInput)
    };
    assert!(masked(&gui));

    let field = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::PasswordInput)
        .unwrap();
    assert!(field
        .rect
        .contains_rect(gui.widget(tr("label.show_remote_password")).rect));
    gui.click(tr("label.show_remote_password"));
    gui.frames(2);
    assert!(!masked(&gui));
    gui.click(tr("label.hide_remote_password"));
    gui.frames(2);
    assert!(masked(&gui));
    assert_eq!(
        gui.app.remote_dlg.as_ref().unwrap().password,
        "test-password"
    );
}

#[test]
fn typed_sftp_addresses_connect_and_resume_the_comparison() {
    remote::fake::install(
        remote::fake::Server::new()
            .reject_keys()
            .file("/left file.txt", "left")
            .file("/right.txt", "right"),
    );
    let mut gui = Gui::start("typed_sftp_addresses", None);
    gui.app.start_paths[0] = "sftp://ann:sample%40secret@example.com:2222/left%20file.txt".into();
    gui.app.start_paths[2] = "sftp://bob@example.com:2223/right.txt".into();
    gui.frame();
    gui.click(tr("btn.compare"));
    gui.wait_until("the SFTP password prompt", |g| g.app.remote_dlg.is_some());
    gui.key(Modifiers::NONE, Key::Enter);
    assert!(gui.app.tabs.is_empty());
    assert!(gui.app.remote_load.is_none());
    gui.frame();
    assert!(gui.shows(tr("label.remote_password")));
    assert!(
        gui.shows(tr("msg.remote_keys_failed")),
        "the dialog says why it is there"
    );
    let dialog = gui.app.remote_dlg.as_mut().unwrap();
    assert_eq!(dialog.host, "example.com");
    assert_eq!(dialog.port, "2223");
    assert_eq!(dialog.user, "bob");
    assert_eq!(dialog.remote_path, "/right.txt");
    assert!(dialog.password.is_empty());
    dialog.password = "entered password".into();
    gui.frame();
    gui.click(tr("btn.connect"));
    gui.wait_until("both SFTP sides to open", |g| {
        g.app.tabs.len() == 1 && !g.busy()
    });
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(!gui.app.start_paths[0].contains("secret"));
    assert!(!gui
        .app
        .cfg
        .recent_compares
        .iter()
        .flatten()
        .any(|p| p.contains("secret")));
    let remote = &gui.app.tabs[0].remote;
    let left = remote[0].as_ref().unwrap();
    assert_eq!(left.remote_path, "/left file.txt");
    assert_eq!(left.conn.port, 2222);
    assert!(
        matches!(&left.conn.auth, remote::Auth::Password(password) if password == "sample@secret")
    );
    assert!(matches!(
        &remote[1].as_ref().unwrap().conn.auth,
        remote::Auth::Password(password) if password == "entered password"
    ));
    let recent = gui.app.cfg.recent_compares[0].clone();
    assert_eq!(
        recent,
        [
            "sftp://ann@example.com:2222/left%20file.txt",
            "sftp://bob@example.com:2223/right.txt",
        ]
    );
    remote::fake::install(
        remote::fake::Server::new()
            .file("/left file.txt", "left")
            .file("/right.txt", "right"),
    );
    gui.app.open_recent(recent);
    gui.wait_until("SSH keys to reopen the recent SFTP comparison", |g| {
        g.app.tabs.len() == 2 && !g.busy()
    });
    assert!(gui.app.remote_dlg.is_none());
    assert_eq!(gui.app.cfg.recent_compares.len(), 1);
    remote::fake::uninstall();
}

/// Giving up on the sign-in a typed address asked for comes back to the start page it was
/// typed on, not to a dialog nobody opened.
#[test]
fn cancelling_the_sign_in_for_a_typed_address_returns_to_the_start_page() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "local")]);
    remote::fake::install(
        remote::fake::Server::new()
            .reject_keys()
            .file("/a.txt", "remote"),
    );
    let mut gui = Gui::start("typed_address_cancelled", None);
    gui.app.start_paths[0] = "sftp://ann@example.com/a.txt".into();
    gui.app.start_paths[2] = dir.path().join("b.txt").display().to_string();
    gui.frame();
    gui.click(tr("btn.compare"));
    gui.wait_until("the sign-in dialog", |g| g.app.remote_dlg.is_some());
    gui.frame();
    gui.click(tr("btn.cancel"));
    gui.frames(2);
    assert!(gui.app.remote_dlg.is_none() && gui.app.open_dlg.is_none());
    assert!(gui.app.tabs.is_empty());
    assert_eq!(gui.app.start_paths[0], "sftp://ann@example.com/a.txt");
    assert!(gui.shows(tr("btn.compare")), "the start page is back");
    remote::fake::uninstall();
}

/// An FTP address typed into a path field connects as an SFTP one does: at once when it is
/// anonymous or carries its password, and through the dialog, for the password, otherwise.
#[test]
fn typed_ftp_addresses_connect_and_resume_the_comparison() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "local")]);
    remote::fake::install(remote::fake::Server::new().file("/pub/a.txt", "remote"));
    let mut gui = Gui::start("typed_ftp_addresses", None);
    let local = dir.path().join("b.txt").display().to_string();

    gui.app.start_paths[0] = "ftp://files.example/pub/a.txt".into();
    gui.app.start_paths[2] = local.clone();
    gui.frame();
    gui.click(tr("btn.compare"));
    gui.wait_until("the anonymous FTP side to open", |g| {
        g.app.tabs.len() == 1 && !g.busy()
    });
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(gui.app.remote_dlg.is_none());
    let side = gui.app.tabs[0].remote[0].as_ref().unwrap();
    assert_eq!(side.conn.protocol, remote::Protocol::Ftp);
    assert_eq!((side.conn.user.as_str(), side.conn.port), ("anonymous", 21));
    assert!(matches!(&side.conn.auth, remote::Auth::Password(p) if p == "anonymous@"));
    assert_eq!(
        gui.app.cfg.recent_compares[0],
        [
            "ftp://anonymous@files.example/pub/a.txt".to_string(),
            local.clone()
        ]
    );

    // A user without a password is asked for it, with the address's fields filled in.
    gui.app.open_recent(vec![
        "ftpes://bob@files.example:2121/pub/a.txt".into(),
        local,
    ]);
    gui.frames(2);
    assert!(gui.app.remote_load.is_none(), "nothing to sign in with yet");
    let dialog = gui.app.remote_dlg.as_mut().unwrap();
    assert_eq!(dialog.protocol, remote::Protocol::Ftps);
    assert_eq!(
        (
            dialog.host.as_str(),
            dialog.port.as_str(),
            dialog.user.as_str()
        ),
        ("files.example", "2121", "bob")
    );
    assert_eq!(dialog.remote_path, "/pub/a.txt");
    dialog.password = "entered password".into();
    gui.frame();
    gui.click(tr("btn.connect"));
    gui.wait_until("the FTPS side to open", |g| {
        g.app.tabs.len() == 2 && !g.busy()
    });
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let side = gui.app.tabs[1].remote[0].as_ref().unwrap();
    assert!(matches!(&side.conn.auth, remote::Auth::Password(p) if p == "entered password"));
    remote::fake::uninstall();
}

#[test]
fn the_connection_dialog_offers_ftp_with_a_warning_and_sftp_with_ssh_agent() {
    let mut gui = Gui::start("remote_protocols", None);
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    assert!(gui.shows(tr("label.remote_agent")));
    assert!(!gui.shows(tr("msg.ftp_plain_warning")));
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.sign_in = SignIn::Agent;
    }
    gui.frames(2);
    assert!(gui.shows(tr("msg.remote_agent_hint")));
    let d = gui.app.remote_dlg.as_ref().unwrap();
    assert!(matches!(d.conn().unwrap().auth, remote::Auth::Agent));

    // FTP signs in with a password only, on its own port, and warns it is not encrypted.
    gui.click_a(accesskit::Role::ComboBox, tr("label.remote_protocol"));
    gui.frames(2);
    gui.click(protocol_name(remote::Protocol::Ftp));
    gui.frames(2);
    assert!(gui.shows(tr("msg.ftp_plain_warning")));
    assert!(!gui.shows(tr("label.remote_agent")));
    let d = gui.app.remote_dlg.as_mut().unwrap();
    assert_eq!(d.port, "21");
    let c = d.conn().unwrap();
    assert_eq!(c.protocol, remote::Protocol::Ftp);
    assert!(matches!(c.auth, remote::Auth::Password(_)));
    // A port typed in is kept; the usual one follows the protocol.
    d.port = "2121".to_string();
    d.set_protocol(remote::Protocol::FtpsImplicit);
    assert_eq!(d.port, "2121");
    d.port = "990".to_string();
    d.set_protocol(remote::Protocol::Ftps);
    assert_eq!(d.port, "21");
    d.set_protocol(remote::Protocol::Sftp);
    assert_eq!(d.port, "22");
    assert_eq!(d.sign_in(), SignIn::Agent, "the SFTP sign-in is kept");

    // A password typed into the proxy URL moves to the field that hides it.
    d.proxy = "socks5://bob:s%40cret@proxy.example:1080".to_string();
    d.hide_proxy_password();
    assert_eq!(d.proxy, "socks5://bob@proxy.example:1080");
    assert_eq!(d.proxy_password, "s@cret");
    let proxy = d.proxy().unwrap().unwrap();
    assert_eq!(proxy.password.as_deref(), Some("s@cret"));
}

#[test]
fn compare_over_sftp_fetches_a_writable_folder_and_a_failure_reopens_the_dialog() {
    remote::fake::install(
        remote::fake::Server::new()
            .dir("/srv/data")
            .file("/srv/data/a.txt", "a")
            .file("/srv/data/b.txt", "b"),
    );
    let mut gui = Gui::start("compare_over_sftp_folder", None);
    gui.app.run(Cmd::OpenRemote, &gui.ctx);
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/srv/data".to_string();
        d.list_folder = false;
    }
    gui.frame();
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let d = gui.app.open_dlg.as_ref().unwrap();
    assert!(!d.read_only[0], "a fetched folder can be written back");
    assert!(std::path::Path::new(&d.paths[0]).join("a.txt").exists());

    // A connection that fails reopens the connection dialog with its fields kept, instead of
    // silently dropping what was typed. The slot index below is incidental to this scenario
    // (any would do); `0` just matches the Open dialog's left side, used above too.
    remote::fake::install(remote::fake::Server::new().failing("connection refused"));
    gui.app.start_remote_connect(RemoteTarget::Open(0));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "unreachable.example".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/srv/anything".to_string();
    }
    gui.frame();
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui
        .errors()
        .iter()
        .any(|e| e.contains("connection refused")));
    assert_eq!(
        gui.app.remote_dlg.as_ref().unwrap().host,
        "unreachable.example"
    );

    remote::fake::uninstall();
}

#[test]
fn compare_over_sftp_from_the_start_page_fills_in_its_path_field_and_compares() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "one\ntwo\n")]);
    remote::fake::install(remote::fake::Server::new().file("/srv/a.txt", "one\ntwo\n"));
    let mut gui = Gui::start("compare_over_sftp_start_page", None);

    // The start page's own "Browse a server over SFTP" button, not the Open dialog's: fills
    // in the start page's own path field (`start_paths`), not `open_dlg`.
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/srv/a.txt".to_string();
    }
    gui.frame();
    gui.click(tr("btn.connect"));
    assert!(gui.app.remote_dlg.is_none());
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(gui.app.open_dlg.is_none(), "stayed on the start page");
    let staged = gui.app.start_paths[0].clone();
    assert!(Path::new(&staged).is_file());

    // Comparing from the start page claims the fetch the same way the Open dialog does.
    gui.app.start_paths[2] = dir.path().join("b.txt").display().to_string();
    gui.frame();
    gui.click(tr("btn.compare"));
    assert_eq!(gui.app.tabs.len(), 1);
    assert_eq!(gui.text_view().panes[0].doc.lines, ["one", "two"]);
    assert!(gui.app.pending_remote.is_empty(), "the fetch was claimed");

    // A fetch into a field that already holds a path only replaces it: the other field may
    // be left from an earlier comparison, as it is here.
    fetch_to_start_page_with_listing(&mut gui, 0, "/srv/a.txt", false);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(gui.app.tabs.len(), 1, "nothing was compared unasked");
    assert_ne!(gui.app.start_paths[0], staged);

    remote::fake::uninstall();
}

/// A fetched file large enough to open on another thread is still claimed by the comparison
/// it opens: the tab knows where to upload it, and its staged copy lives as long as the tab.
#[test]
fn a_fetched_file_opened_in_the_background_stays_staged_for_its_tab() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "one\ntwo\n")]);
    remote::fake::install(remote::fake::Server::new().file("/srv/a.txt", "one\ntwo\n"));
    let mut gui = Gui::start("compare_over_sftp_background", None);
    gui.app.background_open_bytes = 1;

    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/srv/a.txt".to_string();
    }
    gui.frame();
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let staged = gui.app.start_paths[0].clone();

    gui.app.start_paths[2] = dir.path().join("b.txt").display().to_string();
    gui.frame();
    // Clicked without settling, to catch the comparison while it is still being opened.
    let at = gui.widget(tr("btn.compare")).rect.center();
    gui.events.push(Event::PointerMoved(at));
    gui.frame();
    for pressed in [true, false] {
        gui.events.push(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        gui.frame();
    }
    // The other thread may already have finished a file this small within the frame of the
    // click, which then opens its tab: either way, exactly one comparison is under way or open.
    assert_eq!(
        gui.app.opening.len() + gui.app.tabs.len(),
        1,
        "opened on another thread"
    );
    assert!(gui.app.pending_remote.is_empty(), "the fetch was claimed");
    // `settle` does not wait for an open on another thread, so wait for its tab.
    gui.wait_until("the background comparison", |g| g.app.tabs.len() == 1);
    gui.settle();
    assert_eq!(gui.text_view().panes[0].doc.lines, ["one", "two"]);
    assert!(gui.app.tabs[0].remote[0].is_some(), "the tab can upload it");
    gui.frames(3);
    assert!(Path::new(&staged).is_file(), "the staged copy is kept");

    remote::fake::uninstall();
}

#[test]
fn cancelling_the_open_dialog_after_a_fetch_drops_its_staged_copy() {
    remote::fake::install(remote::fake::Server::new().file("/srv/a.txt", "a"));
    let mut gui = Gui::start("compare_over_sftp_cancel_drops_fetch", None);

    gui.app.run(Cmd::OpenRemote, &gui.ctx);
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/srv/a.txt".to_string();
    }
    gui.frame();
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(gui.app.pending_remote.len(), 1, "the fetch is staged");

    // Cancelling the Open dialog, instead of comparing, leaves the staged copy unclaimed: a
    // frame of normal upkeep (where `gc_pending_remote` runs) reaps it rather than leaking
    // its temporary folder for the rest of the session.
    gui.click(tr("btn.cancel"));
    assert!(gui.app.open_dlg.is_none());
    gui.frame();
    assert!(
        gui.app.pending_remote.is_empty(),
        "an unclaimed fetch is not kept once its dialog is gone"
    );

    remote::fake::uninstall();
}

#[test]
fn a_second_connection_starts_from_the_last_ones_server_but_not_its_password() {
    remote::fake::install(
        remote::fake::Server::new()
            .file("/srv/a.txt", "a")
            .file("/srv/b.txt", "b"),
    );
    let mut gui = Gui::start("compare_over_sftp_remembers_server", None);

    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    assert!(
        !gui.app.remote_dlg.as_ref().unwrap().list_folder,
        "a folder is fetched whole, for the usual folder comparison, unless asked otherwise"
    );
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.port = "2222".to_string();
        d.user = "ann".to_string();
        d.sign_in = SignIn::Key;
        d.key_path = "/home/ann/.ssh/id_ed25519".to_string();
        d.passphrase = "s3cret".to_string();
        d.remote_path = "/srv/a.txt".to_string();
    }
    gui.frames(2);
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        gui.app.cfg.recent_remotes.len(),
        1,
        "a server connected to is remembered"
    );

    // A second connection, for the other side, starts from the same server and key instead
    // of blank fields, but never from the passphrase just typed: that is kept only for the
    // tab the first fetch is in, the same as any other `RemoteConnection`.
    gui.app.start_remote_connect(RemoteTarget::Start(2));
    gui.frame();
    let d = gui.app.remote_dlg.as_ref().unwrap();
    assert_eq!(d.host, "example.com");
    assert_eq!(d.port, "2222");
    assert_eq!(d.user, "ann");
    assert_eq!(d.sign_in, SignIn::Key);
    assert_eq!(d.key_path, "/home/ann/.ssh/id_ed25519");
    assert_eq!(d.passphrase, "", "a passphrase is never remembered");
    assert_eq!(d.remote_path, "", "the remote path is always blank");

    // A second server, signed in to with a password through a proxy that has one.
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.set_protocol(remote::Protocol::Ftp);
        d.port = "21".to_string();
        d.host = "files.example".to_string();
        d.user = "bob".to_string();
        d.password = "hunter2".to_string();
        d.proxy = "socks5://carol@proxy:1080".to_string();
        d.proxy_password = "pr0xy".to_string();
        d.remote_path = "/srv/b.txt".to_string();
    }
    gui.frames(2);
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());

    // The settings file keeps both servers, newest first, and none of what was typed as a
    // password or passphrase; a later run of the program starts from them.
    let saved = serde_json::to_string(&gui.app.stored_cfg()).unwrap();
    for secret in ["s3cret", "hunter2", "pr0xy"] {
        assert!(!saved.contains(secret), "{secret} was saved: {saved}");
    }
    let cfg: Config = serde_json::from_str(&saved).unwrap();
    let labels: Vec<String> = cfg.recent_remotes.iter().map(|r| r.label()).collect();
    assert_eq!(
        labels,
        ["ftp://bob@files.example:21", "sftp://ann@example.com:2222"]
    );
    let mut gui = Gui::with_config("compare_over_sftp_remembers_server_later", cfg, None);
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_ref().unwrap();
        assert_eq!(d.protocol, remote::Protocol::Ftp);
        assert_eq!((d.host.as_str(), d.user.as_str()), ("files.example", "bob"));
        assert_eq!(d.proxy, "socks5://carol@proxy:1080");
        assert_eq!(d.password, "");
        assert_eq!(d.proxy_password, "");
    }

    // *Recent* lists the servers; picking one fills in its fields and wipes a password
    // typed for the other.
    gui.app.remote_dlg.as_mut().unwrap().password = "typed".to_string();
    gui.click_a(accesskit::Role::ComboBox, tr("label.recent"));
    gui.click("sftp://ann@example.com:2222");
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_ref().unwrap();
        assert_eq!(d.protocol, remote::Protocol::Sftp);
        assert_eq!((d.host.as_str(), d.port.as_str()), ("example.com", "2222"));
        assert_eq!(d.sign_in, SignIn::Key);
        assert_eq!(d.key_path, "/home/ann/.ssh/id_ed25519");
        assert_eq!(d.proxy, "");
        assert_eq!(d.password, "");
    }

    // A server can be forgotten.
    gui.click(tr("start.recent_remove"));
    let labels: Vec<String> = gui
        .app
        .cfg
        .recent_remotes
        .iter()
        .map(|r| r.label())
        .collect();
    assert_eq!(labels, ["ftp://bob@files.example:21"]);

    remote::fake::uninstall();
}

#[test]
fn the_connection_dialog_lists_the_servers_folders_to_pick_the_remote_path_from() {
    remote::fake::install(
        remote::fake::Server::new()
            .home("/home/ann")
            .dir("/home")
            .dir("/home/ann")
            .file("/home/ann/notes.txt", "notes\n")
            .file(&format!("/home/ann/{}.txt", "long-name-".repeat(20)), "")
            .dir("/home/ann/srv")
            .file("/home/ann/srv/a.txt", "one\n")
            .file("/home/ann/srv/b.txt", "two\n"),
    );
    let mut gui = Gui::start("sftp_browse", None);
    let remote_path = |gui: &Gui| gui.app.remote_dlg.as_ref().unwrap().remote_path.clone();

    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    assert!(
        !gui.widget(tr("btn.list_remote")).enabled,
        "nothing to list until the server and user are filled in"
    );
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.sign_in = SignIn::Agent;
    }
    // The agent hint makes the dialog taller, and a centered dialog moves to its new place a
    // frame later; clicking before then misses where the fonts wrap the hint to more lines.
    gui.frames(3);
    let width = |gui: &Gui| {
        gui.widget(tr("btn.connect")).rect.right()
            - gui.widget(tr("label.remote_protocol")).rect.left()
    };
    // Long hints wrap, and long names are cut short, rather than stretching the dialog across
    // the window.
    assert!(width(&gui) <= 610.0, "{} wide", width(&gui));

    // With no path typed, the list starts at the home folder, and the path field follows the
    // folder shown.
    gui.click(tr("btn.list_remote"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(remote_path(&gui), "/home/ann");
    assert!(gui.shows("srv") && gui.shows("notes.txt"));
    // The list is a chooser in the dialog's place, which comes back with what was chosen.
    assert!(!gui.shows(tr("btn.connect")));

    // Clicking a folder or a file picks it; double-clicking a folder opens it; *Up* goes back.
    gui.click("srv");
    assert_eq!(remote_path(&gui), "/home/ann/srv");
    assert!(gui.shows("notes.txt") && !gui.shows("a.txt"));
    gui.double_click("srv");
    assert_eq!(remote_path(&gui), "/home/ann/srv");
    assert!(gui.shows("a.txt") && !gui.shows("notes.txt"));
    gui.click("b.txt");
    assert_eq!(remote_path(&gui), "/home/ann/srv/b.txt");
    gui.click(tr("btn.remote_up"));
    assert_eq!(remote_path(&gui), "/home/ann");
    gui.double_click("srv");
    gui.click("a.txt");
    gui.click(tr("btn.ok"));
    assert!(gui.app.remote_dlg.as_ref().unwrap().browse.is_none());
    assert_eq!(remote_path(&gui), "/home/ann/srv/a.txt");
    assert!(width(&gui) <= 610.0, "{} wide after the list", width(&gui));
    gui.click(tr("btn.connect"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        std::fs::read_to_string(&gui.app.start_paths[0]).unwrap(),
        "one\n"
    );

    // A typed path opens the list at its folder, with the file picked; double-clicking a file
    // fetches it straight away.
    gui.app.start_remote_connect(RemoteTarget::Start(2));
    gui.frames(2);
    gui.app.remote_dlg.as_mut().unwrap().remote_path = "/home/ann/srv/b.txt".to_string();
    gui.frame();
    gui.click(tr("btn.list_remote"));
    assert_eq!(remote_path(&gui), "/home/ann/srv/b.txt");
    assert!(gui.shows("a.txt"));
    gui.click(tr("btn.remote_up"));
    // Long enough after the last click for the next two not to count as a triple-click.
    gui.time += 1.0;
    gui.click("notes.txt");
    gui.click("notes.txt");
    assert!(gui.app.remote_dlg.is_none());
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        std::fs::read_to_string(&gui.app.start_paths[2]).unwrap(),
        "notes\n"
    );

    remote::fake::uninstall();
}

/// *Connect* with no remote path named lists the server to choose from, and what is chosen
/// there is fetched without going back to the dialog; the path field then shows where the
/// copy it holds came from.
#[test]
fn connecting_without_a_remote_path_lists_the_server_and_fetches_what_is_chosen() {
    remote::fake::install(
        remote::fake::Server::new()
            .home("/home/ann")
            .dir("/home")
            .dir("/home/ann")
            .dir("/home/ann/srv")
            .file("/home/ann/srv/a.txt", "one\n"),
    );
    let mut gui = Gui::start("sftp_connect_then_choose", None);
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    assert!(
        gui.ctx.memory(|m| m.focused()).is_some(),
        "the keyboard starts in the first field to fill in"
    );
    assert!(!gui.widget(tr("btn.connect")).enabled, "no server yet");
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
    }
    gui.frame();
    gui.click(tr("btn.connect"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(gui.app.remote_load.is_none(), "nothing is fetched yet");
    assert!(gui.app.remote_dlg.as_ref().unwrap().browse.is_some());
    // The folder is opened in place, and the file picked inside it.
    gui.click(&trf("folder.expand", &[("name", "srv".to_string())]));
    gui.click("a.txt");
    gui.click(tr("btn.ok"));
    assert!(gui.app.remote_dlg.is_none(), "what was chosen is fetched");
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(
        std::fs::read_to_string(&gui.app.start_paths[0]).unwrap(),
        "one\n"
    );
    assert!(gui.shows("sftp://ann@example.com:22/home/ann/srv/a.txt"));

    // Cancelling the chooser opened that way comes back to the dialog, with nothing chosen.
    gui.app.start_remote_connect(RemoteTarget::Start(2));
    gui.frames(2);
    gui.click(tr("btn.connect"));
    gui.click(tr("btn.cancel"));
    let d = gui.app.remote_dlg.as_ref().unwrap();
    assert!(d.browse.is_none() && d.remote_path.is_empty());

    remote::fake::uninstall();
}

/// An address typed or pasted into the host field is taken apart into the fields it names.
#[test]
fn an_address_in_the_host_field_fills_in_the_other_fields() {
    let mut d = RemoteDialog::new(RemoteTarget::Start(0));
    d.host = "sftp://ann@build.example.com:2222/var/www".to_string();
    assert!(d.split_host());
    assert_eq!(
        (d.host.as_str(), d.port.as_str(), d.user.as_str()),
        ("build.example.com", "2222", "ann")
    );
    assert_eq!(d.remote_path, "/var/www");
    assert_eq!(d.protocol, remote::Protocol::Sftp);

    d.host = "bob@files.example".to_string();
    assert!(d.split_host());
    assert_eq!((d.host.as_str(), d.user.as_str()), ("files.example", "bob"));
    assert_eq!(
        d.port, "2222",
        "a port is kept unless the address names one"
    );

    d.host = "ftp://carol@files.example/pub".to_string();
    assert!(d.split_host());
    assert_eq!(d.protocol, remote::Protocol::Ftp);
    assert_eq!((d.port.as_str(), d.user.as_str()), ("21", "carol"));
    assert_eq!(d.remote_path, "/pub");

    // A plain host name, or an IPv6 address, is left as it is.
    for host in ["files.example", "::1", "not a://server"] {
        d.host = host.to_string();
        assert!(!d.split_host(), "{host}");
        assert_eq!(d.host, host);
    }
    // A connection with no user named is shown without one.
    let mut d = RemoteDialog::new(RemoteTarget::Start(0));
    d.host = "example.com".to_string();
    let conn = d.conn().unwrap();
    assert_eq!(remote::label(&conn, "/srv"), "sftp://example.com:22/srv");
}

#[test]
fn the_remote_chooser_keeps_its_size_and_place_whatever_it_lists() {
    let long = "x".repeat(150);
    let mut server = remote::fake::Server::new()
        .dir("/data")
        .dir("/data/empty")
        .dir("/data/few")
        .dir("/data/many");
    for name in ["a.txt", "b.txt", "c.txt"] {
        server = server.file(&format!("/data/few/{name}"), "x");
    }
    for i in 0..3000 {
        server = server.file(&format!("/data/many/{i:04}-{long}.txt"), "");
    }
    remote::fake::install(server);
    let mut gui = Gui::start("sftp_browse_size", None);
    let remote_path = |gui: &Gui| gui.app.remote_dlg.as_ref().unwrap().remote_path.clone();
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
        d.remote_path = "/data".to_string();
    }
    gui.frames(2);
    gui.click(tr("btn.list_remote"));
    gui.frames(3);

    // Where the chooser and its buttons are, which must not depend on what is listed.
    let place = |gui: &mut Gui| {
        gui.frames(3);
        let dialog = gui
            .ctx
            .memory(|m| m.area_rect(egui::Id::unique("remote_browse_dialog")))
            .expect("the chooser");
        (
            dialog,
            gui.widget(tr("btn.ok")).rect,
            gui.widget(tr("btn.cancel")).rect,
        )
    };
    let at_first = place(&mut gui);
    let (dialog, ok, _) = at_first;
    assert!(
        dialog.width() > 600.0 && dialog.height() > 500.0,
        "{dialog:?}"
    );
    assert!(
        dialog.contains_rect(ok) && ok.bottom() > dialog.bottom() - 40.0,
        "the buttons are at the bottom of the chooser: {ok:?} in {dialog:?}"
    );
    assert!(gui.shows("empty") && gui.shows("few") && gui.shows("many"));

    // Three entries, three thousand with names far wider than the chooser, and none.
    gui.double_click("few");
    assert!(gui.shows("a.txt") && gui.shows("c.txt"));
    assert_eq!(place(&mut gui), at_first, "with three entries");
    gui.click(tr("btn.remote_up"));
    gui.double_click("many");
    assert_eq!(remote_path(&gui), "/data/many");
    assert_eq!(place(&mut gui), at_first, "with three thousand entries");
    let rows: Vec<Rect> = gui
        .widgets
        .iter()
        .filter(|w| w.label.ends_with(".txt"))
        .map(|w| w.rect)
        .collect();
    assert!(
        rows.iter().all(|r| dialog.contains_rect(*r)),
        "long names are cut short inside the list"
    );
    assert!(
        (5..60).contains(&rows.len()),
        "only the rows in view are laid out: {}",
        rows.len()
    );

    // The arrow keys pick entries, scrolling to them; Backspace goes up; Enter opens a folder.
    let name = |i: usize| format!("{i:04}-{long}.txt");
    gui.key(Modifiers::NONE, Key::ArrowDown);
    gui.key(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(remote_path(&gui), format!("/data/many/{}", name(1)));
    gui.key(Modifiers::NONE, Key::End);
    assert_eq!(remote_path(&gui), format!("/data/many/{}", name(2999)));
    let last = gui.widget(&name(2999)).rect;
    assert!(dialog.contains_rect(last), "scrolled to: {last:?}");
    assert_eq!(place(&mut gui), at_first, "scrolled to the end");
    gui.key(Modifiers::NONE, Key::Backspace);
    assert_eq!(remote_path(&gui), "/data");
    gui.key(Modifiers::NONE, Key::ArrowDown);
    gui.key(Modifiers::NONE, Key::Enter);
    assert_eq!(remote_path(&gui), "/data/empty");
    assert!(gui.shows(tr("msg.remote_empty")));
    assert_eq!(place(&mut gui), at_first, "with no entries");

    // While a folder is being listed, the chooser says what it is waiting for, and for how
    // long: the server first, then the folder.
    {
        let b = gui
            .app
            .remote_dlg
            .as_ref()
            .unwrap()
            .browse
            .as_ref()
            .unwrap();
        let (stage, detail) = remote_browse_progress(b);
        assert_eq!(
            stage,
            trf(
                "msg.remote_connecting",
                &[("server", "sftp://ann@example.com:22".to_string())]
            )
        );
        assert!(detail.ends_with(" s"), "{detail}");
    }

    // A server that stops answering says so in the list, where *Retry* asks it again.
    remote::fake::install(remote::fake::Server::new().failing("connection lost"));
    gui.click(tr("cmd.refresh"));
    assert!(gui.shows_text("connection lost"));
    assert_eq!(place(&mut gui), at_first, "with an error");

    // Escape closes the chooser and puts the path back as it was; the dialog returns.
    gui.key(Modifiers::NONE, Key::Escape);
    let d = gui.app.remote_dlg.as_ref().expect("the dialog");
    assert!(d.browse.is_none());
    assert_eq!(d.remote_path, "/data");
    assert!(gui.shows(tr("btn.connect")));

    remote::fake::uninstall();
}

/// The chooser's list is a tree: a folder opens in place, listed when it is first opened.
/// Several entries can be selected, with Ctrl and Shift, and compared with each other: two or
/// three files, or two or three folders. Anything else says why it cannot be compared.
#[test]
fn the_remote_chooser_opens_folders_in_place_and_compares_what_is_selected() {
    use remote::EntryKind::{Dir, File, Link};
    assert_eq!(remote_selection_problem(&[]), Some("msg.remote_select_few"));
    assert_eq!(
        remote_selection_problem(&[File]),
        Some("msg.remote_select_few")
    );
    assert_eq!(remote_selection_problem(&[File, File]), None);
    assert_eq!(remote_selection_problem(&[File, File, File]), None);
    assert_eq!(remote_selection_problem(&[Dir, Dir]), None);
    assert_eq!(remote_selection_problem(&[Dir, Dir, Dir]), None);
    assert_eq!(remote_selection_problem(&[File, Link]), None);
    assert_eq!(
        remote_selection_problem(&[File, Dir]),
        Some("msg.remote_select_mixed")
    );
    assert_eq!(
        remote_selection_problem(&[Dir, Dir, File]),
        Some("msg.remote_select_mixed")
    );
    assert_eq!(
        remote_selection_problem(&[File; 4]),
        Some("msg.remote_select_many")
    );

    let server = || {
        remote::fake::Server::new()
            .dir("/data")
            .dir("/data/one")
            .dir("/data/one/sub")
            .file("/data/one/sub/deep.txt", "deep\n")
            .file("/data/one/inner.txt", "one\n")
            .dir("/data/two")
            .file("/data/two/inner.txt", "two\n")
            .dir("/data/zed")
            .file("/data/zed/inner.txt", "zed\n")
            .file("/data/w.txt", "w\n")
            .file("/data/x.txt", "x\n")
            .file("/data/y.txt", "y\n")
            .file("/data/z.txt", "z\n")
    };
    remote::fake::install(server());
    let mut gui = Gui::start("remote_tree_select", None);
    // Opens the chooser on `/data`, over `protocol`.
    let list = |gui: &mut Gui, protocol: remote::Protocol| {
        gui.app.start_remote_connect(RemoteTarget::Start(0));
        gui.frames(2);
        {
            let d = gui.app.remote_dlg.as_mut().unwrap();
            d.set_protocol(protocol);
            d.host = "example.com".to_string();
            d.user = "ann".to_string();
            d.remote_path = "/data".to_string();
        }
        gui.frames(2);
        gui.click(tr("btn.list_remote"));
        gui.frames(3);
    };
    fn browse(gui: &Gui) -> &RemoteBrowse {
        let d = gui.app.remote_dlg.as_ref().expect("the dialog");
        d.browse.as_ref().expect("the chooser")
    }
    let selected = |gui: &Gui| -> Vec<String> { browse(gui).selection.iter().cloned().collect() };
    let name = |key: &'static str, name: &str| trf(key, &[("name", name.to_string())]);
    let compare = tr("btn.remote_compare_selected");
    let says = |gui: &Gui, key: &'static str, count: usize| {
        gui.shows(&trf(key, &[("count", count.to_string())]))
    };

    list(&mut gui, remote::Protocol::Sftp);
    assert!(gui.shows("one") && gui.shows("two") && gui.shows("x.txt"));
    assert!(
        !gui.shows("inner.txt"),
        "only the folder asked for is listed"
    );
    assert!(browse(&gui).children.is_empty());

    // A folder opens in place, its entries under it and the rest of the list after them;
    // closing it hides them, and opening it again does not ask the server again.
    gui.click(&name("folder.expand", "one"));
    assert!(gui.shows("inner.txt") && gui.shows("sub") && gui.shows("x.txt"));
    assert!(
        !gui.shows("deep.txt"),
        "a folder inside it is not listed yet"
    );
    let shown: Vec<&str> = (browse(&gui).rows.iter())
        .map(|r| r.path.as_str())
        .collect();
    assert_eq!(
        shown[..4],
        [
            "/data/one",
            "/data/one/sub",
            "/data/one/inner.txt",
            "/data/two"
        ]
    );
    assert!(
        gui.widget("inner.txt").rect.left() >= gui.widget("x.txt").rect.left(),
        "rows are as wide as the list"
    );
    gui.click(&name("folder.expand", "sub"));
    assert!(gui.shows("deep.txt"));
    gui.click(&name("folder.collapse", "one"));
    assert!(!gui.shows("inner.txt") && !gui.shows("deep.txt") && gui.shows("x.txt"));
    remote::fake::install(remote::fake::Server::new().failing("connection lost"));
    gui.click(&name("folder.expand", "one"));
    assert!(gui.shows("inner.txt") && gui.shows("deep.txt"));
    assert!(!gui.shows_text("connection lost"));
    remote::fake::install(server());
    gui.click(&name("folder.collapse", "one"));

    // The keyboard opens and closes the folder it is on with Right and Left.
    gui.click("two");
    assert_eq!(selected(&gui), ["/data/two"]);
    gui.key(Modifiers::NONE, Key::ArrowRight);
    gui.frames(3);
    assert!(browse(&gui).open.contains("/data/two") && gui.shows("inner.txt"));
    gui.key(Modifiers::NONE, Key::ArrowRight);
    assert_eq!(selected(&gui), ["/data/two/inner.txt"], "into the folder");
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    assert_eq!(selected(&gui), ["/data/two"], "out to the folder");
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    gui.frames(2);
    assert!(!gui.shows("inner.txt"));

    // One entry cannot be compared, and the button says so.
    gui.click("x.txt");
    assert_eq!(selected(&gui), ["/data/x.txt"]);
    assert!(!gui.widget(compare).enabled);
    assert!(gui.shows(&remote_browse_hint()));
    assert!(gui.widget(tr("btn.ok")).enabled);

    // Ctrl-click adds an entry to what is selected, or takes it out: a file with a folder
    // cannot be compared.
    gui.modifiers = CMD;
    gui.click("one");
    assert_eq!(selected(&gui), ["/data/one", "/data/x.txt"]);
    assert!(!gui.widget(compare).enabled);
    assert!(says(&gui, "msg.remote_select_mixed", 2));
    assert!(
        gui.widget(tr("btn.ok")).enabled,
        "OK takes several, to compare with another folder"
    );
    gui.click("one");
    assert_eq!(selected(&gui), ["/data/x.txt"]);
    // Taking the last entry out leaves nothing selected, shown so, and the folder as the
    // path; putting it back selects it again.
    gui.click("x.txt");
    assert!(selected(&gui).is_empty());
    assert_eq!(gui.app.remote_dlg.as_ref().unwrap().remote_path, "/data");
    let shown_selected = |gui: &Gui| gui.widget("x.txt").toggled == Some(accesskit::Toggled::True);
    assert!(!shown_selected(&gui));
    gui.click("x.txt");
    assert_eq!(selected(&gui), ["/data/x.txt"]);
    assert_eq!(
        gui.app.remote_dlg.as_ref().unwrap().remote_path,
        "/data/x.txt"
    );
    assert!(shown_selected(&gui));

    // Shift-click selects a range, and so do the arrows with Shift: three files can be
    // compared, four cannot.
    gui.modifiers = Modifiers::NONE;
    gui.click("x.txt");
    gui.modifiers = Modifiers::SHIFT;
    gui.click("z.txt");
    assert_eq!(
        selected(&gui),
        ["/data/x.txt", "/data/y.txt", "/data/z.txt"]
    );
    assert!(gui.widget(compare).enabled);
    assert!(says(&gui, "msg.remote_selected", 3));
    gui.modifiers = CMD;
    gui.click("w.txt");
    assert_eq!(selected(&gui).len(), 4);
    assert!(!gui.widget(compare).enabled);
    assert!(says(&gui, "msg.remote_select_many", 4));
    gui.modifiers = Modifiers::NONE;
    gui.click("x.txt");
    gui.key(Modifiers::SHIFT, Key::ArrowDown);
    assert_eq!(selected(&gui), ["/data/x.txt", "/data/y.txt"]);
    assert!(says(&gui, "msg.remote_selected", 2));

    // Two files selected open as a file compare, each fetched from the server.
    gui.click(compare);
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(gui.app.remote_dlg.is_none() && gui.app.remote_load.is_none());
    assert_eq!(gui.app.tabs.len(), 1);
    let Content::Text(v) = gui.app.tabs[0].content.view() else {
        panic!("a file compare");
    };
    let texts: Vec<String> = (v.panes.iter()).map(|p| p.doc.lines.join("\n")).collect();
    assert_eq!(texts, ["x", "y"]);

    // Two folders selected open as a folder compare, here over FTP.
    list(&mut gui, remote::Protocol::Ftp);
    gui.click("one");
    gui.modifiers = CMD;
    gui.click("two");
    gui.modifiers = Modifiers::NONE;
    assert_eq!(selected(&gui), ["/data/one", "/data/two"]);
    assert!(gui.widget(compare).enabled);
    gui.click(compare);
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(gui.app.remote_dlg.is_none());
    assert_eq!(gui.app.tabs.len(), 2);
    assert!(matches!(gui.app.tabs[1].content.view(), Content::Folder(_)));

    // Three files open as a three-way compare.
    list(&mut gui, remote::Protocol::Sftp);
    gui.click("x.txt");
    gui.modifiers = Modifiers::SHIFT;
    gui.click("z.txt");
    gui.modifiers = Modifiers::NONE;
    gui.click(compare);
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(gui.app.tabs.len(), 3);
    let Content::Text(v) = gui.app.tabs[2].content.view() else {
        panic!("a three-way file compare");
    };
    assert_eq!(v.panes.len(), 3);

    // With *List folders without downloading files*, two SFTP folders selected are compared
    // from their listings.
    list(&mut gui, remote::Protocol::Sftp);
    gui.app.remote_dlg.as_mut().unwrap().list_folder = true;
    gui.click("one");
    gui.modifiers = CMD;
    gui.click("two");
    gui.modifiers = Modifiers::NONE;
    gui.click(compare);
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(gui.app.tabs.len(), 4);
    assert!(matches!(gui.app.tabs[3].content, Content::RemoteFolder(_)));

    // So are three: a file all three have opens as a three-way compare.
    list(&mut gui, remote::Protocol::Sftp);
    gui.app.remote_dlg.as_mut().unwrap().list_folder = true;
    gui.click("one");
    gui.modifiers = Modifiers::SHIFT;
    gui.click("zed");
    gui.modifiers = Modifiers::NONE;
    assert_eq!(selected(&gui), ["/data/one", "/data/two", "/data/zed"]);
    gui.click(compare);
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(gui.app.tabs.len(), 5);
    let Content::RemoteFolder(view) = &gui.app.tabs[4].content else {
        panic!("a comparison of the folders' listings");
    };
    assert_eq!(
        view.title(),
        ["one", "two", "zed"]
            .map(|name| format!("sftp://ann@example.com:22/data/{name}"))
            .join(" ↔ ")
    );
    // Only the first folder has `sub`.
    let only = ("side", tr("side.left").to_string());
    assert!(gui.shows(&trf("status.only", &[only])));
    gui.click("inner.txt");
    gui.click(tr("remote_compare.verify_selected"));
    gui.settle();
    assert!(gui.shows(tr("remote_compare.content_different")));
    gui.click(tr("remote_compare.open"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(gui.app.tabs.len(), 6);
    let Content::Text(v) = gui.app.tabs[5].content.view() else {
        panic!("a three-way file compare");
    };
    let texts: Vec<String> = (v.panes.iter()).map(|p| p.doc.lines.join("\n")).collect();
    assert_eq!(texts, ["one", "two", "zed"]);

    // What was fetched and cannot be compared after all (a link that was a folder, selected
    // with a file) comes back to the chooser, which says why, and keeps no copy of it.
    list(&mut gui, remote::Protocol::Sftp);
    let dialog = gui.app.remote_dlg.take().expect("the dialog");
    let conn = dialog.conn().expect("a connection");
    let never = std::sync::atomic::AtomicBool::new(false);
    let paths = vec!["/data/x.txt".to_string(), "/data/one".to_string()];
    let fetched: Vec<remote::Fetched> = (paths.iter())
        .map(|path| remote::fetch(&conn, path, &never).unwrap())
        .collect();
    let staged = gui.app.pending_remote.len();
    gui.app
        .compare_remote_selection(conn, paths, fetched, Some(dialog));
    gui.frames(2);
    let count = ("count", "2".to_string());
    assert_eq!(
        gui.errors(),
        [trf("msg.remote_select_mixed", &[count])],
        "why it cannot be compared"
    );
    assert_eq!(gui.app.tabs.len(), 6);
    assert_eq!(gui.app.pending_remote.len(), staged);
    let d = gui.app.remote_dlg.as_ref().expect("the dialog is back");
    assert!(d.browse.is_some(), "with its chooser");

    // Any number of entries, files and folders together, ticked with their check boxes:
    // *OK* fetches only those, as a copy of the folder shown, into the path field, to compare
    // with another folder; here a local one.
    gui.app.start_paths = Default::default();
    gui.app.toasts.clear();
    list(&mut gui, remote::Protocol::Sftp);
    let tick = |gui: &mut Gui, name: &str| {
        gui.click_a(
            accesskit::Role::CheckBox,
            &trf("label.remote_tick", &[("name", name.to_string())]),
        )
    };
    for name in ["one", "w.txt", "x.txt", "y.txt", "z.txt"] {
        tick(&mut gui, name);
    }
    assert_eq!(selected(&gui).len(), 5);
    assert!(says(&gui, "msg.remote_select_many", 5));
    assert!(
        !gui.widget(compare).enabled,
        "with each other, three at most"
    );
    tick(&mut gui, "w.txt");
    assert_eq!(
        selected(&gui).len(),
        4,
        "a check box takes its entry out too"
    );
    tick(&mut gui, "w.txt");
    gui.click(tr("btn.ok"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert!(gui.app.remote_dlg.is_none());
    let copy = PathBuf::from(&gui.app.start_paths[0]);
    let mut fetched: Vec<String> = walkdir::WalkDir::new(&copy)
        .min_depth(1)
        .into_iter()
        .map(|e| {
            let e = e.unwrap();
            let rel = e.path().strip_prefix(&copy).unwrap();
            rel.to_string_lossy().replace('\\', "/")
        })
        .collect();
    fetched.sort();
    assert_eq!(
        fetched,
        [
            "one",
            "one/inner.txt",
            "one/sub",
            "one/sub/deep.txt",
            "w.txt",
            "x.txt",
            "y.txt",
            "z.txt"
        ],
        "only what was ticked"
    );
    let local = tempfile::tempdir().unwrap();
    for (file, text) in [("x.txt", "x\n"), ("y.txt", "changed\n"), ("extra.txt", "!")] {
        std::fs::write(local.path().join(file), text).unwrap();
    }
    gui.app.start_paths[2] = local.path().display().to_string();
    let before = gui.app.tabs.len();
    gui.app.submit_start();
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(gui.app.tabs.len(), before + 1);
    let Content::Folder(v) = gui.app.tabs[before].content.view() else {
        panic!("a folder compare");
    };
    assert!(v.is_remote_side(0));
    // Only what was ticked, on both sides: not what else the local folder holds.
    assert!(gui.shows("x.txt") && gui.shows("y.txt") && gui.shows("one"));
    assert!(!gui.shows("extra.txt"));

    // A folder ticked ticks what it holds, those listed only later too; taking one out of it
    // unticks the folder and keeps what is beside it ticked.
    list(&mut gui, remote::Protocol::Sftp);
    let ticked = |gui: &Gui, name: &str| {
        let label = trf("label.remote_tick", &[("name", name.to_string())]);
        gui.widget(&label).toggled == Some(accesskit::Toggled::True)
    };
    gui.click(&name("folder.expand", "one"));
    tick(&mut gui, "one");
    assert!(ticked(&gui, "one") && ticked(&gui, "inner.txt") && ticked(&gui, "sub"));
    assert!(!ticked(&gui, "two") && !ticked(&gui, "x.txt"));
    gui.click(&name("folder.expand", "sub"));
    assert!(
        ticked(&gui, "deep.txt"),
        "listed after the folder was ticked"
    );
    assert_eq!(
        selected(&gui),
        ["/data/one"],
        "the folder stands for what it holds"
    );
    tick(&mut gui, "deep.txt");
    assert!(!ticked(&gui, "one") && !ticked(&gui, "sub") && !ticked(&gui, "deep.txt"));
    assert!(ticked(&gui, "inner.txt"));
    assert_eq!(selected(&gui), ["/data/one/inner.txt"]);
    // Closing the folder keeps what is ticked in it: still counted, and shown again on opening.
    gui.click(&name("folder.collapse", "one"));
    assert!(!gui.shows("inner.txt"));
    assert_eq!(selected(&gui), ["/data/one/inner.txt"]);
    gui.modifiers = CMD;
    gui.click("x.txt");
    gui.modifiers = Modifiers::NONE;
    assert!(
        says(&gui, "msg.remote_selected", 2),
        "one in a folder closed counts"
    );
    gui.click(&name("folder.expand", "one"));
    assert!(ticked(&gui, "inner.txt"));
    tick(&mut gui, "x.txt");
    // Ticking the folder again takes in what was ticked inside it.
    tick(&mut gui, "one");
    assert_eq!(selected(&gui), ["/data/one"]);
    assert!(ticked(&gui, "deep.txt"));
    tick(&mut gui, "one");
    assert!(selected(&gui).is_empty() && !ticked(&gui, "inner.txt"));
    // In a folder of more entries than are listed, one cannot be left out: the list says so,
    // and the folder stays ticked.
    tick(&mut gui, "one");
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        let b = d.browse.as_mut().unwrap();
        if let Some(Ok(l)) = b.children.get_mut("/data/one") {
            l.truncated = true;
        }
        b.retree();
    }
    gui.frames(2);
    tick(&mut gui, "inner.txt");
    assert_eq!(selected(&gui), ["/data/one"]);
    let one = ("name", "one".to_string());
    assert!(gui.shows_text(&trf("msg.remote_untick_truncated", &[one])));
    tick(&mut gui, "one");
    assert!(selected(&gui).is_empty());

    // Entries ticked inside a folder opened in place: the copy is rooted at that folder, the
    // deepest they share, not at the one shown, so they pair with a local copy of it.
    gui.app.start_paths = Default::default();
    list(&mut gui, remote::Protocol::Sftp);
    gui.click(&name("folder.expand", "one"));
    tick(&mut gui, "sub");
    tick(&mut gui, "inner.txt");
    gui.click(tr("btn.ok"));
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let copy = PathBuf::from(&gui.app.start_paths[0]);
    assert_eq!(copy.file_name().unwrap(), "one");
    assert!(copy.join("inner.txt").is_file() && copy.join("sub/deep.txt").is_file());
    let local = tempfile::tempdir().unwrap();
    std::fs::write(local.path().join("inner.txt"), "one\n").unwrap();
    std::fs::write(local.path().join("unticked.txt"), "!").unwrap();
    gui.app.start_paths[2] = local.path().display().to_string();
    // Compared with what was ticked in `sub`, though the folder options say no subfolders.
    gui.app.cfg.folder.recursive = false;
    let before = gui.app.tabs.len();
    gui.app.submit_start();
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let Content::Folder(v) = gui.app.tabs[before].content.view() else {
        panic!("a folder compare");
    };
    let items = &v.items;
    assert!(
        items.iter().any(|it| it.rel_path() == "sub/deep.txt"),
        "a ticked folder's files are compared"
    );
    let inner = items
        .iter()
        .find(|it| it.name == "inner.txt")
        .expect("inner.txt");
    assert_eq!(
        inner.exists[..2],
        [true, true],
        "paired with the local inner.txt"
    );
    assert!(!items.iter().any(|it| it.name == "unticked.txt"));

    remote::fake::uninstall();
}

#[test]
fn the_connection_dialogs_advanced_settings_reach_the_connection() {
    let mut gui = Gui::start("remote_advanced", None);
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
    }
    gui.frame();
    assert!(!gui.shows(tr("label.remote_proxy")), "folded away at first");
    gui.click(tr("label.remote_advanced"));
    gui.frames(2);
    assert!(gui.shows(tr("label.remote_proxy")));
    assert!(!gui.shows(tr("label.remote_active")), "not over SFTP");
    assert!(
        !gui.shows(tr("label.remote_proxy_password")),
        "no proxy yet"
    );

    let conn = |gui: &Gui| gui.app.remote_dlg.as_ref().unwrap().conn();
    gui.app.remote_dlg.as_mut().unwrap().proxy = "ftp://proxy:21".to_string();
    gui.frame();
    assert!(conn(&gui).is_none(), "not a proxy");
    assert!(gui.shows_text("Not a proxy address"));
    gui.app.remote_dlg.as_mut().unwrap().proxy = "socks5://bob:pw@proxy:1080".to_string();
    gui.frame();
    let proxy = conn(&gui).unwrap().options.proxy.unwrap();
    assert_eq!(proxy.password.as_deref(), Some("pw"));
    assert_eq!(proxy.url(), "socks5://bob@proxy:1080", "shown without it");
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.proxy = "socks5://bob@proxy:1080".to_string();
        d.proxy_password = "pw".to_string();
        d.active = true;
        d.client_cert = "/keys/me.pem".to_string();
    }
    gui.frame();
    assert!(gui.shows(tr("label.remote_proxy_password")));
    let options = conn(&gui).unwrap().options;
    let proxy = options.proxy.unwrap();
    assert_eq!(proxy.password.as_deref(), Some("pw"));
    assert_eq!(proxy.url(), "socks5://bob@proxy:1080");
    assert!(
        !options.active && options.client_cert.is_none(),
        "neither over SFTP"
    );

    gui.app
        .remote_dlg
        .as_mut()
        .unwrap()
        .set_protocol(remote::Protocol::Ftps);
    gui.frames(2);
    assert!(gui.shows(tr("label.remote_active")) && gui.shows(tr("label.remote_client_cert")));
    let options = conn(&gui).unwrap().options;
    assert!(options.active);
    assert_eq!(options.client_cert, Some(PathBuf::from("/keys/me.pem")));
}

#[test]
fn a_servers_sign_in_questions_are_asked_in_a_window_until_answered_declined_or_stopped() {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let mut gui = Gui::start("ssh_ask", None);
    let (ask, rx) = asker(&gui.ctx);
    gui.app.asks = Some(rx);
    let challenge = remote::Challenge {
        server: "example.com:22".into(),
        name: "Two-step sign-in".into(),
        instructions: "Open your authenticator.".into(),
        prompts: vec![
            remote::Prompt {
                text: "Code: ".into(),
                echo: false,
            },
            remote::Prompt {
                text: "Device: ".into(),
                echo: true,
            },
        ],
    };
    let asking = |cancel: Arc<AtomicBool>| {
        let (ask, challenge) = (ask.clone(), challenge.clone());
        std::thread::spawn(move || ask(&challenge, &cancel))
    };
    let shown = |gui: &Gui| gui.shows_text("Open your authenticator.");

    // The window's own thread is never kept waiting for itself.
    assert_eq!(ask(&challenge, &AtomicBool::new(false)), None);
    gui.frames(2);
    assert!(!shown(&gui));

    // The first field has the keyboard, and the answers come back in order.
    let answered = asking(Arc::default());
    gui.wait_until("the questions", shown);
    assert!(gui.shows_text("example.com:22") && gui.shows_text("Two-step sign-in"));
    gui.type_text("123456");
    gui.tab(false);
    gui.type_text("phone");
    gui.click(tr("btn.ok"));
    let got = answered.join().unwrap();
    assert_eq!(
        got.as_ref()
            .map(|v| v.iter().map(|s| s.as_str()).collect::<Vec<_>>()),
        Some(vec!["123456", "phone"])
    );
    gui.frames(2);
    assert!(!shown(&gui));

    let declined = asking(Arc::default());
    gui.wait_until("the questions", shown);
    gui.click(tr("btn.cancel"));
    assert_eq!(declined.join().unwrap(), None);

    // A connection stopped while asking takes its window with it.
    let cancel = Arc::new(AtomicBool::new(false));
    let stopped = asking(cancel.clone());
    gui.wait_until("the questions", shown);
    cancel.store(true, Ordering::Relaxed);
    assert_eq!(stopped.join().unwrap(), None);
    gui.wait_until("the window closed", |g| !shown(g));
}

#[test]
fn listing_an_untrusted_server_asks_to_trust_it_and_a_changed_field_closes_the_list() {
    remote::fake::install(
        remote::fake::Server::new()
            .home("/srv")
            .dir("/srv")
            .file("/srv/a.txt", "a")
            .unknown_host(),
    );
    let mut gui = Gui::start("sftp_browse_unknown_host", None);
    gui.app.start_remote_connect(RemoteTarget::Start(0));
    gui.frames(2);
    {
        let d = gui.app.remote_dlg.as_mut().unwrap();
        d.host = "example.com".to_string();
        d.user = "ann".to_string();
    }
    gui.frame();

    // A server not trusted yet asks first, then lists once trusted, back in the dialog.
    gui.click(tr("btn.list_remote"));
    assert!(gui.app.host_prompt.is_some());
    assert!(gui.app.remote_dlg.is_none());
    gui.click(tr("btn.trust_connect"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let d = gui.app.remote_dlg.as_ref().unwrap();
    assert!(d.browse.is_some());
    assert_eq!(d.remote_path, "/srv");
    assert!(gui.shows("a.txt"));

    // Signing in as someone else closes the list made with the old connection.
    gui.app.remote_dlg.as_mut().unwrap().user = "bob".to_string();
    // A frame to close the list, and one for the dialog, now shorter, to center again.
    gui.frames(2);
    assert!(gui.app.remote_dlg.as_ref().unwrap().browse.is_none());
    assert!(!gui.shows("a.txt"));

    // A connection that fails says so in the list, leaving the dialog as it was.
    remote::fake::install(remote::fake::Server::new().failing("connection refused"));
    gui.click(tr("btn.list_remote"));
    assert!(gui.shows_text("connection refused"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(gui.app.remote_dlg.as_ref().unwrap().user, "bob");

    remote::fake::uninstall();
}

#[test]
fn saving_in_all_differences_repacks_the_archives_it_touched() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let make_zip = |path: &Path, content: &str| {
        let mut zw = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zw.start_file("a.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zw, content.as_bytes()).unwrap();
        zw.finish().unwrap();
    };
    let left_zip = d.join("left.zip");
    let right_zip = d.join("right.zip");
    make_zip(&left_zip, "left\n");
    make_zip(&right_zip, "right\n");

    let mut gui = Gui::start(
        "archive_all_diffs_repacks",
        compare(&[left_zip.clone(), right_zip.clone()]),
    );
    gui.settle();
    gui.app.run(Cmd::AllDiffs, &gui.ctx);
    gui.settle();
    assert!(matches!(gui.app.tabs[1].content, Content::Diffs(_)));

    // Edit and save from "All differences" rather than a file tab opened from the folder;
    // this must repack `right.zip` too (see `App::refresh_saved_folders`).
    gui.app.run(Cmd::FirstDiff, &gui.ctx);
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.settle();

    let repacked = archive::extract_to_temp(&right_zip).unwrap();
    assert_eq!(read(&repacked.path().join("a.txt")), "left\n");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn the_file_compare_below_the_folder_list_is_shown_and_hidden_from_the_toolbar_and_keyboard() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("left/a.txt", "one\n"), ("right/a.txt", "two\n")]);
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("file_pane_toggle", compare_folders(&roots));
    assert!(!gui.app.cfg.folder_file_pane);

    gui.click(tr("view.folder_file_pane"));
    assert!(gui.app.cfg.folder_file_pane);
    gui.click("a.txt");
    let start = Instant::now();
    while !matches!(&gui.app.tabs[0].content, Content::Folder(f) if f.docked().is_some()) {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "a.txt was never docked"
        );
        std::thread::sleep(Duration::from_millis(5));
        gui.frame();
    }

    gui.key(ALT, Key::P);
    assert!(!gui.app.cfg.folder_file_pane);
    assert!(matches!(&gui.app.tabs[0].content, Content::Folder(f) if f.docked().is_none()));
    gui.key(ALT, Key::P);
    assert!(gui.app.cfg.folder_file_pane);
}

#[test]
fn tabs_switch_and_ask_before_closing_with_unsaved_changes() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a1.txt", "x\n1\n"),
            ("a2.txt", "x\n2\n"),
            ("left/b.txt", "y\n1\n"),
            ("right/b.txt", "y\n2\n"),
        ],
    );
    let mut gui = Gui::start("tabs", compare(&[d.join("a1.txt"), d.join("a2.txt")]));
    gui.drop_files(&[d.join("left/b.txt"), d.join("right/b.txt")]);
    assert_eq!(gui.app.tabs.len(), 2);
    assert_eq!(gui.app.active, 1);
    gui.key(Modifiers::CTRL, Key::Tab);
    assert_eq!(gui.app.active, 0);
    // Strip shows basename (+ folder when sides share the name).
    gui.click("b.txt · left ↔ right");
    assert_eq!(gui.app.active, 1);

    gui.key(ALT, Key::ArrowDown);
    gui.key(ALT, Key::ArrowRight);
    gui.click(tr("tab.switcher"));
    let dirty = format!("b.txt · left ↔ right · {}", tr("dlg.unsaved"));
    assert!(gui.shows(&dirty));
    gui.click(&dirty);
    gui.key(CMD, Key::W);
    assert!(gui.shows(tr("dlg.unsaved")));
    gui.click(tr("btn.cancel"));
    assert_eq!(gui.app.tabs.len(), 2);
    gui.key(CMD, Key::W);
    gui.click(tr("btn.discard"));
    assert_eq!(gui.app.tabs.len(), 1);
    assert_eq!(read(&d.join("right/b.txt")), "y\n2\n");

    gui.key(ALT, Key::ArrowDown);
    gui.key(ALT, Key::ArrowRight);
    gui.key(CMD, Key::W);
    gui.click(tr("btn.save"));
    assert!(gui.app.tabs.is_empty());
    assert_eq!(read(&d.join("a2.txt")), "x\n1\n");
}

#[test]
fn copying_into_a_locked_side_is_disabled_and_says_why() {
    use crate::ui::commands::Cmd;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "one\nleft\n"),
            ("o.txt", "one\n"),
            ("b.txt", "one\nright\n"),
        ],
    );
    let mut gui = Gui::start(
        "copy_locked",
        Some(OpenRequest {
            paths: vec![d.join("a.txt"), d.join("b.txt")],
            read_only: vec![false, true],
            ..Default::default()
        }),
    );
    let tip = |c: Cmd| c.tip();
    assert!(!gui.widget(&tip(Cmd::CopyRight)).enabled);
    assert!(!gui.widget(&tip(Cmd::CopyAllRight)).enabled);
    assert!(gui.widget(&tip(Cmd::CopyLeft)).enabled);
    assert!(gui.widget(&tip(Cmd::CopyAllLeft)).enabled);
    // Unlocked, it can be copied into again.
    if let Content::Text(v) = &mut gui.app.tabs[0].content {
        v.panes[1].doc.read_only = false;
    }
    gui.settle();
    assert!(gui.widget(&tip(Cmd::CopyRight)).enabled);

    // A 3-way merge copies into the middle; its copy-all and auto-merge tips give their keys.
    gui.key(CMD, Key::W);
    gui.app.open(OpenRequest {
        paths: vec![d.join("a.txt"), d.join("o.txt"), d.join("b.txt")],
        read_only: vec![false, true, false],
        ..Default::default()
    });
    gui.settle();
    let all_left =
        crate::ui::widgets::with_key(tr("cmd.copy_all_from_left"), Cmd::CopyAllRight.key());
    assert!(!gui.widget(tr("cmd.copy_from_left")).enabled);
    assert!(!gui.widget(&all_left).enabled);
    assert!(!gui.widget(tr("cmd.auto_merge")).enabled);
}

/// The captions of a toolbar's groups stand on one line, in the middle of the buttons beside
/// them: *Compare* and *Copy*, with a "p" and a "y", sat higher than *Edit* and *View*.
#[test]
fn toolbar_captions_stand_on_one_line_in_every_language() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\n2\n")]);
    for lang in i18n::languages().iter().map(|l| l.code.clone()) {
        let cfg = Config {
            language: lang.clone(),
            ..config()
        };
        let open = compare(&[d.join("a.txt"), d.join("b.txt")]);
        let mut gui = Gui::with_config("toolbar_captions", cfg, open);
        // Wide enough for the captions in any language.
        gui.screen.x = 1900.0;
        gui.settle();
        let row = gui.widget(&Cmd::FirstDiff.tip()).rect;
        let names = [
            "toolbar.differences",
            "compare.profile",
            "toolbar.copy",
            "menu.edit",
            "menu.view",
        ];
        // The menus above have the same names.
        let captions: Vec<(String, f32, f32)> = gui
            .shapes
            .iter()
            .filter_map(|shape| {
                let egui::Shape::Text(t) = &shape.shape else {
                    return None;
                };
                let line = t.galley.rows.first()?;
                let baseline = t.pos.y + line.pos.y + line.row.glyphs.first()?.pos.y;
                (names.iter().any(|k| t.galley.text() == tr(k)) && row.y_range().contains(baseline))
                    .then(|| {
                        let middle = t.pos.y + t.galley.mesh_bounds.center().y;
                        (t.galley.text().to_string(), baseline, middle)
                    })
            })
            .collect();
        assert_eq!(captions.len(), names.len(), "{lang}: {captions:?}");
        for (name, baseline, middle) in &captions {
            assert!(
                (baseline - captions[0].1).abs() < 0.01,
                "{lang}: {name} is not on the line of the others: {captions:?}"
            );
            // A letter with a tail, such as the "p", moves the middle down by half of it: by 2
            // points in the font of Ubuntu.
            assert!(
                (middle - row.center().y).abs() < 3.0,
                "{lang}: {name} is not in the middle of {row:?}: {captions:?}"
            );
        }
    }
}

/// A three-way merge calls its middle the base when it is the common ancestor, keeps conflict
/// navigation with the other navigation, offers to take only a side that would change the
/// result, and says where the result is saved and whether it is.
#[test]
fn a_merge_names_its_base_and_says_where_the_result_goes() {
    use crate::ui::commands::Cmd;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("mine.txt", "a\nB\nc\nd\ne\n"),
            ("base.txt", "a\nb\nc\nd\ne\n"),
            ("theirs.txt", "a\nb\nc\nD\ne\n"),
        ],
    );
    let mut gui = Gui::start(
        "merge_base",
        compare(&[d.join("mine.txt"), d.join("base.txt"), d.join("theirs.txt")]),
    );
    let chips = |gui: &Gui| -> Vec<String> {
        gui.widgets
            .iter()
            .filter(|w| {
                [
                    tr("side.left"),
                    tr("side.middle"),
                    tr("side.base"),
                    tr("side.right"),
                ]
                .contains(&w.label.as_str())
            })
            .filter(|w| w.role != accesskit::Role::TextRun)
            .map(|w| w.label.clone())
            .collect()
    };
    let shown = chips(&gui);
    assert!(shown.contains(&tr("side.base").to_string()), "{shown:?}");
    assert!(!shown.contains(&tr("side.middle").to_string()), "{shown:?}");

    // Conflict navigation is among the Differences tools, before the copies of the Merge group.
    let next_conflict = gui.widget(&Cmd::NextConflict.tip()).rect;
    let last = gui.widget(&Cmd::LastDiff.tip()).rect;
    let copy = gui.widget(tr("cmd.copy_from_left")).rect;
    assert!(last.right() <= next_conflict.left() && next_conflict.right() <= copy.left());

    // Only the left changed in the first difference: the base already has the right's lines.
    let saves = trf("merge.saved_to", &[("file", "base.txt".into())]);
    assert!(gui.shows(&saves), "{}", gui.describe());
    // Clear of the button beside it, in a window that cuts it short as well.
    let wide = gui.screen.x;
    for width in [wide, 800.0, 700.0] {
        gui.screen.x = width;
        gui.settle();
        let (text, button) = (
            gui.widget(&saves).rect,
            gui.widget(tr("merge.finalize")).rect,
        );
        let gap = button.left() - text.right();
        assert!((8.0..=14.0).contains(&gap), "{gap} at {width}");
    }
    gui.screen.x = wide;
    gui.settle();
    assert!(gui.widget(tr("merge.take_left")).enabled);
    assert!(!gui.widget(tr("merge.take_right")).enabled);
    gui.click(tr("merge.take_left"));
    assert_eq!(gui.text_view().panes[1].doc.lines[1], "B");
    assert!(!gui.widget(tr("merge.take_left")).enabled);
    assert!(gui.shows(&trf("merge.unsaved_to", &[("file", "base.txt".into())])));
    save_merge_result(&mut gui);
    // The change of the right is not in it.
    let lacks = trf("merge.missing_changes_one", &[("n", "1".into())]);
    assert!(gui.shows(&lacks), "{}", gui.describe());
    assert_eq!(read(&d.join("base.txt")), "a\nb\nc\nd\ne\n");
    gui.click(tr("merge.finalize_anyway"));
    assert!(!gui.shows(&lacks));
    assert!(gui.shows(&trf("merge.finalized_to", &[("file", "base.txt".into())])));
    assert_eq!(read(&d.join("base.txt")), "a\nB\nc\nd\ne\n");

    // Its report calls the middle the base too.
    let job = gui
        .text_view()
        .html_report_job("", crate::core::report::ReportDetail::default());
    let html = job();
    assert!(
        html.contains(&format!("<b>{}</b>", tr("side.base"))),
        "{html}"
    );
    assert_eq!(crate::core::report::side_name(1, 3), tr("side.base"));
}

/// *Finalize merge* says when changes without a conflict are missing. *Add them* puts them in and
/// leaves the conflict as it was decided, *Cancel* changes nothing, and *Verify* says it too.
#[test]
fn finalizing_a_merge_offers_to_add_what_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let base = "a\nb\nc\nd\ne\nf\ng\n";
    write(
        d,
        &[
            ("mine.txt", "a\nmine\nc\nd\nM\nf\ng\n"),
            ("base.txt", base),
            ("theirs.txt", "a\ntheirs\nc\nd\ne\nf\nT\n"),
        ],
    );
    let mut gui = Gui::start(
        "merge_missing",
        compare(&[d.join("mine.txt"), d.join("base.txt"), d.join("theirs.txt")]),
    );
    gui.click(tr("merge.next_conflict"));
    gui.click(tr("merge.take_left"));
    let lacks = trf("merge.missing_changes", &[("n", "2".into())]);
    gui.click(tr("merge.verify"));
    assert!(
        gui.shows(&format!("{lacks} · {}", tr("merge.syntax_not_checked"))),
        "{}",
        gui.describe()
    );
    gui.click(tr("btn.close"));
    save_merge_result(&mut gui);
    assert!(gui.shows(&lacks), "{}", gui.describe());
    gui.click(tr("btn.cancel"));
    assert!(!gui.shows(&lacks));
    assert_eq!(gui.text_view().panes[1].doc.lines[4], "e");
    save_merge_result(&mut gui);
    gui.click(tr("merge.add_missing"));
    assert!(!gui.shows(&lacks));
    let merged = ["a", "mine", "c", "d", "M", "f", "T"];
    assert_eq!(gui.text_view().panes[1].doc.lines, merged);
    assert_eq!(read(&d.join("base.txt")), base, "saved without being asked");
    save_merge_result(&mut gui);
    assert!(gui.shows(&trf("merge.finalized_to", &[("file", "base.txt".into())])));
    assert_eq!(read(&d.join("base.txt")), "a\nmine\nc\nd\nM\nf\nT\n");
}

/// A conflict file with the base's text calls its middle the base; one without it (diff2
/// style), whose middle holds only the common lines, calls it the middle.
#[test]
fn a_conflict_file_calls_its_middle_the_base_only_when_it_has_one() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            (
                "diff3.txt",
                "a\n<<<<<<< ours\nmine\n||||||| base\nbase\n=======\ntheirs\n>>>>>>> theirs\nz\n",
            ),
            (
                "diff2.txt",
                "a\n<<<<<<< ours\nmine\n=======\ntheirs\n>>>>>>> theirs\nz\n",
            ),
        ],
    );
    let mut gui = Gui::start("conflict_base", compare(&[d.join("diff3.txt")]));
    assert!(gui.text_view().middle_is_base);
    assert!(gui.shows(tr("side.base")));
    gui.app.open(OpenRequest {
        paths: vec![d.join("diff2.txt")],
        ..Default::default()
    });
    gui.settle();
    assert!(!gui.text_view().middle_is_base);
    assert!(gui.shows(tr("side.middle")));
    let html = gui
        .text_view()
        .html_report_job("", crate::core::report::ReportDetail::default())();
    assert!(
        html.contains(&format!("<b>{}</b>", tr("side.middle"))),
        "{html}"
    );
}

/// The drawer's Changes list names each difference by its lines and what changed, and goes to
/// the one chosen; the pane headers say whether each side can be typed into and has changes.
#[test]
fn the_changes_list_goes_to_a_difference_and_headers_tell_each_sides_state() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "a\nb\nc\nd\ne\nf\ng\n"),
            ("b.txt", "a\nB\nc\nd\nnew\ne\ng\n"),
        ],
    );
    let mut gui = Gui::start("changes_list", compare(&[d.join("a.txt"), d.join("b.txt")]));
    let first = gui.text_view().cur_block;
    press(&mut gui, crate::ui::commands::Cmd::ToggleOutline);
    let added = format!("new, — ↔ 5, {}", tr("changes.added"));
    let removed = format!("f, 6 ↔ —, {}", tr("changes.removed"));
    let changed = format!("B, 2 ↔ 2, {}", tr("changes.changed"));
    assert!(gui.shows(&changed), "{}", gui.describe());
    assert!(gui.shows(&removed));
    gui.click(&added);
    let v = gui.text_view();
    assert_ne!(v.cur_block, first);
    let b = &v.diff.blocks[v.cur_block.unwrap()];
    assert!(b.ranges[0].is_empty() && b.ranges[1] == (4..5));
    let list = gui.widgets.iter().find(|w| w.role == accesskit::Role::Tree);
    assert_eq!(list.unwrap().label, "Outline: new");

    // Both sides are writable; a locked one says so in its header, and so does a changed one.
    let writable = gui
        .widgets
        .iter()
        .filter(|w| w.role == accesskit::Role::Label && w.label == tr("label.writable"))
        .count();
    assert_eq!(writable, 2);
    if let Content::Text(v) = &mut gui.app.tabs[0].content {
        v.panes[0].doc.read_only = true;
        v.panes[1].doc.modified = true;
    }
    gui.settle();
    assert!(gui.shows(tr("label.read_only")));
    assert!(gui.shows(tr("label.modified")));
}

/// The connector band, the location pane and the line height follow the Options.
#[test]
fn the_text_compare_sizes_follow_the_options() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[("a.txt", "1\nx\n3\nx\n5\n"), ("b.txt", "1\ny\n3\ny\n5\n")],
    );
    let geometry = |cfg: crate::config::Config| {
        let mut gui = Gui::with_config(
            "text_sizes",
            cfg,
            compare(&[d.join("a.txt"), d.join("b.txt")]),
        );
        gui.settle();
        // The copy arrows sit at the two edges of the band between the panes, on the first
        // line of each difference, two lines apart.
        let arrows = |label: &str| -> Vec<Rect> {
            gui.widgets
                .iter()
                .filter(|w| w.label == label)
                .map(|w| w.rect)
                .collect()
        };
        let (to_right, to_left) = (arrows(tr("cmd.copy_right")), arrows(tr("cmd.copy_left")));
        assert_eq!(
            (to_right.len(), to_left.len()),
            (2, 2),
            "{}",
            gui.describe()
        );
        (
            to_left[0].right() - to_right[0].left(),
            to_right[1].center().y - to_right[0].center().y,
        )
    };
    let (band, apart) = geometry(config());
    let mut wide = config();
    wide.connector_width = 100.0;
    wide.line_spacing = 8.0;
    let (wider, further) = geometry(wide);
    assert_eq!(wider - band, 44.0);
    assert_eq!(further - apart, 16.0);
}

/// Stepping a file tab of a folder comparison on to the next file keeps the tab's pin and its
/// recovery choice.
#[test]
fn stepping_a_pinned_file_tab_keeps_it_pinned() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/one.txt", "one\nleft\n"),
            ("right/one.txt", "one\nright\n"),
            ("left/two.txt", "two\nleft\n"),
            ("right/two.txt", "two\nright\n"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("pinned_step", compare_folders(&roots));
    gui.click("one.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert_eq!(gui.app.tabs.len(), 2);
    gui.app.toggle_pin(1);
    gui.app.tabs[0].no_recovery = true;
    assert_eq!(gui.app.active, 0);
    gui.key(ALT, Key::ArrowDown);
    gui.key(ALT, Key::ArrowDown);
    gui.frames(3);
    assert!(gui.text_view().titles()[0].ends_with("two.txt"));
    assert!(gui.app.tabs[0].pinned);
    assert!(gui.app.tabs[0].no_recovery);
    assert!(!gui.app.tabs[1].pinned);
}

#[test]
fn pinned_tabs_stay_first_open_and_pinned_across_runs() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let mut files = Vec::new();
    for name in ["a", "b", "c"] {
        let pair = [
            d.join(format!("{name}1.txt")),
            d.join(format!("{name}2.txt")),
        ];
        std::fs::write(&pair[0], "one\n").unwrap();
        std::fs::write(&pair[1], "two\n").unwrap();
        files.push(pair);
    }
    let mut gui = Gui::start("pinned_tabs", compare(&files[0]));
    gui.drop_files(&files[1]);
    gui.drop_files(&files[2]);
    let titles = |g: &Gui| -> Vec<String> { g.app.tabs.iter().map(|t| t.title()).collect() };
    assert_eq!(
        titles(&gui),
        ["a1.txt ↔ a2.txt", "b1.txt ↔ b2.txt", "c1.txt ↔ c2.txt"]
    );
    let right_click = |gui: &mut Gui, label: &str| {
        let pos = gui.widget(label).rect.center();
        gui.events.push(Event::PointerMoved(pos));
        gui.frame();
        for pressed in [true, false] {
            gui.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            gui.frame();
        }
        gui.settle();
    };
    let pinned = |name: &str| format!("{name} · {}", tr("tab.pinned"));

    // Pinning the last tab moves it first, still the current one, with a pin for its close.
    right_click(&mut gui, "c1.txt ↔ c2.txt");
    gui.click(tr("tab.pin"));
    assert_eq!(
        titles(&gui),
        ["c1.txt ↔ c2.txt", "a1.txt ↔ a2.txt", "b1.txt ↔ b2.txt"]
    );
    assert_eq!(gui.app.active, 0);
    assert!(gui.shows(&pinned("c1.txt ↔ c2.txt")));
    let close = format!(
        "{} — {}",
        tr(crate::ui::commands::Cmd::CloseTab.label()),
        pinned("c1.txt ↔ c2.txt")
    );
    assert!(!gui.shows(&close));
    assert!(gui.shows(&format!(
        "{} — {}",
        tr("tab.pinned_tip"),
        pinned("c1.txt ↔ c2.txt")
    )));

    // A tab can't be dragged in among the pinned ones, nor a pinned one out of them.
    gui.app.apply_tab_outcome(
        &gui.ctx.clone(),
        TabOutcome {
            drag_move: Some((2, 0)),
            ..Default::default()
        },
    );
    assert_eq!(
        titles(&gui),
        ["c1.txt ↔ c2.txt", "b1.txt ↔ b2.txt", "a1.txt ↔ a2.txt"]
    );
    gui.app.apply_tab_outcome(
        &gui.ctx.clone(),
        TabOutcome {
            drag_move: Some((0, 2)),
            ..Default::default()
        },
    );
    assert_eq!(titles(&gui)[0], "c1.txt ↔ c2.txt");
    gui.settle();

    // The session keeps the pin.
    let session = gui.app.session_tabs();
    assert_eq!(
        session.iter().map(|t| t.pinned).collect::<Vec<_>>(),
        [true, false, false]
    );

    // Close others and Close all leave it open.
    right_click(&mut gui, "a1.txt ↔ a2.txt");
    gui.click(tr("tab.close_others"));
    assert_eq!(titles(&gui), ["c1.txt ↔ c2.txt", "a1.txt ↔ a2.txt"]);
    gui.menu(&[
        tr("menu.file"),
        tr(crate::ui::commands::Cmd::CloseAllTabs.label()),
    ]);
    assert_eq!(titles(&gui), ["c1.txt ↔ c2.txt"]);

    // Unpinned, it closes with the rest.
    right_click(&mut gui, &pinned("c1.txt ↔ c2.txt"));
    gui.click(tr("tab.unpin"));
    assert!(gui.shows("c1.txt ↔ c2.txt"));
    gui.menu(&[
        tr("menu.file"),
        tr(crate::ui::commands::Cmd::CloseAllTabs.label()),
    ]);
    assert!(gui.app.tabs.is_empty());

    // Opened again, as at the next start, the pinned tab comes first and pinned.
    let (focus, failed) = gui.app.open_saved_tabs(&session, 2);
    assert_eq!(failed, 0);
    assert_eq!(
        titles(&gui),
        ["c1.txt ↔ c2.txt", "b1.txt ↔ b2.txt", "a1.txt ↔ a2.txt"]
    );
    assert!(gui.app.tabs[0].pinned);
    assert_eq!(focus, Some(2));

    // A recovery restore pins a comparison already open, and still shows the one that was
    // current even when a pinned tab is put before it.
    use crate::core::recovery;
    gui.menu(&[
        tr("menu.file"),
        tr(crate::ui::commands::Cmd::CloseAllTabs.label()),
    ]);
    right_click(&mut gui, &pinned("c1.txt ↔ c2.txt"));
    gui.click(tr("tab.unpin"));
    gui.settle();
    assert_eq!(titles(&gui), ["c1.txt ↔ c2.txt"]);
    let recovered = |tab: &crate::config::SessionTab| recovery::RecoveredTab {
        tab: tab.clone(),
        ..Default::default()
    };
    let mut a = session[2].clone();
    a.pinned = false;
    let snapshot = recovery::Snapshot::new(vec![recovered(&a), recovered(&session[0])], 0, 0);
    gui.app.restore_snapshot(&snapshot, &[]);
    gui.settle();
    assert_eq!(titles(&gui), ["c1.txt ↔ c2.txt", "a1.txt ↔ a2.txt"]);
    assert!(gui.app.tabs[0].pinned);
    assert_eq!(gui.app.active, 1);

    // The current comparison was already open; a pinned one opened after it goes first.
    let mut b = session[1].clone();
    b.pinned = true;
    let snapshot = recovery::Snapshot::new(vec![recovered(&a), recovered(&b)], 0, 0);
    gui.app.restore_snapshot(&snapshot, &[]);
    gui.settle();
    assert_eq!(
        titles(&gui),
        ["c1.txt ↔ c2.txt", "b1.txt ↔ b2.txt", "a1.txt ↔ a2.txt"]
    );
    assert_eq!(gui.app.active, 2);
}

#[test]
fn overflow_tab_menu_reaches_hidden_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let mut pairs = Vec::new();
    for i in 0..10 {
        let a = dir.path().join(format!("left_{i}_{}.txt", "a".repeat(100)));
        let b = dir
            .path()
            .join(format!("right_{i}_{}.txt", "b".repeat(100)));
        std::fs::write(&a, "left\n").unwrap();
        std::fs::write(&b, "right\n").unwrap();
        pairs.push([a, b]);
    }
    let mut gui = Gui::start("tab_overflow", compare(&pairs[0]));
    for pair in &pairs[1..] {
        gui.drop_files(pair);
    }
    assert_eq!(gui.app.tabs.len(), 10);
    let first = gui.app.tabs[0].title();
    gui.screen = egui::vec2(800.0, 480.0);
    gui.app.cfg.ui_font.size = *crate::config::FontChoice::UI_SIZES.end();
    gui.settle();
    // Reveal/page scroll is animated; wait for the strip to finish at the end.
    gui.frames(24);
    gui.settle();
    // The last comparison is current, so the strip sits at the end. Both arrows
    // stay visible; only the forward one is disabled.
    assert!(gui.shows(tr("tab.scroll_left")));
    assert!(gui.shows(tr("tab.scroll_right")));
    assert!(gui.widget(tr("tab.scroll_left")).enabled);
    assert!(!gui.widget(tr("tab.scroll_right")).enabled);
    let left = gui.widget(tr("tab.scroll_left")).rect;
    let right = gui.widget(tr("tab.scroll_right")).rect;
    let switcher = gui.widget(tr("tab.switcher")).rect;
    assert!(switcher.right() <= left.left() && left.right() < right.left());
    assert!((left.center().y - right.center().y).abs() < 2.0);
    assert!((right.center().y - switcher.center().y).abs() < 3.0);
    let visible_tab = gui.widgets.iter().find(|w| {
        w.label.contains(" ↔ ")
            && w.rect.left() >= left.right()
            && w.rect.right() <= right.left()
            && (w.rect.center().y - right.center().y).abs() < 3.0
    });
    assert!(visible_tab.is_some(), "a tab should fit between the arrows");
    let active = gui.app.active;
    let active_title = gui.app.tabs[active].title();
    gui.click(tr("tab.scroll_left"));
    // Programmatic page scroll is animated; wait for the strip to land.
    gui.frames(24);
    gui.settle();
    assert_eq!(gui.app.active, active, "scrolling must not select a tab");
    // Both arrows keep paging with a single chevron; neither changes meaning.
    assert!(gui.shows(tr("tab.scroll_right")));
    assert!(gui.widget(tr("tab.scroll_left")).enabled);
    assert!(gui.widget(tr("tab.scroll_right")).enabled);
    gui.click(tr("tab.scroll_right"));
    gui.frames(24);
    gui.settle();
    assert_eq!(gui.app.active, active, "scrolling must not select a tab");
    gui.click(tr("tab.scroll_left"));
    gui.frames(24);
    gui.settle();
    // The current tab has left the strip. *Open tabs* only opens the switcher;
    // picking that tab in the list brings it back.
    let strip_y = gui.widget(tr("tab.scroll_left")).rect.center().y;
    let strip_left = gui.widget(tr("tab.scroll_left")).rect.right();
    let strip_right = gui.widget(tr("tab.scroll_right")).rect.left();
    let strip_tab = |gui: &Gui, title: &str| -> Option<egui::Rect> {
        gui.widgets.iter().find_map(|w| {
            (named(w, title) && (w.rect.center().y - strip_y).abs() < 3.0).then_some(w.rect)
        })
    };
    let active_rect = strip_tab(&gui, &active_title).expect("current tab in the strip row");
    assert!(
        active_rect.right() <= strip_left + 1.0 || active_rect.left() >= strip_right - 1.0,
        "current tab should be off the strip after paging away"
    );
    gui.click(tr("tab.switcher"));
    gui.settle();
    assert_eq!(gui.app.active, active);
    assert!(
        strip_tab(&gui, &active_title)
            .is_some_and(|r| { r.right() <= strip_left + 1.0 || r.left() >= strip_right - 1.0 }),
        "opening the switcher alone must not reveal the current tab"
    );
    gui.key(Modifiers::NONE, Key::Escape);
    gui.settle();
    // Re-selecting the current tab (as the switcher does via activate_tab)
    // must bring it back into the strip.
    gui.app.activate_tab(active);
    gui.settle();
    assert_eq!(gui.app.active, active);
    let strip_left = gui.widget(tr("tab.scroll_left")).rect.right();
    let strip_right = gui.widget(tr("tab.scroll_right")).rect.left();
    let active_rect = strip_tab(&gui, &active_title).expect("current tab in the strip row");
    assert!(
        active_rect.left() >= strip_left - 1.0 && active_rect.right() <= strip_right + 1.0,
        "re-activating the current tab should reveal it, got {:?}",
        active_rect
    );
    gui.click(tr("tab.switcher"));
    gui.settle();
    // The menu opens on the current tab, so the first row may be above the list.
    let menu_row = |gui: &Gui, title: &str| {
        gui.widgets.iter().find_map(|w| {
            (named(w, title)
                && w.rect.top() > 90.0
                && w.rect.bottom() <= gui.screen.y
                && w.rect.left() >= 0.0)
                .then_some(w.rect)
        })
    };
    for _ in 0..20 {
        if menu_row(&gui, &first).is_some() {
            break;
        }
        gui.wheel(egui::pos2(200.0, 220.0), 80.0);
        gui.settle();
    }
    let entry = menu_row(&gui, &first).unwrap();
    assert!(
        entry.left() >= 0.0 && entry.right() <= gui.screen.x,
        "{:?}",
        entry
    );
    let second_title = gui.app.tabs[1].title();
    let second = menu_row(&gui, &second_title).unwrap();
    assert!(entry.bottom() <= second.top(), "tab switcher rows overlap");
    assert!(second.right() <= gui.screen.x && second.bottom() <= gui.screen.y);
    let pos = entry.center();
    gui.click_at(pos);
    assert_eq!(gui.app.active, 0);

    let last = gui.app.tabs.last().unwrap();
    let title = last.title();
    let last_id = last.id;
    let tab_id = egui::Id::unique(("tab", last.id));
    let target = egui::Id::unique(("tab_close", last.id));
    gui.click(tr("tab.switcher"));
    let last_row = gui.tab_to("the last row of Switch tab", |w| {
        named(w, &title) && w.rect.top() > switcher.bottom()
    });
    assert!(
        last_row.rect.bottom() <= gui.screen.y,
        "{:?}",
        last_row.rect
    );
    gui.key(Modifiers::NONE, Key::Escape);
    let in_strip = |gui: &Gui| {
        let tab = gui.widget(&title).rect;
        let left_bound = gui
            .widgets
            .iter()
            .find(|w| named(w, tr("tab.scroll_left")))
            .map(|w| w.rect.right())
            .unwrap_or(0.0);
        let right_bound = gui
            .widgets
            .iter()
            .find(|w| named(w, tr("tab.scroll_right")))
            .map(|w| w.rect.left())
            .unwrap_or(gui.screen.x);
        tab.left() >= left_bound - 1.0 && tab.right() <= right_bound + 1.0
    };
    assert!(!in_strip(&gui), "the last tab should start off-screen");
    gui.ctx.memory_mut(|memory| memory.request_focus(tab_id));
    gui.tab(false);
    assert!(gui.ctx.memory(|memory| memory.has_focus(target)));
    gui.frames(24);
    assert!(in_strip(&gui), "keyboard focus should reveal the last tab");
    assert_eq!(gui.app.active, 0);
    let close_name = format!("{} — {title}", tr(Cmd::CloseTab.label()));
    assert!(gui.shows(&close_name));

    let start = gui.widget(&title).rect.center();
    let left_edge = gui
        .widgets
        .iter()
        .find(|w| named(w, tr("tab.scroll_left")))
        .map(|w| w.rect.right())
        .unwrap_or(8.0);
    let edge = Pos2::new(left_edge + 5.0, start.y);
    gui.events.push(Event::PointerMoved(start));
    gui.frame();
    gui.events.push(Event::PointerButton {
        pos: start,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    gui.frame();
    gui.events
        .push(Event::PointerMoved(Pos2::new(edge.x, start.y + 100.0)));
    gui.frames(3);
    assert_eq!(
        gui.app.tabs.last().unwrap().id,
        last_id,
        "dragging below the strip should leave the order alone"
    );
    gui.events.push(Event::PointerMoved(edge));
    gui.frames(240);
    gui.events.push(Event::PointerButton {
        pos: edge,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    gui.settle();
    assert_eq!(
        gui.app.tabs[0].id, last_id,
        "drag should reach the hidden first position"
    );
}

#[test]
fn paging_left_after_revealing_a_middle_tab_reaches_earlier_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let mut pairs = Vec::new();
    for i in 0..10 {
        let a = dir.path().join(format!("left_{i}.txt"));
        let b = dir.path().join(format!("right_{i}.txt"));
        std::fs::write(&a, "left\n").unwrap();
        std::fs::write(&b, "right\n").unwrap();
        pairs.push([a, b]);
    }
    let mut gui = Gui::start("tab_page_left_after_reveal", compare(&pairs[0]));
    for pair in &pairs[1..] {
        gui.drop_files(pair);
    }
    gui.screen = egui::vec2(800.0, 480.0);
    gui.app.cfg.ui_font.size = *crate::config::FontChoice::UI_SIZES.end();
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 10);
    // Switch to a middle tab so reveal left-flushes on it and hides the first.
    gui.app.active = 5;
    gui.app.invalidate_tab_reveal();
    gui.settle();
    assert_eq!(gui.app.active, 5);
    assert!(
        gui.widget(tr("tab.scroll_left")).enabled,
        "tabs before the revealed middle tab must stay reachable"
    );
    let first = gui.app.tabs[0].title();
    let strip_y = gui.widget(tr("tab.scroll_left")).rect.center().y;
    let in_strip = |gui: &Gui, title: &str| {
        let left_bound = gui.widget(tr("tab.scroll_left")).rect.right();
        let right_bound = gui.widget(tr("tab.scroll_right")).rect.left();
        gui.widgets.iter().any(|w| {
            named(w, title)
                && (w.rect.center().y - strip_y).abs() < 3.0
                && w.rect.left() >= left_bound - 1.0
                && w.rect.right() <= right_bound + 1.0
        })
    };
    assert!(
        !in_strip(&gui, &first),
        "the first tab should start off-strip after revealing a middle tab"
    );
    for _ in 0..12 {
        if !gui.widget(tr("tab.scroll_left")).enabled {
            break;
        }
        gui.click(tr("tab.scroll_left"));
        gui.frames(2);
        if in_strip(&gui, &first) {
            break;
        }
    }
    assert!(
        in_strip(&gui, &first),
        "scrolling left must reach the earlier left↔right tab, got strip widgets: {:?}",
        gui.widgets
            .iter()
            .filter(|w| (w.rect.center().y - strip_y).abs() < 3.0)
            .map(|w| w.label.clone())
            .collect::<Vec<_>>()
    );
    assert_eq!(gui.app.active, 5, "paging must not change the current tab");
}

#[test]
fn paging_right_then_left_can_show_the_first_tab_again() {
    // Mirrors left_vs_right: a wider first compare, then many neighbors. After
    // paging right and back left, the first tab must be reachable — settle-snap
    // must not park on the second tab and hide the first.
    let dir = tempfile::tempdir().unwrap();
    let mut pairs = Vec::new();
    let folder_a = dir.path().join("left");
    let folder_b = dir.path().join("right");
    std::fs::create_dir_all(&folder_a).unwrap();
    std::fs::create_dir_all(&folder_b).unwrap();
    std::fs::write(folder_a.join("a.txt"), "a\n").unwrap();
    std::fs::write(folder_b.join("a.txt"), "b\n").unwrap();
    pairs.push([folder_a, folder_b]);
    for i in 0..8 {
        let a = dir.path().join(format!("firmware_{i}.bin"));
        let b = dir.path().join(format!("firmware_{i}_r.bin"));
        std::fs::write(&a, [i as u8, 1, 2, 3]).unwrap();
        std::fs::write(&b, [i as u8, 9, 8, 7]).unwrap();
        pairs.push([a, b]);
    }
    let mut gui = Gui::start("tab_page_right_left_first", compare(&pairs[0]));
    for pair in &pairs[1..] {
        gui.drop_files(pair);
    }
    gui.screen = egui::vec2(800.0, 480.0);
    gui.app.cfg.ui_font.size = *crate::config::FontChoice::UI_SIZES.end();
    gui.settle();
    gui.frames(12);
    let first = gui.app.tabs[0].title();
    assert!(gui.widget(tr("tab.scroll_left")).enabled || gui.shows(&first));
    // Page toward the end, then all the way back.
    for _ in 0..8 {
        if !gui.widget(tr("tab.scroll_right")).enabled {
            break;
        }
        gui.click(tr("tab.scroll_right"));
        gui.frames(8);
        gui.settle();
    }
    for _ in 0..16 {
        if !gui.widget(tr("tab.scroll_left")).enabled {
            break;
        }
        gui.click(tr("tab.scroll_left"));
        gui.frames(8);
        gui.settle();
    }
    let strip_y = gui.widget(tr("tab.scroll_left")).rect.center().y;
    let left_bound = gui.widget(tr("tab.scroll_left")).rect.right();
    let right_bound = gui.widget(tr("tab.scroll_right")).rect.left();
    let first_in_strip = gui.widgets.iter().any(|w| {
        named(w, &first)
            && (w.rect.center().y - strip_y).abs() < 3.0
            && w.rect.right() > left_bound + 1.0
            && w.rect.left() < right_bound - 1.0
    });
    assert!(
        first_in_strip,
        "after paging right then left, {first:?} must be visible; strip={:?}",
        gui.widgets
            .iter()
            .filter(|w| (w.rect.center().y - strip_y).abs() < 3.0)
            .map(|w| w.label.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        !gui.widget(tr("tab.scroll_left")).enabled,
        "at the start the left arrow should be dimmed"
    );
}

/// In every language, the start page's secondary shortcuts share one row (short labels), rather
/// than wrapping the last onto a second line. Two-way / three-way live on the form as a segmented
/// control, so they are not part of this row.
#[test]
fn start_page_tasks_stay_on_one_line_in_every_language() {
    use accesskit::Role;
    let keys = [
        "start.task_clipboard",
        "start.task_conflict",
        "start.task_remote",
        "start.task_sample",
        "start.task_baselines",
    ];
    let mut failed = Vec::new();
    for lang in i18n::languages().iter().map(|l| l.code.clone()) {
        let cfg = Config {
            language: lang.clone(),
            ..config()
        };
        let mut gui = Gui::with_config("start_tasks_one_line", cfg, None);
        gui.frames(4);
        // Form mode toggle is a segmented control (radio buttons).
        for key in ["start.task_two_way", "start.task_three_way"] {
            let label = tr(key);
            if !gui.widgets.iter().any(|w| {
                matches!(w.role, Role::Button | Role::CheckBox | Role::RadioButton)
                    && named(w, label)
            }) {
                failed.push(format!("{lang}: missing form mode {label:?}"));
            }
        }
        let mut ys = Vec::new();
        for key in keys {
            let label = tr(key);
            let Some(btn) = gui
                .widgets
                .iter()
                .find(|w| (w.role == Role::Button || w.role == Role::CheckBox) && named(w, label))
            else {
                failed.push(format!("{lang}: missing {label:?}"));
                ys.clear();
                break;
            };
            ys.push((key, btn.rect.center().y));
        }
        if ys.len() != keys.len() {
            continue;
        }
        let (min_y, max_y) = ys
            .iter()
            .map(|(_, y)| *y)
            .fold((f32::MAX, f32::MIN), |(lo, hi), y| (lo.min(y), hi.max(y)));
        if max_y - min_y > 8.0 {
            failed.push(format!(
                "{lang}: secondary row spans y {min_y:.1}..{max_y:.1} ({:?})",
                ys
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

/// In every language, Options → General keeps the tab-layout choices on one row: the two
/// radios share a baseline, and neither preview is orphaned below the label.
#[test]
fn tab_layout_choices_stay_on_one_line_in_every_language() {
    use accesskit::Role;
    let mut failed = Vec::new();
    for lang in i18n::languages().iter().map(|l| l.code.clone()) {
        let cfg = Config {
            language: lang.clone(),
            ..config()
        };
        let mut gui = Gui::with_config("tab_layout_one_line", cfg, None);
        gui.app.open_options(OptTab::General);
        gui.frames(4);
        let h = tr("tab.layout_horizontal");
        let v = tr("tab.layout_vertical");
        let Some(horiz) = gui
            .controls
            .iter()
            .find(|w| w.role == Role::RadioButton && named(w, h))
        else {
            failed.push(format!("{lang}: missing {h:?}"));
            continue;
        };
        let Some(vert) = gui
            .controls
            .iter()
            .find(|w| w.role == Role::RadioButton && named(w, v))
        else {
            failed.push(format!("{lang}: missing {v:?}"));
            continue;
        };
        let dy = (horiz.rect.center().y - vert.rect.center().y).abs();
        if dy > 8.0 {
            failed.push(format!(
                "{lang}: {h:?} at y={} and {v:?} at y={} (Δ={dy:.1})",
                horiz.rect.center().y,
                vert.rect.center().y
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");
}

#[test]
fn tab_layout_switch_keeps_the_comparison_and_options_cancel_restores_it() {
    use crate::config::TabLayoutMode;
    use crate::ui::commands::Cmd;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let mut gui = Gui::start("tab_layout", compare(&[d.join("a.txt"), d.join("b.txt")]));
    let id = gui.app.tabs[0].id;
    press(&mut gui, Cmd::NextDiff);
    press(&mut gui, Cmd::CopyRight);
    assert!(gui.text_view().panes[1].doc.modified);
    let edited = gui.text_view().panes[1].doc.lines.clone();

    gui.menu(&[tr("menu.view"), tr("tab.layout"), tr("tab.layout_vertical")]);
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 1);
    assert_eq!(gui.app.tabs[0].id, id);
    assert_eq!(gui.app.cfg.tab_layout, TabLayoutMode::Vertical);
    assert!(gui.shows(tr("tab.collapse")));
    assert!(!gui.shows(tr("tab.scroll_left")));
    assert!(!gui.shows(tr("tab.scroll_right")));
    press(&mut gui, Cmd::Undo);
    assert_eq!(gui.text_view().panes[1].doc.lines, ["two"]);
    press(&mut gui, Cmd::Redo);
    assert_eq!(gui.text_view().panes[1].doc.lines, edited);

    gui.tab_to("the vertical tab search", |w| {
        w.role == accesskit::Role::TextInput && named(w, tr("tab.search"))
    });
    gui.type_text("zzzz");
    assert!(gui.shows(tr("tab.hidden_active")));
    assert_eq!(gui.app.tabs.len(), 1);
    assert_eq!(gui.app.active, 0);
    gui.click(tr("tab.clear_search"));
    assert!(!gui.shows(tr("tab.hidden_active")));

    gui.menu(&[
        tr("menu.view"),
        tr("tab.layout"),
        tr("tab.layout_horizontal"),
    ]);
    gui.settle();
    assert_eq!(gui.app.cfg.tab_layout, TabLayoutMode::Horizontal);
    assert_eq!(gui.app.tabs[0].id, id);
    assert!(!gui.shows(tr("tab.scroll_left")));
    assert!(!gui.shows(tr("tab.scroll_right")));
    assert!(!gui.shows(tr("tab.collapse")));

    gui.click(tr("menu.options").trim_end_matches(['.', '…']));
    gui.tab_to("the vertical tab layout option", |w| {
        w.role == accesskit::Role::RadioButton && named(w, tr("tab.layout_vertical"))
    });
    gui.key(Modifiers::NONE, Key::Space);
    gui.frames(2);
    assert_eq!(gui.app.cfg.tab_layout, TabLayoutMode::Horizontal);
    assert_eq!(
        gui.app.options_dlg.as_ref().unwrap().cfg.tab_layout,
        TabLayoutMode::Vertical
    );
    assert!(gui.shows(tr("tab.collapse")));
    gui.click(tr("btn.cancel"));
    gui.frames(2);
    assert!(gui.app.options_dlg.is_none());
    assert_eq!(gui.app.cfg.tab_layout, TabLayoutMode::Horizontal);
    assert!(!gui.shows(tr("tab.collapse")));
    assert_eq!(gui.app.tabs[0].id, id);
    assert_eq!(gui.text_view().panes[1].doc.lines, edited);
}

#[test]
fn open_tabs_distinguishes_comparisons_with_matching_relative_paths() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pair = |project: &str| {
        let project = root.join(project);
        write(
            &project,
            &[
                ("left/config.toml", "a = 1\n"),
                ("right/config.toml", "a = 2\n"),
            ],
        );
        [
            project.join("left/config.toml"),
            project.join("right/config.toml"),
        ]
    };
    let first = pair("project-a/settings");
    let second = pair("project-b/settings");
    let mut gui = Gui::start("tab_project_labels", compare(&first));
    gui.drop_files(&second);
    // Strip paints the shared filename; AccessKit keeps the parent path when names collide.
    // Open tabs shows the same disambiguated label.
    let label = |project: &str| {
        format!(
            "config.toml · {}",
            Path::new(project).join("settings").display()
        )
    };
    assert!(
        gui.widgets
            .iter()
            .filter(|w| w.label == label("project-a") || w.label == label("project-b"))
            .count()
            >= 2,
        "strip announces each tab with its parent path\n{}",
        gui.describe()
    );
    gui.click(tr("tab.switcher"));
    assert!(gui.shows(&label("project-b")));
    gui.click(&label("project-a"));
    assert_eq!(gui.app.active, 0);
}

#[test]
fn a_narrow_window_overlays_the_side_panel_so_the_compare_keeps_its_width() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "one\ntwo\nthree\nfour\nfive\n"),
            ("b.txt", "one\nTWO\nthree\nfour\nFIVE\n"),
        ],
    );
    let mut gui = Gui::start(
        "drawer_overlay_narrow",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    text_view_mut(&mut gui).review_decision = Some(Box::default());
    gui.settle();
    let pane_width = |gui: &Gui| {
        gui.widgets
            .iter()
            .filter(|w| w.role == accesskit::Role::Document)
            .map(|w| w.rect.width())
            .sum::<f32>()
    };
    gui.click(tr("drawer.toggle"));
    gui.settle();
    assert!(gui.shows(tr("workspace.hunk_title")));
    let wide_panes = pane_width(&gui);
    // Narrower than compare min + drawer min: the panel overlays instead of pushing.
    gui.screen.x = 700.0;
    gui.frames(6);
    assert!(
        gui.shows(tr("workspace.hunk_title")),
        "overlay drawer still open\n{}",
        gui.describe()
    );
    let narrow_panes = pane_width(&gui);
    // Panes keep nearly the full narrow window; a push drawer would leave far less.
    assert!(
        narrow_panes > gui.screen.x * 0.55,
        "panes {narrow_panes} should stay wide in a {0} window (was {wide_panes} when wide)",
        gui.screen.x
    );
}

#[test]
fn switch_tabs_overview_pins_closes_and_surfaces_read_only() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a1.txt", "a\n1\n"),
            ("a2.txt", "a\n2\n"),
            ("b1.txt", "b\n1\n"),
            ("b2.txt", "b\n2\n"),
            ("c1.txt", "c\n1\n"),
            ("c2.txt", "c\n2\n"),
        ],
    );
    let mut gui = Gui::start(
        "switch_tabs_overview",
        Some(OpenRequest {
            paths: vec![d.join("a1.txt"), d.join("a2.txt")],
            read_only: vec![false, true],
            ..Default::default()
        }),
    );
    gui.drop_files(&[d.join("b1.txt"), d.join("b2.txt")]);
    gui.drop_files(&[d.join("c1.txt"), d.join("c2.txt")]);
    assert_eq!(gui.app.tabs.len(), 3);
    assert_eq!(gui.app.active, 2);

    gui.click(tr("tab.switcher"));
    gui.settle();
    let ro = format!("a1.txt ↔ a2.txt · {}", tr("label.read_only"));
    assert!(
        gui.shows(&ro) || gui.shows(tr("label.read_only")),
        "read-only status should appear in the overview"
    );

    // Pin the current (last) tab from the overview; the modal stays open.
    let pin = gui
        .widgets
        .iter()
        .rev()
        .find(|w| named(w, tr("tab.pin")))
        .map(|w| w.rect.center())
        .expect("pin control in Switch tab");
    gui.click_at(pin);
    gui.settle();
    assert!(gui.app.tabs[0].pinned, "pinning moves the tab first");
    assert!(
        gui.shows(tr("tab.search")),
        "pinning must not dismiss the overview"
    );

    // Dirty a non-pinned tab, close it from the overview, then cancel — edits remain.
    let dirty = gui
        .app
        .tabs
        .iter()
        .position(|t| t.title().contains("b1.txt"))
        .expect("b tab");
    if let Content::Text(v) = &mut gui.app.tabs[dirty].content {
        v.panes[1].doc.lines = vec!["edited".into()];
        v.panes[1].doc.modified = true;
    }
    gui.settle();
    if !gui.shows(tr("tab.search")) {
        gui.click(tr("tab.switcher"));
        gui.settle();
    }
    let close_label = tr(crate::ui::commands::Cmd::CloseTab.label());
    let close = gui
        .widgets
        .iter()
        .find(|w| {
            w.label.contains(close_label) && w.label.contains("b1.txt") && w.rect.top() > 90.0
        })
        .map(|w| w.rect.center())
        .expect("close control for the dirty tab");
    gui.click_at(close);
    gui.settle();
    assert!(gui.shows(tr("dlg.unsaved")));
    gui.click(tr("btn.cancel"));
    assert_eq!(gui.app.tabs.len(), 3);
    let dirty = gui
        .app
        .tabs
        .iter()
        .position(|t| t.title().contains("b1.txt"))
        .expect("b tab");
    if let Content::Text(v) = &gui.app.tabs[dirty].content {
        assert_eq!(v.panes[1].doc.lines, ["edited"]);
    }
}

#[test]
fn edge_fade_jumps_to_the_active_tab_when_it_is_fully_off_strip() {
    let dir = tempfile::tempdir().unwrap();
    let mut pairs = Vec::new();
    for i in 0..10 {
        let a = dir.path().join(format!("left_{i}_{}.txt", "a".repeat(100)));
        let b = dir
            .path()
            .join(format!("right_{i}_{}.txt", "b".repeat(100)));
        std::fs::write(&a, "left\n").unwrap();
        std::fs::write(&b, "right\n").unwrap();
        pairs.push([a, b]);
    }
    let mut gui = Gui::start("tab_edge_jump_active", compare(&pairs[0]));
    for pair in &pairs[1..] {
        gui.drop_files(pair);
    }
    gui.screen = egui::vec2(800.0, 480.0);
    gui.app.cfg.ui_font.size = *crate::config::FontChoice::UI_SIZES.end();
    gui.settle();
    let active = gui.app.active;
    let active_title = gui.app.tabs[active].title();
    // Page away until the current tab is fully off a clean right edge (no thin
    // neighbor stub). A stub would show … for paging instead of the fade jump.
    let mut saw_off = false;
    for _ in 0..16 {
        if !gui.widget(tr("tab.scroll_left")).enabled {
            break;
        }
        gui.click(tr("tab.scroll_left"));
        gui.settle();
        let strip_y = gui.widget(tr("tab.scroll_left")).rect.center().y;
        let strip_right = gui.widget(tr("tab.scroll_right")).rect.left();
        let active_rect = gui.widgets.iter().find_map(|w| {
            (named(w, &active_title) && (w.rect.center().y - strip_y).abs() < 3.0).then_some(w.rect)
        });
        if active_rect.is_some_and(|r| r.left() >= strip_right - 1.0) {
            saw_off = true;
        }
        if gui.shows(tr("tab.jump_active_right")) {
            break;
        }
    }
    assert!(
        saw_off,
        "current tab should leave the strip after paging away"
    );
    assert!(
        gui.shows(tr("tab.jump_active_right")),
        "clean edge should offer a fade jump when the current tab is fully off"
    );
    assert!(
        !gui.widgets
            .iter()
            .any(|w| w.label.contains("Switch tab") && w.rect.top() > 90.0),
        "precondition: switcher closed"
    );
    gui.click(tr("tab.jump_active_right"));
    gui.frames(24);
    gui.settle();
    assert_eq!(gui.app.active, active);
    assert!(
        !gui.widgets
            .iter()
            .any(|w| named(w, tr("tab.switcher")) && w.rect.top() > 90.0),
        "edge fade must not open the switcher"
    );
    let strip_y = gui.widget(tr("tab.scroll_left")).rect.center().y;
    let strip_left = gui.widget(tr("tab.scroll_left")).rect.right();
    let strip_right = gui.widget(tr("tab.scroll_right")).rect.left();
    let active_rect = gui
        .widgets
        .iter()
        .find_map(|w| {
            (named(w, &active_title) && (w.rect.center().y - strip_y).abs() < 3.0).then_some(w.rect)
        })
        .expect("current tab in the strip row");
    assert!(
        active_rect.left() >= strip_left - 1.0 && active_rect.right() <= strip_right + 1.0,
        "edge fade should reveal the current tab, got {:?}",
        active_rect
    );
}

#[test]
fn active_tab_preferred_width_uses_semibold() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let name = "firmware.bin ↔ firmware.bin";
        let regular = FontId::proportional(theme::size::dense());
        let bold = theme::semibold(theme::size::dense());
        let thin = tab_text_width(ui, name, &regular);
        let thick = tab_text_width(ui, name, &bold);
        assert!(
            thick + 0.01 >= thin,
            "semibold measure {thick} should be at least regular {thin}"
        );
    });
    output.textures_delta.clear();
}

#[test]
fn switcher_off_strip_tip_is_status_not_jump_action() {
    let status = tr("tab.active_off_strip");
    let jump = tr("tab.jump_active");
    assert!(
        !status.eq_ignore_ascii_case(jump),
        "off-strip switcher tip must not reuse the jump-action string"
    );
    assert!(
        !status.to_ascii_lowercase().starts_with("show "),
        "status tip should not read as a show/jump action: {status}"
    );
}

#[test]
fn idle_switcher_slot_is_narrower_than_hidden_count_label() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let idle = switcher_slot_width(ui, 0);
        let busy = switcher_slot_width(ui, 9);
        assert!(
            (idle - busy).abs() < 0.5,
            "switcher slot stays the icon width ({idle} vs {busy})"
        );
        assert!((idle - 30.0).abs() < 0.5, "idle floor is 30, got {idle}");
    });
    output.textures_delta.clear();
}

#[test]
fn overflowing_switcher_trail_width_stays_stable_across_hidden_counts() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let n_tabs = 10;
        let a = switcher_trail_slot_width(ui, 1, n_tabs);
        let b = switcher_trail_slot_width(ui, 9, n_tabs);
        assert!(
            (a - b).abs() < 0.5,
            "trail reservation must not track live hidden ({a} vs {b})"
        );
        let idle = switcher_trail_slot_width(ui, 0, n_tabs);
        assert!(
            (idle - a).abs() < 0.5,
            "switcher slot stays the icon width when tabs overflow ({idle} vs {a})"
        );
        // Live label for 1 hidden can be narrower than the reserved worst-case slot.
        let live_one = switcher_slot_width(ui, 1);
        assert!(
            live_one <= a + 0.5,
            "reservation for n_tabs-1 covers a small live count ({live_one} vs {a})"
        );
        // Many tabs share the same capped reservation so the strip stays usable.
        let capped = switcher_trail_slot_width(ui, 1, 200);
        let at_cap = switcher_trail_slot_width(ui, 1, 20);
        assert!(
            (capped - at_cap).abs() < 0.5,
            "reservation must cap so 20 and 200 tabs match ({at_cap} vs {capped})"
        );
        assert!(
            (a - capped).abs() < 0.5,
            "10-tab reservation already at the 9-cap ({a} vs {capped})"
        );
        let uncapped_would = switcher_slot_width(ui, 199);
        assert!(
            capped <= uncapped_would + 0.5,
            "cap must not exceed an uncapped 199-hidden label ({capped} vs {uncapped_would})"
        );
    });
    output.textures_delta.clear();
}

#[test]
fn tab_resize_debounce_ignores_switcher_only_avail_jitter() {
    // Outer row width is what arms reveal; a trail-only change (same row_w)
    // must not look like a window resize.
    let ctx = egui::Context::default();
    let id = egui::Id::unique("test_tab_row_debounce");
    let mut fires = 0;
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(0.0),
            ..Default::default()
        },
        |ui| {
            if tab_size_stable_debounced(ui, id, 800.0) {
                fires += 1;
            }
        },
    );
    output.textures_delta.clear();
    assert_eq!(fires, 0);
    // Same outer width after the debounce window — first stable fire.
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(TAB_RESIZE_DEBOUNCE_SECS + 0.01),
            ..Default::default()
        },
        |ui| {
            if tab_size_stable_debounced(ui, id, 800.0) {
                fires += 1;
            }
        },
    );
    output.textures_delta.clear();
    assert_eq!(fires, 1);
    // Trail/avail would have changed; row width did not — no second fire.
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(TAB_RESIZE_DEBOUNCE_SECS + 1.0),
            ..Default::default()
        },
        |ui| {
            if tab_size_stable_debounced(ui, id, 800.0) {
                fires += 1;
            }
        },
    );
    output.textures_delta.clear();
    assert_eq!(fires, 1);
}

#[test]
fn vertical_off_view_active_uses_fade_not_name_chip() {
    use crate::config::TabLayoutMode;
    let dir = tempfile::tempdir().unwrap();
    let mut pairs = Vec::new();
    for i in 0..14 {
        let a = dir.path().join(format!("v{i}_a.txt"));
        let b = dir.path().join(format!("v{i}_b.txt"));
        std::fs::write(&a, "a\n").unwrap();
        std::fs::write(&b, "b\n").unwrap();
        pairs.push([a, b]);
    }
    let mut gui = Gui::start("vertical_tab_fade_no_chip", compare(&pairs[0]));
    for pair in &pairs[1..] {
        gui.drop_files(pair);
    }
    gui.menu(&[tr("menu.view"), tr("tab.layout"), tr("tab.layout_vertical")]);
    gui.screen = egui::vec2(900.0, 360.0);
    gui.settle();
    assert_eq!(gui.app.cfg.tab_layout, TabLayoutMode::Vertical);
    assert_eq!(gui.app.active, pairs.len() - 1);
    let active_title = gui.app.tabs[gui.app.active].title();
    // Last tab starts revealed; page up until it sits below the viewport.
    let page_up = tr("tab.page_above");
    for _ in 0..32 {
        if gui.shows(tr("tab.jump_active_below")) {
            break;
        }
        if gui.shows(page_up) {
            gui.click(page_up);
            gui.frames(8);
            gui.settle();
        } else {
            gui.frames(4);
        }
    }
    assert!(
        gui.shows(tr("tab.jump_active_below")),
        "off-view active should expose the accent fade jump tip"
    );
    // Floating name chips used the tab title as their own button; the fade tip
    // must be the recovery control, not a duplicate title chip in the fade band.
    let jump = gui.widget(tr("tab.jump_active_below")).rect;
    let chip_like = gui.widgets.iter().any(|w| {
        named(w, &active_title)
            && w.role == accesskit::Role::Button
            && (w.rect.center().y - jump.center().y).abs() < jump.height()
            && w.rect.height() <= jump.height() + 4.0
            && w.rect.width() < 160.0
    });
    assert!(
        !chip_like,
        "vertical overflow must not draw a floating name chip for {active_title}"
    );
}

#[test]
fn tab_resize_debounce_fires_once_after_stable() {
    let ctx = egui::Context::default();
    let id = egui::Id::unique("test_tab_resize_debounce");
    let mut fires = 0;
    // First observation only records.
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        if tab_size_stable_debounced(ui, id, 400.0) {
            fires += 1;
        }
    });
    output.textures_delta.clear();
    assert_eq!(fires, 0);
    // Size change arms the timer.
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(1.0),
            ..Default::default()
        },
        |ui| {
            if tab_size_stable_debounced(ui, id, 420.0) {
                fires += 1;
            }
        },
    );
    output.textures_delta.clear();
    assert_eq!(fires, 0);
    // Still changing — no fire.
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(1.05),
            ..Default::default()
        },
        |ui| {
            if tab_size_stable_debounced(ui, id, 440.0) {
                fires += 1;
            }
        },
    );
    output.textures_delta.clear();
    assert_eq!(fires, 0);
    // Stable past the debounce window.
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(1.05 + TAB_RESIZE_DEBOUNCE_SECS + 0.01),
            ..Default::default()
        },
        |ui| {
            if tab_size_stable_debounced(ui, id, 440.0) {
                fires += 1;
            }
        },
    );
    output.textures_delta.clear();
    assert_eq!(fires, 1);
    // Same size again does not re-fire.
    let mut output = ctx.run_ui(
        egui::RawInput {
            time: Some(2.0),
            ..Default::default()
        },
        |ui| {
            if tab_size_stable_debounced(ui, id, 440.0) {
                fires += 1;
            }
        },
    );
    output.textures_delta.clear();
    assert_eq!(fires, 1);
}

#[test]
fn stub_jump_and_fade_tips_stay_distinct() {
    let stub = tr("tab.jump_active");
    let fade_left = tr("tab.jump_active_left");
    let fade_right = tr("tab.jump_active_right");
    assert!(
        stub.to_ascii_lowercase().contains("current"),
        "active-stub … tip should name the current tab: {stub}"
    );
    assert_ne!(
        stub, fade_left,
        "fade keeps a directional tip, distinct from the stub-jump tip"
    );
    assert_ne!(stub, fade_right);
}

#[test]
fn edge_ellipsis_hit_stays_inside_stub_footprint() {
    let slot = egui::Rect::from_min_size(egui::pos2(40.0, 8.0), egui::vec2(320.0, 30.0));
    let left = tab_edge_stub_rect(slot, 18.0, true).expect("left stub");
    assert!(left.width() <= TAB_EDGE_STUB_MAX + 0.01);
    assert!(left.left() >= slot.left() - 0.01);
    assert!(left.right() <= slot.left() + TAB_EDGE_STUB_MAX + 0.01);
    let right =
        tab_edge_stub_rect(slot, TAB_EDGE_STUB_MAX + 16.0, false).expect("right stub capped");
    assert!((right.width() - TAB_EDGE_STUB_MAX).abs() < 0.01);
    assert!(right.right() <= slot.right() + 0.01);
    assert!(right.left() >= slot.right() - TAB_EDGE_STUB_MAX - 0.01);
    assert!(tab_edge_stub_rect(slot, 0.25, true).is_none());

    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let stub = tab_edge_stub_rect(slot, 16.0, true).expect("stub");
        let _ = paint_tab_edge_ellipsis(ui, slot, 16.0, true, false, "jump", "page");
        let font = FontId::proportional(theme::size::caption());
        let galley = ui
            .painter()
            .layout_no_wrap("…".to_owned(), font, egui::Color32::PLACEHOLDER);
        let pad_x = ((stub.width() - galley.size().x) * 0.5).clamp(1.0, 4.0);
        let size = egui::vec2(
            (galley.size().x + 2.0 * pad_x).min(stub.width()),
            galley.size().y + 8.0,
        );
        let hit = egui::Rect::from_center_size(stub.center(), size).intersect(stub);
        assert!(
            hit.left() >= stub.left() - 0.01
                && hit.right() <= stub.right() + 0.01
                && hit.top() >= stub.top() - 0.01
                && hit.bottom() <= stub.bottom() + 0.01,
            "hit {hit:?} must stay inside stub {stub:?}"
        );
    });
    output.textures_delta.clear();
}

#[test]
fn tab_title_floor_is_narrower_for_a_single_file_than_a_comparison() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let font = FontId::proportional(theme::size::dense());
        let single = tab_face_title_floor(ui, "firmware.bin", &font);
        let both = tab_face_title_floor(ui, "left.rs ↔ right.rs", &font);
        assert!(
            single + 8.0 < both,
            "single-file floor {single} should be well below comparison floor {both}"
        );
        assert!(single > 1.0 && both > single);
        // Comparison floor is bounded by the sample, not the full preferred name.
        let long = tab_face_title_floor(
            ui,
            "very-long-left-name.rs ↔ very-long-right-name.rs",
            &font,
        );
        let full = tab_text_width(
            ui,
            "very-long-left-name.rs ↔ very-long-right-name.rs",
            &font,
        );
        assert!(
            long + 8.0 < full,
            "floor {long} should stay well below the full name width {full}"
        );
    });
    output.textures_delta.clear();
}

#[test]
fn tab_end_slot_hides_close_on_idle_inactive_tabs() {
    assert_eq!(tab_end_slot(false, false, false, false), (false, false));
    assert_eq!(tab_end_slot(true, false, false, false), (true, false));
    assert_eq!(tab_end_slot(false, true, false, false), (false, true));
    assert_eq!(tab_end_slot(false, false, true, false), (true, false));
}

#[test]
fn shortened_tab_labels_keep_both_filename_suffixes() {
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
        let prefix = "shared-".repeat(12);
        let title = format!("{prefix}before.rs ↔ {prefix}after.rs");
        let font = FontId::proportional(18.0);
        let label = fit_tab_text(ui, &title, &font, 220.0);
        assert!(label.contains('…'), "{label}");
        let mut sides = label.split(" ↔ ");
        let left = sides.next().unwrap_or("");
        let right = sides.next().unwrap_or("");
        assert!(
            left.starts_with("shar") && right.starts_with("shar"),
            "a shortened name should keep a readable start, got {label}"
        );
        assert!(
            left.chars().take_while(|c| *c != '…').count() >= 4
                && right.chars().take_while(|c| *c != '…').count() >= 4,
            "keep at least four leading graphemes, got {label}"
        );
        assert!(left.ends_with(".rs") && right.ends_with(".rs"), "{label}");
        assert_ne!(left, right, "{label}");
        let compact = "a.rs ↔ …model.rs";
        let width = ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(compact.into(), font.clone(), egui::Color32::PLACEHOLDER)
                .size()
                .x
        });
        let title = format!("a.rs ↔ {prefix}model.rs");
        let fitted = fit_tab_text(ui, &title, &font, width + 1.0);
        assert!(fitted.starts_with("a.rs ↔ "), "{fitted}");
        let right = fitted.split(" ↔ ").nth(1).unwrap_or("");
        assert!(right.contains('…') && right.ends_with(".rs"), "{fitted}");
        assert!(
            right.starts_with("shar"),
            "the shortened name should keep the start of the file name, got {fitted}"
        );
        let narrow = ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap("soft….bin".into(), font.clone(), egui::Color32::PLACEHOLDER)
                .size()
                .x
        });
        let software = fit_tab_text(ui, "software.bin", &font, narrow);
        let firmware = fit_tab_text(ui, "firmware.bin", &font, narrow);
        assert_ne!(software, firmware, "{software} vs {firmware}");
        assert!(software.ends_with(".bin") && firmware.ends_with(".bin"));
        assert!(
            software.starts_with("so") && firmware.starts_with("fi"),
            "{software} vs {firmware}"
        );
        let roomy = ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(
                    "softwa…re.bin".into(),
                    font.clone(),
                    egui::Color32::PLACEHOLDER,
                )
                .size()
                .x
        });
        let software = fit_tab_text(ui, "software.bin", &font, roomy);
        let firmware = fit_tab_text(ui, "firmware.bin", &font, roomy);
        assert!(
            software.starts_with("soft") && firmware.starts_with("firm"),
            "with a little more width the start should stay, got {software} vs {firmware}"
        );
    });
    output.textures_delta.clear();
}

#[test]
fn copy_change_location_and_goto_paste_selects_the_hunk() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "one\ntwo\nthree\n"),
            ("b.txt", "one\nTWO\nthree\n"),
        ],
    );
    let mut gui = Gui::start(
        "copy_change_location",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    if let Content::Text(v) = &mut gui.app.tabs[0].content {
        assert!(!v.diff.blocks.is_empty());
        v.select_block(0);
    }
    gui.settle();
    gui.app.run(Cmd::CopyChangeLocation, &gui.ctx);
    gui.settle();
    assert!(gui.shows(tr("msg.change_location_copied")));
    let loc = gui
        .copied
        .last()
        .cloned()
        .expect("change location on clipboard");
    assert!(
        loc.starts_with(crate::core::change_explorer::LOCATION_PREFIX),
        "{loc}"
    );
    if let Content::Text(v) = &mut gui.app.tabs[0].content {
        v.cur_block = None;
        v.cursor_row = Some(0);
    }
    gui.key(CMD, Key::G);
    gui.type_text(&loc);
    gui.key(Modifiers::NONE, Key::Enter);
    assert_eq!(gui.text_view().cur_block, Some(0));
}

#[test]
fn enter_goes_to_the_line_typed_and_closes_the_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let text = "one\ntwo\nthree\nfour\n";
    write(d, &[("a.txt", text), ("b.txt", text)]);
    let mut gui = Gui::start("goto_line", compare(&[d.join("a.txt"), d.join("b.txt")]));
    // With a text caret too: Enter is for the dialog, not for the file.
    for caret in [false, true] {
        if caret {
            gui.key(CMD, Key::F);
            gui.type_text("two");
            gui.key(Modifiers::NONE, Key::Enter);
            gui.key(Modifiers::NONE, Key::Escape);
            assert!(gui.text_view().caret().is_some());
        }
        gui.key(CMD, Key::G);
        assert!(gui.text_view().goto.is_some());
        gui.type_text("3");
        gui.key(Modifiers::NONE, Key::Enter);
        assert!(gui.text_view().goto.is_none());
        assert_eq!(gui.text_view().cursor_row, Some(2));
        let lines = &gui.text_view().panes[0].doc.lines;
        assert_eq!(lines, &["one", "two", "three", "four"]);
        // The text caret goes along; without one, none appears.
        let at = |gui: &Gui| gui.text_view().caret().map(|c| (c.pane, c.pos, c.anchor));
        assert_eq!(at(&gui), caret.then_some((0, (2, 0), (2, 0))));
    }
    // The keys go on from there, and a number past the end means the last line.
    gui.key(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(gui.text_view().caret().map(|c| c.pos), Some((3, 0)));
    for (typed, line) in [("1", 0), ("99", 3)] {
        gui.key(CMD, Key::G);
        gui.type_text(typed);
        gui.key(Modifiers::NONE, Key::Enter);
        assert_eq!(gui.text_view().caret().map(|c| c.pos), Some((line, 0)));
    }
}

#[test]
fn enter_goes_to_the_offset_typed_and_closes_the_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (a, b) = (d.join("a.bin"), d.join("b.bin"));
    std::fs::write(&a, [0u8; 64]).unwrap();
    std::fs::write(&b, [1u8; 64]).unwrap();
    let mut gui = Gui::start("goto_offset", compare(&[a, b]));
    gui.key(CMD, Key::G);
    gui.type_text("0x20");
    gui.key(Modifiers::NONE, Key::Enter);
    let Content::Binary(v) = gui.app.tabs[gui.app.active].content.view_mut() else {
        panic!("expected a binary comparison");
    };
    assert!(v.goto.is_none());
    assert_eq!(v.cursor, Some(0x20));
}

/// The control with the keyboard: its name, or "field" for a text field.
fn keyboard_on(gui: &Gui) -> String {
    match &gui.focus {
        Some(w) if w.role == accesskit::Role::TextInput => "field".into(),
        Some(w) => w.label.clone(),
        None => "nothing".into(),
    }
}

/// Presses Tab, or Shift+Tab, once for each of `stops`, checking where the keyboard goes.
fn tab_through(gui: &mut Gui, back: bool, stops: &[&str]) {
    for (i, &stop) in stops.iter().enumerate() {
        gui.tab(back);
        assert_eq!(keyboard_on(gui), stop, "step {i}, back {back}");
    }
}

/// The space bar as a keyboard sends it: the key, and the space it types.
fn space_bar(gui: &mut Gui) {
    gui.events.push(Event::Text(" ".into()));
    gui.key(Modifiers::NONE, Key::Space);
}

#[test]
fn tab_goes_round_the_go_to_line_dialog_and_its_buttons_work_from_the_keyboard() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (left, right) = ("one\ntwo\nthree\nfour\n", "one\n2\nthree\nfour\n");
    write(d, &[("a.txt", left), ("b.txt", right)]);
    let mut gui = Gui::start("goto_tab", compare(&[d.join("a.txt"), d.join("b.txt")]));
    let (ok, cancel) = (tr("btn.ok"), tr("btn.cancel"));
    let close = widgets::with_key(cancel, "Esc");
    let unchanged = |gui: &Gui| {
        let panes = &gui.text_view().panes;
        assert_eq!(panes[0].doc.lines, ["one", "two", "three", "four"]);
        assert_eq!(panes[1].doc.lines, ["one", "2", "three", "four"]);
    };

    gui.key(CMD, Key::G);
    assert_eq!(keyboard_on(&gui), "field");
    tab_through(&mut gui, false, &[ok, cancel, &close, "field", ok]);
    tab_through(&mut gui, true, &["field", &close, cancel, ok, "field"]);
    // Typing goes into the field again once Tab is back on it.
    gui.type_text("3");

    // The keys of the comparison behind stay away while a button has the keyboard.
    gui.tab(false);
    gui.key(Modifiers::ALT, Key::ArrowRight);
    unchanged(&gui);
    assert!(gui.text_view().goto.is_some());

    // OK goes to the line.
    if keyboard_on(&gui) != ok {
        gui.key(Modifiers::NONE, Key::Tab);
    }
    assert_eq!(keyboard_on(&gui), ok);
    gui.key(Modifiers::NONE, Key::Enter);
    assert!(gui.text_view().goto.is_none());
    assert_eq!(gui.text_view().cursor_row, Some(2));
    unchanged(&gui);

    // Cancel and the close button leave the cursor where it is.
    for stops in [&[ok, cancel][..], &[ok, cancel, &close]] {
        gui.key(CMD, Key::G);
        gui.type_text("1");
        tab_through(&mut gui, false, stops);
        gui.key(Modifiers::NONE, Key::Enter);
        assert!(gui.text_view().goto.is_none(), "{stops:?}");
        assert_eq!(gui.text_view().cursor_row, Some(2), "{stops:?}");
        unchanged(&gui);
    }

    // The space bar presses a button too, and types nothing into a file with a text cursor.
    gui.key(CMD, Key::F);
    gui.type_text("two");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.text_view().caret().is_some());
    gui.key(CMD, Key::G);
    gui.type_text("4");
    gui.tab(false);
    space_bar(&mut gui);
    assert!(gui.text_view().goto.is_none());
    assert_eq!(gui.text_view().caret().map(|c| c.pos), Some((3, 0)));
    unchanged(&gui);

    // Escape closes the dialog from a button as well, and only the dialog.
    gui.key(CMD, Key::G);
    gui.tab(false);
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.text_view().goto.is_none());
    assert_eq!(gui.app.tabs.len(), 1);
    assert!(gui.text_view().caret().is_some());

    // A click elsewhere gives the keyboard back to the field.
    gui.key(CMD, Key::G);
    gui.click_at(egui::pos2(200.0, 500.0));
    assert!(gui.text_view().goto.is_some());
    assert_eq!(keyboard_on(&gui), "field");
    gui.type_text("2");
    assert_eq!(gui.text_view().goto.as_deref(), Some("2"));
    unchanged(&gui);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// Puts presses of keys into the events of the next frame.
fn queue_presses(gui: &mut Gui, presses: &[(Modifiers, Key)]) {
    for &(modifiers, key) in presses {
        gui.events.push(Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        });
    }
}

#[test]
fn tab_is_not_lost_however_fast_it_comes() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (left, right) = ("one\ntwo\nthree\nfour\n", "one\n2\nthree\nfour\n");
    write(d, &[("a.txt", left), ("b.txt", right)]);
    let mut gui = Gui::start(
        "goto_fast_tab",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    let (ok, cancel) = (tr("btn.ok"), tr("btn.cancel"));
    let close = widgets::with_key(cancel, "Esc");
    let none = Modifiers::NONE;
    gui.key(CMD, Key::G);

    // A key held down: one press in each frame, with none between.
    let mut went = Vec::new();
    for _ in 0..8 {
        queue_presses(&mut gui, &[(none, Key::Tab)]);
        gui.frame();
        went.push(keyboard_on(&gui));
    }
    let round = [ok, cancel, &close, "field"];
    assert_eq!(went, [round, round].concat());
    let mut went = Vec::new();
    for _ in 0..4 {
        queue_presses(&mut gui, &[(Modifiers::SHIFT, Key::Tab)]);
        gui.frame();
        went.push(keyboard_on(&gui));
    }
    assert_eq!(went, [&close, cancel, ok, "field"]);

    // Several presses in one frame count one each.
    queue_presses(&mut gui, &[(none, Key::Tab), (none, Key::Tab)]);
    gui.frame();
    assert_eq!(keyboard_on(&gui), cancel);
    let both = [(none, Key::Tab), (Modifiers::SHIFT, Key::Tab)];
    queue_presses(&mut gui, &both);
    gui.frame();
    assert_eq!(keyboard_on(&gui), cancel);

    // Enter in the frame of a Tab is for the control Tab went to: here from the field to
    // Cancel, which goes nowhere.
    queue_presses(&mut gui, &[(none, Key::Tab), (none, Key::Tab)]);
    gui.frame();
    assert_eq!(keyboard_on(&gui), "field");
    gui.type_text("4");
    let before = gui.text_view().cursor_row;
    assert_ne!(before, Some(3));
    let tabs = [(none, Key::Tab), (none, Key::Tab), (none, Key::Enter)];
    queue_presses(&mut gui, &tabs);
    gui.frame();
    gui.settle();
    assert!(gui.text_view().goto.is_none());
    assert_eq!(gui.text_view().cursor_row, before);

    // The arrow keys do not take the keyboard out of the dialog from a button.
    gui.key(CMD, Key::G);
    gui.tab(false);
    for arrow in [
        Key::ArrowUp,
        Key::ArrowDown,
        Key::ArrowLeft,
        Key::ArrowRight,
    ] {
        queue_presses(&mut gui, &[(none, arrow)]);
        gui.frame();
        assert_eq!(keyboard_on(&gui), ok, "{arrow:?}");
    }
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn the_go_to_dialog_keeps_its_button_while_away_and_takes_back_the_field_after_the_pointer() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let text: String = (1..200).map(|i| format!("line {i}\n")).collect();
    write(d, &[("a.txt", &text), ("b.txt", &text)]);
    let mut gui = Gui::start("goto_pointer", compare(&[d.join("a.txt"), d.join("b.txt")]));
    let ok = tr("btn.ok");
    gui.key(CMD, Key::G);
    gui.tab(false);
    assert_eq!(keyboard_on(&gui), ok);

    // Another window takes the keys for a while: the button still has them afterwards.
    gui.focused = false;
    gui.frames(3);
    gui.focused = true;
    gui.settle();
    assert_eq!(keyboard_on(&gui), ok);

    // Scrolling the files behind gives them back to the field.
    let beside = egui::pos2(200.0, 500.0);
    gui.events.push(Event::PointerMoved(beside));
    gui.events.push(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -120.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    gui.frames(3);
    gui.settle();
    assert_eq!(keyboard_on(&gui), "field");

    // So does selecting text there by dragging.
    gui.tab(false);
    assert_eq!(keyboard_on(&gui), ok);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    gui.events.push(Event::PointerMoved(beside));
    gui.events.push(button(beside, true));
    gui.frame();
    let further = beside + egui::vec2(60.0, 40.0);
    gui.events.push(Event::PointerMoved(further));
    gui.frames(2);
    gui.events.push(button(further, false));
    gui.settle();
    assert!(gui.text_view().caret().is_some_and(|c| c.anchor != c.pos));
    assert_eq!(keyboard_on(&gui), "field");
    gui.type_text("7");
    assert_eq!(gui.text_view().goto.as_deref(), Some("7"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn views_without_lines_have_no_go_to_dialog_and_keep_their_keys() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.xml", "<a><b>one</b></a>\n"),
            ("b.xml", "<a><b>two</b></a>\n"),
        ],
    );
    let mut gui = Gui::start("goto_tree", compare(&[d.join("a.xml"), d.join("b.xml")]));
    for view in [tr("view.mode_tree"), tr("view.mode_semantic")] {
        // Open as the view is chosen: it closes.
        gui.click(tr("view.mode_text"));
        gui.key(CMD, Key::G);
        assert!(gui.text_view().goto.is_some());
        gui.click(view);
        assert!(gui.text_view().goto.is_none(), "{view}");
        // Asked for in the view: none opens, and the view's other keys go on working.
        gui.key(CMD, Key::G);
        assert!(gui.text_view().goto.is_none(), "{view}");
        let wrap = gui.text_view().wrap;
        gui.key(Modifiers::ALT, Key::Z);
        assert_ne!(gui.text_view().wrap, wrap, "{view}");
    }
    gui.click(tr("view.mode_text"));
    gui.key(CMD, Key::G);
    assert_eq!(keyboard_on(&gui), "field");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn shift_tab_just_after_select_by_name_opens_goes_to_its_last_button() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("left/a.txt", "1"), ("right/a.txt", "2")]);
    let mut gui = Gui::start(
        "pattern_fast_tab",
        compare(&[d.join("left"), d.join("right")]),
    );
    gui.click(tr("cmd.select_pattern"));
    gui.key(Modifiers::NONE, Key::Escape);
    let Content::Folder(v) = gui.app.tabs[gui.app.active].content.view_mut() else {
        panic!("expected a folder comparison");
    };
    v.open_select_pattern();
    gui.frame();
    queue_presses(&mut gui, &[(Modifiers::SHIFT, Key::Tab)]);
    gui.frame();
    // Its last button is the close button of its title row.
    assert_eq!(
        keyboard_on(&gui),
        widgets::with_key(tr("btn.cancel"), "Esc")
    );
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn tab_goes_round_the_go_to_offset_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (a, b) = (d.join("a.bin"), d.join("b.bin"));
    std::fs::write(&a, [0u8; 64]).unwrap();
    std::fs::write(&b, [1u8; 64]).unwrap();
    let mut gui = Gui::start("offset_tab", compare(&[a, b]));
    let (ok, cancel) = (tr("btn.ok"), tr("btn.cancel"));
    let close = widgets::with_key(cancel, "Esc");
    let view = |gui: &mut Gui| {
        let Content::Binary(v) = gui.app.tabs[gui.app.active].content.view_mut() else {
            panic!("expected a binary comparison");
        };
        (v.goto.is_some(), v.cursor)
    };
    gui.key(CMD, Key::G);
    assert_eq!(keyboard_on(&gui), "field");
    tab_through(&mut gui, false, &[ok, cancel, &close, "field"]);
    tab_through(&mut gui, true, &[&close, cancel, ok, "field"]);
    gui.type_text("0x20");
    tab_through(&mut gui, false, &[ok]);
    space_bar(&mut gui);
    assert_eq!(view(&mut gui), (false, Some(0x20)));
    gui.key(CMD, Key::G);
    gui.type_text("0x10");
    tab_through(&mut gui, false, &[ok, cancel]);
    gui.key(Modifiers::NONE, Key::Enter);
    assert_eq!(view(&mut gui), (false, Some(0x20)));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn tab_goes_round_the_select_by_name_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "1"),
            ("left/b.txt", "2"),
            ("right/a.txt", "1"),
        ],
    );
    let mut gui = Gui::start("pattern_tab", compare(&[d.join("left"), d.join("right")]));
    let (ok, cancel) = (tr("btn.ok"), tr("btn.cancel"));
    // The close button of the title row, last, as in the Go to dialogs.
    let close = widgets::with_key(cancel, "Esc");
    let selected = format!("2 {}", tr("label.selected"));
    // Cancel, with the pattern typed, selects nothing.
    gui.click(tr("cmd.select_pattern"));
    assert_eq!(keyboard_on(&gui), "field");
    gui.type_text("*.txt");
    tab_through(&mut gui, false, &[ok, cancel, &close, "field", ok]);
    tab_through(&mut gui, true, &["field", &close, cancel]);
    space_bar(&mut gui);
    assert!(!gui.shows(tr("hint.select_pattern")));
    assert!(!gui.shows_text(&selected));
    // OK selects.
    gui.click(tr("cmd.select_pattern"));
    gui.type_text("*.txt");
    tab_through(&mut gui, false, &[ok]);
    gui.key(Modifiers::NONE, Key::Enter);
    assert!(!gui.shows(tr("hint.select_pattern")));
    assert!(gui.shows_text(&selected), "{}", gui.describe());
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn enter_selects_the_names_matching_the_pattern_and_closes_the_dialog() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "1"),
            ("left/b.txt", "2"),
            ("left/c.md", "3"),
            ("right/a.txt", "1"),
        ],
    );
    let mut gui = Gui::start(
        "select_pattern",
        compare(&[d.join("left"), d.join("right")]),
    );
    gui.click(tr("cmd.select_pattern"));
    assert!(gui.shows(tr("hint.select_pattern")));
    gui.type_text("*.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    assert!(!gui.shows(tr("hint.select_pattern")));
    assert!(gui.shows_text(&format!("2 {}", tr("label.selected"))));
}

#[test]
fn lines_are_found_copied_and_pasted_with_the_keyboard() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "alpha\nbeta\ngamma\n"),
            ("b.txt", "alpha\ngamma\n"),
        ],
    );
    let mut gui = Gui::start("keyboard", compare(&[d.join("a.txt"), d.join("b.txt")]));
    gui.key(CMD, Key::F);
    assert!(gui.text_view().find.open);
    gui.type_text("gam");
    gui.key(Modifiers::NONE, Key::Enter);
    assert_eq!(gui.text_view().find.query, "gam");
    let row = gui.text_view().cursor_row.expect("the match is selected");
    assert_eq!(gui.text_view().diff.rows[row].line(0), Some(2));
    assert_eq!(gui.text_view().caret_text().as_deref(), Some("gam"));
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(!gui.text_view().find.open);

    // The next Escape drops the match find selected: the keys then select rows.
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.text_view().caret().is_none());
    gui.key(CMD, Key::Home);
    gui.key(Modifiers::SHIFT, Key::ArrowDown);
    gui.events.push(Event::Copy);
    gui.frames(2);
    assert_eq!(gui.copied.last().map(String::as_str), Some("alpha\nbeta\n"));

    gui.key(Modifiers::NONE, Key::ArrowRight);
    assert_eq!(gui.text_view().active_pane, 1);
    gui.key(CMD, Key::End);
    gui.events.push(Event::Paste("delta\n".into()));
    gui.frames(2);
    assert_eq!(
        gui.text_view().panes[1].doc.lines,
        ["alpha", "gamma", "delta"]
    );
}

#[test]
fn theme_and_language_follow_the_settings() {
    let mut gui = Gui::start("theme_language", None);
    assert!(!gui.ctx.global_style().visuals.dark_mode);
    gui.click(tr("view.dark_mode"));
    assert!(gui.ctx.global_style().visuals.dark_mode);

    gui.click(tr("menu.options").trim_end_matches(['.', '…']));
    gui.click_a(accesskit::Role::ComboBox, tr("menu.language"));
    gui.click("Deutsch");
    gui.frames(2);
    // The draft language is shown before OK; the saved setting is unchanged.
    assert_eq!(i18n::current_language(), "de");
    assert_eq!(gui.app.cfg.language, "en");
    assert_eq!(gui.app.options_dlg.as_ref().unwrap().cfg.language, "de");
    assert!(gui.shows(tr("menu.file")));
    assert_ne!(tr("menu.file"), "File");
    gui.click(tr("btn.cancel"));
    gui.frames(2);
    assert!(gui.app.options_dlg.is_none());
    assert_eq!(i18n::current_language(), "en");
    assert_eq!(gui.app.cfg.language, "en");
    assert_eq!(tr("menu.file"), "File");

    gui.click(tr("menu.options").trim_end_matches(['.', '…']));
    gui.click_a(accesskit::Role::ComboBox, tr("menu.language"));
    gui.click("Deutsch");
    gui.click(tr("btn.ok"));
    assert_eq!(i18n::current_language(), "de");
    assert_eq!(gui.app.cfg.language, "de");
    assert!(gui.shows(tr("menu.file")));
    assert_ne!(tr("menu.file"), "File");
}

#[test]
fn settings_defaults_preserve_saved_workspaces_session_data_and_themes() {
    let mut gui = Gui::start("settings_defaults_data", None);
    gui.app.track_session = false;
    let tab = crate::config::SessionTab {
        paths: vec!["left.txt".into(), "right.txt".into()],
        ..Default::default()
    };
    gui.app.cfg.session = vec![tab.clone(), tab.clone()];
    gui.app.cfg.session_active = 1;
    gui.app.cfg.workspaces = vec![crate::config::Workspace {
        panels: Default::default(),
        name: "Saved comparison".into(),
        tabs: vec![tab],
    }];
    gui.app.cfg.recent_remotes = vec![crate::config::RecentRemote {
        host: "example.invalid".into(),
        ..Default::default()
    }];
    gui.app.cfg.rules_migrated = true;
    gui.app.cfg.tab_size = 8;
    gui.app.cfg.light_colors.name = "Custom Light".into();
    gui.app.cfg.dark_colors.name = "Custom Dark".into();
    gui.app
        .cfg
        .light_colors
        .ui
        .insert("background".into(), "#EEEEEE".into());
    gui.app
        .cfg
        .dark_colors
        .ui
        .insert("background".into(), "#222222".into());
    let before = gui.app.cfg.clone();
    gui.app.open_options(OptTab::General);
    gui.settle();
    gui.click(tr("btn.defaults"));
    gui.click(tr("btn.ok"));
    let cfg = &gui.app.cfg;
    assert_eq!(cfg.tab_size, Config::default().tab_size);
    assert_eq!(cfg.workspaces, before.workspaces);
    assert_eq!(cfg.session, before.session);
    assert_eq!(cfg.session_active, before.session_active);
    assert_eq!(cfg.recent_remotes, before.recent_remotes);
    assert_eq!(cfg.rules_migrated, before.rules_migrated);
    assert_eq!(cfg.light_colors, before.light_colors);
    assert_eq!(cfg.dark_colors, before.dark_colors);
}

/// A form's drop-down lists its choices as the chips' pick lists do: rows of one height,
/// read out as options of a list, the chosen one checked; a click picks one and closes it.
#[test]
fn a_settings_drop_down_lists_pick_rows() {
    use crate::core::folder::CompareMethod;
    let mut gui = Gui::start("settings_drop_down_rows", None);
    gui.app.open_options(OptTab::Folder);
    gui.settle();
    // The drop-down itself, not its label after it.
    let combo = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::ComboBox && named(w, tr("label.method")))
        .expect("the drop-down")
        .rect;
    gui.click_at(combo.center());
    let names = CompareMethod::ALL.map(|m| tr(m.key()));
    let rows: Vec<_> = gui
        .widgets
        .iter()
        .filter(|w| w.role == accesskit::Role::ListBoxOption && names.contains(&w.label.as_str()))
        .map(|w| (w.label.clone(), w.rect.height(), w.toggled))
        .collect();
    assert_eq!(rows.len(), names.len(), "{rows:?}");
    let height = super::widgets::pick_row_height();
    assert!(rows.iter().all(|r| (r.1 - height).abs() < 0.5), "{rows:?}");
    let chosen = tr(gui.app.cfg.folder.method.key());
    assert!(
        rows.iter()
            .all(|r| (r.2 == Some(accesskit::Toggled::True)) == (r.0 == chosen)),
        "only the method in use is checked: {rows:?}"
    );
    gui.click(tr(CompareMethod::Size.key()));
    assert!(
        !gui.widgets
            .iter()
            .any(|w| w.role == accesskit::Role::ListBoxOption
                && w.label == tr(CompareMethod::Date.key())),
        "picking closes the list"
    );
    gui.click(tr("btn.ok"));
    assert_eq!(gui.app.cfg.folder.method, CompareMethod::Size);
}

#[test]
fn settings_pages_keep_independent_scroll_positions() {
    let mut gui = Gui::start("settings_page_scroll", None);
    gui.screen = egui::vec2(640.0, 400.0);
    gui.app.open_options(OptTab::Compare);
    gui.settle();
    let compare_top = gui.widget(tr("opt.whitespace")).rect.top();
    gui.click(tr("opt.tab_general"));
    let font_top = gui.widget(tr("opt.ui_font")).rect.top();
    gui.events
        .push(Event::PointerMoved(egui::pos2(320.0, 200.0)));
    gui.events.push(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -160.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    gui.frames(12);
    assert!(!gui.shows(tr("opt.ui_font")) || gui.widget(tr("opt.ui_font")).rect.top() < font_top);
    gui.click(tr("opt.tab_compare"));
    assert_eq!(gui.widget(tr("opt.whitespace")).rect.top(), compare_top);
}

#[test]
fn theme_color_lists_preserve_scroll_only_within_the_editor_session() {
    let mut gui = Gui::start("theme_color_list_scroll", None);
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.frames(20);
    let first = gui.widget("bar_background").rect;
    gui.events.push(Event::PointerMoved(first.center()));
    gui.events.push(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -160.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    gui.frames(20);
    let scrolled = |gui: &Gui| {
        !gui.shows("bar_background") || gui.widget("bar_background").rect.top() < first.top()
    };
    assert!(scrolled(&gui));
    gui.click(tr("theme.section_diff"));
    gui.click(tr("theme.section_ui"));
    assert!(scrolled(&gui));
    gui.click(tr("btn.cancel"));
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.frames(20);
    assert_eq!(gui.widget("bar_background").rect.top(), first.top());
}

#[test]
fn theme_colors_are_named_and_filtered_by_changed_and_hard_to_read() {
    use crate::ui::theme_file::Section;
    let mut gui = Gui::start("theme_named_filters", None);
    // Light text on the light background: hard to read, and set in the theme.
    let dark = gui.app.cfg.dark_mode;
    let theme = if dark {
        &mut gui.app.cfg.dark_colors
    } else {
        &mut gui.app.cfg.light_colors
    };
    let bg = if dark { "#202020" } else { "#FFFFFF" };
    theme
        .colors_mut(Section::Ui)
        .insert("text".into(), bg.into());
    gui.app.open_theme_editor();
    gui.frames(20);
    // Each color by name, the key a theme file names it by under it.
    assert!(gui.shows(tr("color.ui.bar_background")));
    assert!(gui.shows("bar_background"));
    // A color hard to read says so, and against what.
    let warning = gui
        .widgets
        .iter()
        .find(|w| w.label.contains("4.5:1"))
        .unwrap_or_else(|| panic!("no contrast warning: {}", gui.describe()));
    assert!(
        warning.label.contains(tr("color.ui.bar_background"))
            || warning.label.contains(tr("color.ui.background")),
        "{}",
        warning.label
    );
    // Only the colors set are listed.
    gui.click(tr("theme.changed_only"));
    gui.frames(5);
    assert!(gui.shows("text") && !gui.shows("bar_background"));
    gui.click(tr("theme.changed_only"));
    // Only the colors hard to read.
    gui.click(tr("theme.low_contrast"));
    gui.frames(5);
    assert!(
        gui.shows("text") && !gui.shows("tooltip_background"),
        "{}",
        gui.describe()
    );
    // A color made readable stays listed while the filter is on, not to vanish as it is fixed.
    // The code field on the row of the `text` key, not another field with the same code.
    let key = gui.widget("text").rect;
    let field = gui
        .widgets
        .iter()
        .find(|w| {
            w.role == accesskit::Role::TextInput
                && w.rect.y_range().intersects(key.y_range())
                && w.rect.left() > key.right()
        })
        .map(|w| w.rect.center())
        .expect("the text color's code");
    gui.click_at(field);
    gui.key(Modifiers::COMMAND, Key::A);
    gui.type_text(if dark { "#F0F0F0" } else { "#101010" });
    gui.frames(5);
    assert!(gui.shows("text"), "{}", gui.describe());
    let fixed = if dark { "#F0F0F0" } else { "#101010" };
    assert!(gui.shows(fixed), "{}", gui.describe());
    // The preview shows a folder and a table compare too.
    gui.click(tr("theme.preview_folder"));
    gui.click(tr("theme.preview_table"));
    gui.frames(5);
    // Found by name in the language in use.
    gui.click(tr("theme.low_contrast"));
    // Search sits on the filter row under the section tabs.
    let tabs = gui.widget(tr("theme.section_syntax")).rect;
    let search = gui
        .widgets
        .iter()
        .find(|w| {
            w.role == accesskit::Role::TextInput
                && w.rect.top() >= tabs.bottom() - 2.0
                && (w.label.contains(tr("theme.search")) || w.label.is_empty())
        })
        .or_else(|| {
            gui.widgets.iter().find(|w| {
                w.role == accesskit::Role::TextInput && w.rect.top() >= tabs.bottom() - 2.0
            })
        })
        .map(|w| w.rect.center())
        .expect("the color filter");
    gui.click_at(search);
    gui.type_text(&tr("color.diff.gutter_background").to_lowercase());
    gui.frames(5);
    assert!(gui.shows("gutter_background"), "{}", gui.describe());
    assert!(!gui.shows("bar_background"));
}

#[test]
fn theme_editor_reopens_at_the_top_after_scrolling() {
    let mut gui = Gui::start("theme_editor_reopen_scroll", None);
    gui.screen = egui::vec2(640.0, 400.0);
    gui.app.cfg.high_contrast = true;
    gui.app.cfg.kde_colors = true;
    gui.app.open_theme_editor();
    gui.frames(20);
    let import_top = gui.widget(tr("theme.import")).rect.top();
    gui.click(tr("theme.preview"));
    gui.frames(20);
    gui.events
        .push(Event::PointerMoved(egui::pos2(320.0, 200.0)));
    gui.events.push(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -160.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    });
    gui.frames(20);
    assert!(
        !gui.shows(tr("theme.import")) || gui.widget(tr("theme.import")).rect.top() < import_top
    );
    gui.click(tr("btn.cancel"));
    gui.app.open_theme_editor();
    gui.frames(20);
    assert_eq!(gui.widget(tr("theme.import")).rect.top(), import_top);
}

#[test]
fn theme_preview_follows_window_height_until_toggled() {
    let mut gui = Gui::start("theme_preview_resize", None);
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.frames(20);
    let preview_gap = |gui: &Gui| {
        gui.widget(tr("theme.section_ui")).rect.top()
            - gui.widget(tr("theme.preview")).rect.bottom()
    };
    assert!(preview_gap(&gui) > 100.0);
    gui.screen = egui::vec2(640.0, 400.0);
    gui.frames(20);
    assert!(preview_gap(&gui) < 40.0);
    gui.click(tr("theme.preview"));
    gui.frames(20);
    assert!(preview_gap(&gui) > 100.0);
    gui.screen = SCREEN;
    gui.frames(20);
    gui.screen = egui::vec2(640.0, 400.0);
    gui.frames(20);
    assert!(preview_gap(&gui) > 100.0);
}

#[test]
fn settings_and_theme_actions_fit_at_the_minimum_window_size() {
    settings_fit("", 0.0, crate::ui::theme::MIN_WINDOW);
}

/// The fonts of some systems are wider than others, so rows that just fit with one go past the
/// dialog with another. Where this one is not installed, the desktop's is used.
#[test]
fn settings_fit_the_minimum_window_with_a_wide_font() {
    settings_fit("Verdana", 0.0, crate::ui::theme::MIN_WINDOW);
}

/// At the largest interface font the smallest window grows with the text, and the settings
/// still fit it in every language.
#[test]
fn settings_fit_the_grown_minimum_window_at_the_largest_interface_font() {
    let largest = *crate::config::FontChoice::UI_SIZES.end();
    let px = crate::ui::system_fonts::pt_to_px(largest);
    let size = crate::ui::theme::MIN_WINDOW * (px / crate::ui::system_fonts::CLASSIC_PX);
    // The inside of the smallest window at that size is no bigger than a 1280 × 720 screen.
    assert!(size.x <= 1280.0 && size.y <= 720.0, "{size:?}");
    settings_fit("", largest, size);
    // On such a screen, the smallest window leaves room for its title bar and the panels.
    let screen = egui::vec2(1280.0, 720.0);
    let kept = crate::ui::theme::min_window_on(Some(screen));
    assert!(kept.x < screen.x && kept.y < screen.y - 64.0, "{kept:?}");
    assert!(kept.x >= crate::ui::theme::MIN_WINDOW.x, "{kept:?}");
    assert_eq!(crate::ui::theme::min_window_on(None), size);
}

/// The Options dialog and the theme editor fit a window of `size` in every language, with the
/// interface font `family` at `ui_pt` points (empty and 0 = the desktop's).
fn settings_fit(family: &str, ui_pt: f32, size: egui::Vec2) {
    let viewport = Rect::from_min_size(Pos2::ZERO, size).expand(1.0);
    for language in i18n::languages().iter().map(|l| l.code.clone()) {
        let cfg = Config {
            language: language.clone(),
            ui_font: crate::config::FontChoice {
                family: family.into(),
                size: ui_pt,
            },
            ..config()
        };
        let mut gui = Gui::with_config("settings_minimum", cfg, None);
        gui.screen = size;
        gui.settle();
        assert!(
            (crate::ui::theme::min_window() - size).length() < 1.0,
            "{:?}",
            crate::ui::theme::min_window()
        );
        for tab in OptTab::ALL
            .map(|(tab, _, _)| tab)
            .into_iter()
            .chain([OptTab::Theme])
        {
            gui.app.open_options(tab);
            gui.frames(4);
            let dialog = popups(&gui)
                .into_iter()
                .max_by(|a, b| a.area().total_cmp(&b.area()))
                .expect("settings dialog");
            assert!(
                viewport.contains_rect(dialog),
                "{language} {ui_pt} pt {tab:?}: {dialog:?}"
            );
            for label in [tr("btn.ok"), tr("btn.cancel")] {
                assert!(
                    gui.widgets
                        .iter()
                        .any(|w| named(w, label) && viewport.contains_rect(w.rect)),
                    "{language} {ui_pt} pt: {label}"
                );
            }
            if tab == OptTab::Theme {
                assert!(gui.shows(tr("theme.import")) && gui.shows(tr("theme.export")));
                assert!(gui.shows(tr("theme.preview")));
            }
            gui.app.options_dlg = None;
            gui.frames(2);
        }
    }
}

#[test]
fn theme_chooser_lines_up_with_the_editor_button() {
    let mut gui = Gui::start("theme_chooser_align", None);
    gui.app.cfg.language = "zh-TW".into();
    crate::i18n::set_language("zh-TW");
    gui.app.open_options(OptTab::General);
    gui.settle();
    let edit = gui.widget(tr("theme.edit"));
    let combo = gui
        .widgets
        .iter()
        .rev()
        .find(|w| {
            w.role == accesskit::Role::ComboBox
                && w.rect.right() <= edit.rect.left()
                && w.rect.y_range().intersects(edit.rect.y_range().expand(8.0))
        })
        .unwrap_or_else(|| panic!("theme chooser\n{}", gui.describe()));
    let dy = (combo.rect.center().y - edit.rect.center().y).abs();
    assert!(
        dy < 1.0,
        "theme chooser {:?} and editor {:?} differ by {dy}\n{}",
        combo.rect,
        edit.rect,
        gui.describe()
    );
}

#[test]
fn theme_editor_opens_from_general_and_returns_to_the_options_draft() {
    let mut gui = Gui::start("theme_editor_from_general", None);
    gui.app.open_options(OptTab::General);
    let draft = &mut gui.app.options_dlg.as_mut().unwrap().cfg;
    draft.theme = crate::config::ThemeMode::Light;
    draft.tab_size = 8;
    draft.high_contrast = true;
    gui.settle();
    gui.click(tr("theme.edit"));
    assert!(gui.shows_text(tr("theme.editor")));
    let (_, look) = gui.app.visuals_dark.unwrap();
    assert!(look.high_contrast);
    assert!(!gui.app.stored_cfg().high_contrast);
    gui.click(tr("theme.dark"));
    gui.click(tr("btn.cancel"));
    let dialog = gui.app.options_dlg.as_ref().unwrap();
    assert!(matches!(dialog.tab, OptTab::General));
    assert_eq!(dialog.cfg.theme, crate::config::ThemeMode::Light);
    assert_eq!(dialog.cfg.tab_size, 8);

    gui.click(tr("theme.edit"));
    gui.click(tr("theme.dark"));
    gui.click(tr("theme.keep_edits"));
    let dialog = gui.app.options_dlg.as_ref().unwrap();
    assert!(matches!(dialog.tab, OptTab::General));
    assert_eq!(dialog.cfg.theme, crate::config::ThemeMode::Dark);
    assert_eq!(dialog.cfg.tab_size, 8);
}

#[test]
fn theme_editor_name_and_appearance_stay_on_one_row_without_overlap() {
    let mut gui = Gui::start("theme_editor_name_row", None);
    gui.app.cfg.language = "zh-TW".into();
    crate::i18n::set_language("zh-TW");
    gui.app.open_theme_editor();
    gui.frames(12);
    let name_label = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::Label && named(w, tr("theme.name")))
        .unwrap_or_else(|| panic!("name label\n{}", gui.describe()))
        .rect;
    let name = gui
        .widgets
        .iter()
        .find(|w| {
            w.role == accesskit::Role::TextInput
                && w.rect.y_range().intersects(name_label.y_range())
                && w.rect.left() >= name_label.right() - 2.0
        })
        .unwrap_or_else(|| panic!("name field\n{}", gui.describe()));
    let appearance = gui.widget(tr("theme.appearance"));
    let dark = gui.widget(tr("theme.dark"));
    let light = gui.widget(tr("theme.light"));
    assert!(
        appearance.rect.left() >= name.rect.right() - 1.0,
        "Appearance overlaps the name field\n{}",
        gui.describe()
    );
    // Dark / Light stay a content-sized track at the right edge of the row, in line
    // with the dialog's close button, not a strip across the dialog or beside the name.
    let track_left = dark.rect.left().min(light.rect.left());
    let track_right = dark.rect.right().max(light.rect.right());
    assert!(
        track_right - track_left < 220.0,
        "appearance control stretches too far ({track_right})\n{}",
        gui.describe()
    );
    assert!(
        (appearance.rect.center().y - dark.rect.center().y).abs() < 2.0
            && appearance.rect.right() <= track_left + 1.0,
        "Appearance is not just left of Dark / Light\n{}",
        gui.describe()
    );
    let close = gui
        .widgets
        .iter()
        .filter(|w| named(w, tr("btn.cancel")))
        .min_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
        .expect("close button");
    let gap = close.rect.right() - track_right;
    assert!(
        (0.0..=16.0).contains(&gap),
        "appearance is not at the right edge (gap {gap})\n{}",
        gui.describe()
    );
    assert!(
        (dark.rect.height() - light.rect.height()).abs() < 1.0
            && dark.rect.height() >= 20.0
            && dark.rect.height() <= widgets::segmented_height() + 2.0,
        "segment height dark={} light={} track={}",
        dark.rect.height(),
        light.rect.height(),
        widgets::segmented_height()
    );
}

#[test]
fn theme_editor_cancel_restores_the_system_theme_fallback() {
    let mut gui = Gui::start("theme_system_fallback", None);
    assert_eq!(gui.ctx.system_theme(), None);
    gui.app.cfg.theme = crate::config::ThemeMode::System;
    let original = gui.app.cfg.dark_mode;
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.settle();
    gui.click_a(
        accesskit::Role::RadioButton,
        tr(if original {
            "theme.light"
        } else {
            "theme.dark"
        }),
    );
    assert_ne!(gui.app.cfg.dark_mode, original);
    assert_eq!(gui.app.stored_cfg().dark_mode, original);
    gui.click(tr("btn.cancel"));
    assert_eq!(gui.app.cfg.theme, crate::config::ThemeMode::System);
    assert_eq!(gui.app.cfg.dark_mode, original);
}

#[test]
fn the_theme_editor_recolors_the_application_at_once_and_cancel_puts_it_back() {
    let mut gui = Gui::start("theme_editor", None);
    let built_in = gui.ctx.global_style().visuals.panel_fill;
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.settle();
    let d = gui.app.options_dlg.as_ref().expect("the options dialog");
    assert!(matches!(d.tab, OptTab::Theme));
    assert!(d.theme.is_some());
    assert!(gui.shows(tr("theme.import")) && gui.shows(tr("theme.export")));
    assert!(widgets::modal_open(&gui.ctx));
    let hex = gui
        .widgets
        .iter()
        .find(|w| w.label.starts_with('#'))
        .map(|w| w.label.clone())
        .expect("a color field");
    gui.click(&hex);
    gui.settle();
    assert!(widgets::modal_open(&gui.ctx));
    // A code that can't be read is said to be wrong when the field is left, not lost unsaid.
    gui.key(CMD, Key::A);
    gui.type_text("#12");
    gui.settle();
    gui.ctx.memory_mut(|m| m.stop_text_input());
    gui.settle();
    assert!(widgets::modal_open(&gui.ctx));
    let bad = crate::ui::theme_file::ThemeError::BadColor {
        key: "ui.bar_background".into(),
        value: "#12".into(),
    };
    assert!(gui.shows_text(&bad.to_string()), "no message for #12");
    assert!(gui.shows(&hex), "the field shows its color again");
    // So it is when another section is shown while the field has the focus: its row is gone.
    gui.click(&hex);
    gui.settle();
    gui.key(CMD, Key::A);
    gui.type_text("#34");
    gui.settle();
    assert!(gui.shows("#34"));
    let syntax = gui
        .widgets
        .iter()
        .find(|w| w.label.starts_with(tr("theme.section_syntax")))
        .map(|w| w.label.clone())
        .expect("the Syntax section");
    gui.click(&syntax);
    gui.settle();
    let bad = crate::ui::theme_file::ThemeError::BadColor {
        key: "ui.bar_background".into(),
        value: "#34".into(),
    };
    assert!(gui.shows_text(&bad.to_string()), "no message for #34");
    let ui = gui
        .widgets
        .iter()
        .find(|w| w.label.starts_with(tr("theme.section_ui")))
        .map(|w| w.label.clone())
        .expect("the UI section");
    gui.click(&ui);
    gui.settle();
    assert!(
        gui.shows(&hex),
        "the field shows its color, not what was typed"
    );
    // A changed color shows in the whole application at once, and is kept in the settings.
    gui.app
        .options_dlg
        .as_mut()
        .unwrap()
        .cfg
        .light_colors
        .ui
        .insert("background".into(), "#ABCDEF".into());
    gui.settle();
    let edited = egui::Color32::from_rgb(0xAB, 0xCD, 0xEF);
    assert_eq!(gui.ctx.global_style().visuals.panel_fill, edited);
    assert_eq!(theme::colors(false).text_background, edited);
    // Choosing the dark appearance in the editor switches the application to it. A code left
    // typed in the light one is said to be wrong, not lost unsaid.
    gui.click(&hex);
    gui.settle();
    gui.key(CMD, Key::A);
    gui.type_text("#56");
    gui.settle();
    gui.click(tr("theme.dark"));
    gui.settle();
    assert!(gui.app.cfg.dark_mode);
    let bad = crate::ui::theme_file::ThemeError::BadColor {
        key: "ui.bar_background".into(),
        value: "#56".into(),
    };
    assert!(gui.shows_text(&bad.to_string()), "no message for #56");
    assert!(
        !gui.shows("#56"),
        "the dark field doesn't show the light one's code"
    );
    assert!(gui.ctx.global_style().visuals.dark_mode);
    // The appearance changed from elsewhere while a code is typed: the field is left, so the
    // keys typed next don't change the other appearance.
    let chrome = gui
        .app
        .options_dlg
        .as_ref()
        .unwrap()
        .cfg
        .light_colors
        .ui
        .get("bar_background")
        .cloned();
    let dark_hex = gui
        .widgets
        .iter()
        .find(|w| w.label.starts_with('#'))
        .map(|w| w.label.clone())
        .expect("a color field");
    gui.click(&dark_hex);
    gui.settle();
    gui.key(CMD, Key::A);
    gui.type_text("#9");
    gui.settle();
    gui.app.options_dlg.as_mut().unwrap().cfg.theme = crate::config::ThemeMode::Light;
    gui.settle();
    assert!(!gui.app.cfg.dark_mode);
    assert!(!widgets::typing(&gui.ctx), "the field is left");
    gui.type_text("ABCDEF");
    gui.settle();
    assert_eq!(
        gui.app
            .options_dlg
            .as_ref()
            .unwrap()
            .cfg
            .light_colors
            .ui
            .get("bar_background")
            .cloned(),
        chrome
    );
    gui.click(tr("theme.dark"));
    gui.settle();
    // Cancel puts back the colors and the theme of before.
    gui.click(tr("btn.cancel"));
    gui.settle();
    assert!(gui.app.options_dlg.is_none());
    assert!(gui.app.cfg.light_colors.is_default());
    assert_eq!(gui.app.cfg.theme, ThemeMode::Light);
    assert_eq!(gui.ctx.global_style().visuals.panel_fill, built_in);
}

#[test]
fn ready_made_and_folder_themes_are_listed_and_load_with_their_colors_counted() {
    let mut gui = Gui::start("theme_presets", None);
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.settle();
    // A theme file put in the themes folder while the editor is open is listed when the list
    // opens.
    let dir = crate::ui::theme_folder::dir().unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(format!("gui-test-{}.json", std::process::id()));
    std::fs::write(
        &file,
        r##"{"name": "Gui Test Dusk", "light": {}, "dark": {"ui": {"background": "#202020"}}}"##,
    )
    .unwrap();
    gui.click_a(accesskit::Role::ComboBox, tr("theme.presets"));
    gui.settle();
    // The open list is the editor's: keys go to it.
    assert!(widgets::modal_open(&gui.ctx));
    std::fs::remove_file(&file).unwrap();
    assert!(gui.shows("Gui Test Dusk"));
    for name in [
        "Breeze",
        "Catppuccin Mocha",
        "Dracula",
        "Eldritch Cthulhu",
        "GitHub",
        "Paper",
        "Solarized",
        "Tokyo Night",
    ] {
        assert!(gui.shows(name), "{name} is not listed");
    }
    gui.click("Dracula");
    gui.settle();
    let d = gui.app.options_dlg.as_ref().unwrap();
    assert_eq!(d.cfg.light_colors.name, "Dracula");
    assert_eq!(d.cfg.dark_colors.name, "Dracula");
    assert!(gui.shows_text(&trf("theme.loaded_preset", &[("name", "Dracula".into())])));
    // Each section says how many colors the theme sets.
    let set = gui
        .app
        .options_dlg
        .as_ref()
        .unwrap()
        .cfg
        .light_colors
        .colors(crate::ui::theme_file::Section::Ui)
        .len();
    assert!(set > 0);
    assert!(gui.shows_text(&format!("{} · {set}", tr("theme.section_ui"))));
}

#[test]
fn kde_plasma_colors_set_the_appearance_and_loading_them_gives_a_copy_to_edit() {
    let mut gui = Gui::start("kde_colors", None);
    let built_in = gui.ctx.global_style().visuals.panel_fill;
    let scheme = crate::ui::theme_import::kde(
        "[Colors:Window]\nBackgroundNormal=32,35,38\nForegroundNormal=252,252,252\n\
         [General]\nColorScheme=BreezeDark\n",
    )
    .unwrap();
    // The scheme is dark although the theme is Light, and its colors are used.
    gui.app.cfg.kde_colors = true;
    gui.app.kde = Some((None, Some(scheme.clone())));
    gui.settle();
    assert!(gui.app.cfg.dark_mode);
    let surface = egui::Color32::from_rgb(32, 35, 38);
    assert_eq!(gui.ctx.global_style().visuals.panel_fill, surface);
    // The user's own dark colors are left as they were.
    assert!(gui.app.cfg.dark_colors.is_default());
    // Loading it into the editor makes it the edited dark theme and stops following KDE.
    gui.app.open_theme_editor();
    gui.settle();
    let mut editor = gui.app.options_dlg.as_mut().unwrap().theme.take().unwrap();
    let (error, _) = editor.take(
        &mut gui.app.options_dlg.as_mut().unwrap().cfg,
        scheme,
        String::new(),
    );
    gui.app.options_dlg.as_mut().unwrap().theme = Some(editor);
    let d = gui.app.options_dlg.as_ref().unwrap();
    assert!(!error && !d.cfg.kde_colors);
    assert_eq!(d.cfg.dark_colors.name, "BreezeDark");
    gui.settle();
    assert!(gui.app.kde.is_none());
    assert_eq!(gui.ctx.global_style().visuals.panel_fill, surface);
    // Turning KDE colors off without loading them puts back the theme of the settings.
    let d = gui.app.options_dlg.as_mut().unwrap();
    d.cfg.dark_colors = Default::default();
    d.cfg.theme = ThemeMode::Light;
    gui.settle();
    assert_eq!(gui.ctx.global_style().visuals.panel_fill, built_in);
}

/// While the KDE Plasma color scheme decides light or dark, the toolbar's dark mode button is
/// off (its tooltip says why): a click would only change a setting not seen until the scheme is
/// no longer used.
#[test]
fn the_dark_mode_button_is_off_while_kde_plasma_decides() {
    let mut gui = Gui::start("kde_dark_button", None);
    let scheme = crate::ui::theme_import::kde(
        "[Colors:Window]\nBackgroundNormal=239,240,241\nForegroundNormal=35,38,41\n",
    )
    .unwrap();
    gui.app.cfg.kde_colors = true;
    gui.app.kde = Some((None, Some(scheme)));
    gui.settle();
    let button = gui.widget(tr("view.dark_mode"));
    assert!(!button.enabled);
    let at = button.rect.center();
    let theme = gui.app.cfg.theme;
    for pressed in [true, false] {
        gui.events.push(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        gui.frame();
    }
    gui.settle();
    assert_eq!(gui.app.cfg.theme, theme);
    assert!(!gui.ctx.global_style().visuals.dark_mode);
    // With the scheme no longer used, the button switches the appearance again.
    gui.app.cfg.kde_colors = false;
    gui.settle();
    gui.click(tr("view.dark_mode"));
    assert!(gui.ctx.global_style().visuals.dark_mode);
}

#[test]
fn patches_are_generated_and_applied_for_review() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[("a.txt", "one\ntwo\nthree\n"), ("b.txt", "one\n2\nthree\n")],
    );
    let mut gui = Gui::start("patch", compare(&[d.join("a.txt"), d.join("b.txt")]));
    gui.menu(&[tr("menu.file"), tr("menu.export"), tr("menu.patch")]);
    let field = gui
        .widgets
        .iter()
        .rev()
        .find(|w| w.role == accesskit::Role::TextInput)
        .expect("the patch dialog asks for a file")
        .rect;
    gui.events.push(Event::PointerMoved(field.center()));
    gui.click_at(field.center());
    let out = d.join("changes.patch");
    gui.type_text(&out.display().to_string());
    gui.click(tr("btn.ok"));
    let written = read(&out);
    let parsed = patch::parse_unified(&written).unwrap();
    let original = vec!["one".to_string(), "two".into(), "three".into()];
    assert_eq!(
        patch::apply(&original, &parsed[0]).lines,
        ["one", "2", "three"]
    );

    // A patch whose names lead to a file next to it opens that file patched, to review.
    write(
        d,
        &[
            ("target.txt", "one\ntwo\nthree\n"),
            (
                "fix.patch",
                "--- a/target.txt\n+++ b/target.txt\n@@ -1,3 +1,3 @@\n one\n-two\n+2\n three\n",
            ),
        ],
    );
    gui.app.apply_patch_file(&d.join("fix.patch"));
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 2);
    assert_eq!(gui.text_view().panes[1].doc.lines, ["one", "2", "three"]);
    assert_eq!(read(&d.join("target.txt")), "one\ntwo\nthree\n");
    gui.key(CMD, Key::S);
    assert_eq!(read(&d.join("target.txt")), "one\n2\nthree\n");

    // Hunks that no longer fit are reported, naming the file.
    write(
        d,
        &[(
            "stale.patch",
            "--- a/target.txt\n+++ b/target.txt\n@@ -1,3 +1,3 @@\n one\n-zwei\n+2\n three\n",
        )],
    );
    gui.app.apply_patch_file(&d.join("stale.patch"));
    gui.settle();
    let errors = gui.errors();
    assert!(
        errors
            .iter()
            .any(|e| e.contains("target.txt") && e.contains('1')),
        "{errors:?}"
    );
}

#[test]
fn html_reports_are_saved_or_their_failure_shown() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n<two>\n"), ("b.txt", "one\n2\n")]);
    let mut gui = Gui::start("report", compare(&[d.join("a.txt"), d.join("b.txt")]));
    let out = d.join("report.html");
    gui.app.export_text_html_to(out.clone());
    gui.settle();
    let html = read(&out);
    assert!(html.contains("a.txt") && html.contains("&lt;two&gt;"));
    let saved = trf("msg.saved", &[("file", out.display().to_string())]);
    assert!(gui.toasts().contains(&(false, saved)), "{:?}", gui.toasts());

    let bad = d.join("missing folder").join("report.html");
    gui.app.export_text_html_to(bad.clone());
    gui.settle();
    assert!(!bad.exists());
    let errors = gui.errors();
    assert!(
        errors.iter().any(|e| e.contains("missing folder")),
        "{errors:?}"
    );
}

#[test]
fn files_changed_outside_are_reloaded_unless_edited() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\ntwo\n"), ("b.txt", "one\n2\n")]);
    let mut gui = Gui::start(
        "outside_changes",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );

    std::fs::write(d.join("b.txt"), "one\ntwo\n").unwrap();
    touch_later(&d.join("b.txt"), 5);
    gui.refocus();
    assert_eq!(gui.text_view().panes[1].doc.lines, ["one", "two"]);
    assert!(gui.text_view().diff.blocks.is_empty());

    // An edited side is kept, and reloading it is offered.
    gui.key(Modifiers::NONE, Key::ArrowRight);
    gui.key(CMD, Key::End);
    gui.events.push(Event::Paste("mine\n".into()));
    gui.frames(2);
    std::fs::write(d.join("b.txt"), "theirs\n").unwrap();
    touch_later(&d.join("b.txt"), 10);
    gui.refocus();
    assert_eq!(gui.text_view().panes[1].doc.lines, ["one", "two", "mine"]);
    gui.click(tr("btn.reload"));
    assert_eq!(gui.text_view().panes[1].doc.lines, ["theirs"]);
}

#[test]
fn a_long_path_leaves_reload_and_ignore_in_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().join("a-long-folder-name-".repeat(8));
    std::fs::create_dir(&d).unwrap();
    write(&d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let mut gui = Gui::start(
        "outside_changes_long",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    gui.screen = egui::vec2(640.0, 400.0);
    gui.settle();
    gui.key(Modifiers::NONE, Key::ArrowRight);
    gui.key(CMD, Key::End);
    gui.events.push(Event::Paste("mine\n".into()));
    gui.frames(2);
    std::fs::write(d.join("b.txt"), "theirs\n").unwrap();
    touch_later(&d.join("b.txt"), 10);
    gui.refocus();
    let window = Rect::from_min_size(Pos2::ZERO, gui.screen);
    let message = gui
        .widgets
        .iter()
        .find(|w| w.label.contains("b.txt") && w.label.contains("another program"))
        .expect("the change is told")
        .rect;
    assert!(window.contains_rect(message), "{message:?}");
    for label in [tr("btn.reload"), tr("btn.ignore")] {
        let button = gui.widget(label).rect;
        assert!(window.contains_rect(button), "{label}: {button:?}");
        assert!(
            !button.intersects(message),
            "{label}: {button:?} {message:?}"
        );
    }
    gui.click(tr("btn.reload"));
    assert_eq!(gui.text_view().panes[1].doc.lines, ["theirs"]);
}

#[test]
fn keys_pressed_away_from_the_text_leave_the_files_alone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let text = "one\ntwo\nthree\ntwo\n";
    write(d, &[("a.txt", text), ("b.txt", text)]);
    let lines = |gui: &Gui| {
        let panes = &gui.text_view().panes;
        [panes[0].doc.lines.clone(), panes[1].doc.lines.clone()]
    };
    let unchanged = ["one", "two", "three", "two"];
    // A match is selected, and the keyboard is in the find field.
    let found = |name| {
        let mut gui = Gui::start(name, compare(&[d.join("a.txt"), d.join("b.txt")]));
        gui.key(CMD, Key::F);
        gui.type_text("w");
        gui.key(Modifiers::NONE, Key::Enter);
        assert_eq!(gui.text_view().caret_text().as_deref(), Some("w"));
        gui
    };
    // Tab and Shift+Tab move the keyboard on, from the field and from control to control.
    for back in [false, true] {
        let mut gui = found("keys_tab");
        let mut stops = Vec::new();
        for _ in 0..12 {
            gui.tab(back);
            assert_eq!(lines(&gui), [unchanged, unchanged], "back {back} {stops:?}");
            stops.extend(gui.focus.as_ref().map(|w| w.label.clone()));
        }
        stops.dedup();
        assert!(stops.len() > 3, "back {back}: {stops:?}");
    }
    // What is pressed or typed on a button is not for the files. The button is Word wrap,
    // which only changes the view: Shift+Tab first reaches Export HTML, which would ask
    // where to save a report.
    let wrap = tr("cmd.word_wrap");
    for key in [Key::Enter, Key::Space, Key::Backspace, Key::Delete] {
        let mut gui = found("keys_on_button");
        for _ in 0..8 {
            gui.tab(true);
            if gui
                .focus
                .as_ref()
                .is_some_and(|w| w.label.starts_with(wrap))
            {
                break;
            }
        }
        assert!(
            gui.focus
                .as_ref()
                .is_some_and(|w| w.label.starts_with(wrap)),
            "{key:?}: {:?}",
            gui.focus.as_ref().map(|w| &w.label)
        );
        let caret = gui.text_view().caret().map(|c| (c.anchor, c.pos));
        let asked = crate::ui::file_dialog::asked();
        gui.key(Modifiers::NONE, key);
        gui.type_text("Z");
        assert_eq!(lines(&gui), [unchanged, unchanged], "{key:?}");
        assert_eq!(
            crate::ui::file_dialog::asked(),
            asked,
            "{key:?} asked for a file"
        );
        assert_eq!(
            gui.text_view().caret().map(|c| (c.anchor, c.pos)),
            caret,
            "{key:?}"
        );
    }
    // A click in the text takes the keyboard back.
    let mut gui = found("keys_click_back");
    gui.tab(true);
    let line = gui.text_view().caret().unwrap().pos.0;
    assert_eq!(line, 1);
    gui.click_at(egui::pos2(200.0, 500.0));
    assert!(gui.focus.is_none() || gui.focus.as_ref().unwrap().role == accesskit::Role::Document);
    gui.type_text("Z");
    assert_ne!(lines(&gui)[0], unchanged);
}

#[test]
fn tab_in_the_text_indents_and_stays_there() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let text = "    one\n    two\n";
    write(d, &[("a.txt", text), ("b.txt", text)]);
    let mut gui = Gui::start("text_tab", compare(&[d.join("a.txt"), d.join("b.txt")]));
    gui.key(Modifiers::NONE, Key::ArrowDown);
    gui.key(Modifiers::NONE, Key::Enter);
    assert!(gui.text_view().caret().is_some());
    let line = |gui: &Gui| {
        let c = gui.text_view().caret().unwrap();
        gui.text_view().panes[c.pane].doc.lines[c.pos.0].clone()
    };
    let before = line(&gui);
    for _ in 0..2 {
        gui.key(Modifiers::NONE, Key::Tab);
        assert!(
            gui.focus.is_none(),
            "{:?}",
            gui.focus.as_ref().map(|w| &w.label)
        );
    }
    gui.type_text("Q");
    let after = line(&gui);
    assert!(
        after.len() > before.len() + 1 && after.contains('Q'),
        "{after:?}"
    );
    gui.key(Modifiers::SHIFT, Key::Tab);
    assert!(gui.focus.is_none());
    assert!(line(&gui).len() < after.len());
    // Escape puts the cursor away, and Tab then moves through the controls.
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.text_view().caret().is_none());
    let kept = line_all(&gui);
    gui.tab(false);
    gui.tab(false);
    assert!(gui.focus.is_some());
    assert_eq!(line_all(&gui), kept);
}

/// The lines of both panes of the text compare shown.
fn line_all(gui: &Gui) -> Vec<Vec<String>> {
    let panes = &gui.text_view().panes;
    panes.iter().map(|p| p.doc.lines.clone()).collect()
}

#[test]
fn a_missing_side_opens_empty_to_be_created() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n")]);
    let mut gui = Gui::start(
        "missing_side",
        compare(&[d.join("a.txt"), d.join("new.txt")]),
    );
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    gui.key(CMD.plus(ALT), Key::ArrowRight);
    gui.key(CMD, Key::S);
    assert_eq!(read(&d.join("new.txt")), "one\n");
}

#[test]
fn more_than_three_sides_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let sides: Vec<PathBuf> = ["a", "b", "c", "d"].iter().map(|n| d.join(n)).collect();
    for s in &sides {
        std::fs::create_dir_all(s).unwrap();
        write(s, &[("same.txt", "one\n")]);
    }
    let gui = Gui::start("too_many_sides", compare(&sides));
    assert!(gui.app.tabs.is_empty());
    let errors = gui.errors();
    let expected = trf("msg.too_many_paths", &[("n", "4".into())]);
    assert!(errors.iter().any(|e| e.contains(&expected)), "{errors:?}");
}

#[cfg(unix)]
#[test]
fn files_that_cannot_be_read_are_reported() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n"), ("locked.txt", "two\n")]);
    let locked = d.join("locked.txt");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&locked).is_ok() {
        return; // running as root
    }
    let gui = Gui::start("open_error", compare(&[d.join("a.txt"), locked]));
    assert!(gui.app.tabs.is_empty());
    let errors = gui.errors();
    assert!(
        errors.iter().any(|e| e.contains("locked.txt")),
        "{errors:?}"
    );
}

/// The widths of the menus of the menu bar, opened one by one.
fn menu_widths(gui: &mut Gui) -> Vec<(&'static str, f32)> {
    let mut widths = Vec::new();
    for key in MENUS {
        gui.click_menu(tr(key));
        gui.frames(3);
        let open: Vec<f32> = popups(gui).iter().map(|r| r.width()).collect();
        assert_eq!(open.len(), 1, "{key}: {open:?}");
        widths.push((key, open[0]));
        gui.click_menu(tr(key));
        gui.frames(3);
    }
    widths
}

#[test]
fn menus_are_measured_with_their_submenus_contents() {
    let ctx = egui::Context::default();
    let long = "A submenu item much longer than the title of its submenu";
    let mut widths = Vec::new();
    for _ in 0..2 {
        widths.clear();
        ctx.run_pass(egui::RawInput::default(), |ctx| {
            for (layer, list) in [(MENU_MEASURE, false), (MENU_MEASURE, true)] {
                let shown = egui::Area::new(egui::Id::unique(layer).with(list)).show(ctx, |ui| {
                    let mut ui = ui.new_child(egui::UiBuilder::new().layer_id(egui::LayerId::new(
                        egui::Order::Middle,
                        egui::Id::unique(layer),
                    )));
                    // As the menus are measured (see `OxideMergeApp::menu_width`).
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    let add = |ui: &mut egui::Ui| {
                        let _ = ui.button(long);
                    };
                    let r = if list {
                        submenu_list(&mut ui, "Export", add)
                    } else {
                        submenu(&mut ui, "Export", add)
                    };
                    ui.min_rect().width().max(r.response.rect.width())
                });
                widths.push(shown.inner);
            }
        })
        .textures_delta
        .clear();
    }
    // The style first: `fonts` holds the context's lock, which `style` also needs.
    let font = egui::TextStyle::Button.resolve(&ctx.global_style());
    let text = ctx.fonts_mut(|f| {
        f.layout_no_wrap(long.into(), font, egui::Color32::WHITE)
            .size()
            .x
    });
    // A submenu's items widen every menu; a list of recent paths never does.
    assert!(widths[0] >= text, "{widths:?} {text}");
    assert!(widths[1] < text, "{widths:?} {text}");
    // Menus never open narrower than the minimum.
    widgets::set_menu_width(&ctx, 10.0);
    assert_eq!(widgets::menu_width(&ctx), widgets::MENU_MIN_WIDTH);
}

#[test]
fn menu_checks_line_up_whether_on_or_off() {
    let ctx = egui::Context::default();
    let mut rects = Vec::new();
    ctx.run_pass(egui::RawInput::default(), |ctx| {
        egui::Area::new(egui::Id::unique("checks")).show(ctx, |ui| {
            for on in [true, false] {
                rects.push(widgets::menu_check(ui, on, "Tree mode", "").rect);
            }
        });
    })
    .textures_delta
    .clear();
    assert_eq!(rects[0].width(), rects[1].width(), "{rects:?}");
}

#[test]
fn submenus_are_measured_with_their_arrow() {
    let ctx = egui::Context::default();
    let mut widths = Vec::new();
    for _ in 0..2 {
        widths.clear();
        ctx.run_pass(egui::RawInput::default(), |ctx| {
            for layer in [MENU_MEASURE, "elsewhere"] {
                let shown = egui::Area::new(egui::Id::unique(layer)).show(ctx, |ui| {
                    submenu(ui, "Export", |_| ());
                });
                widths.push(shown.response.rect.width());
            }
        })
        .textures_delta
        .clear();
    }
    // Only where the menus are measured, as menus draw the arrow themselves.
    let spacing = ctx.global_style().spacing.item_spacing.x;
    assert!(widths[0] > widths[1] + spacing, "{widths:?}");
}

#[test]
fn menus_scroll_under_their_button_in_short_windows() {
    let mut gui = Gui::start("short_menus", None);
    // The smallest window the app allows.
    gui.screen = egui::vec2(640.0, 400.0);
    gui.frames(3);
    let mut tallest = 0.0_f32;
    for key in MENUS {
        let button = gui.click_menu(tr(key));
        gui.frames(3);
        let open = popups(&gui);
        assert_eq!(open.len(), 1, "{key}: {open:?}");
        let menu = open[0];
        assert!(
            menu.top() >= button.bottom() - 1.0,
            "{key} at {menu:?} under {button:?}"
        );
        assert!(
            menu.bottom() <= gui.screen.y,
            "{key} at {menu:?} is cut off"
        );
        tallest = tallest.max(menu.bottom());
        gui.click_menu(tr(key));
        gui.frames(3);
    }
    // The File menu is longer than the window is tall, so it takes all the room there is.
    assert!(tallest > gui.screen.y - 20.0, "{tallest}");
    // Its items further down come into view as the arrow keys reach them.
    gui.click_menu(tr(MENUS[0]));
    gui.frames(3);
    let mut lowest = 0.0_f32;
    for _ in 0..40 {
        gui.key(Modifiers::NONE, Key::ArrowDown);
        gui.frames(2);
        let item = gui.focus.clone().expect("an item has the keyboard");
        assert!(
            item.rect.bottom() <= gui.screen.y,
            "{:?} at {:?} is out of view",
            item.label,
            item.rect
        );
        lowest = lowest.max(item.rect.bottom());
    }
    assert!(lowest > gui.screen.y - 60.0, "{lowest}");
}

#[test]
fn menus_too_tall_for_the_window_scroll_while_the_pointer_rests_on_their_arrows() {
    let mut gui = Gui::start("menu_arrows", None);
    gui.screen = egui::vec2(640.0, 400.0);
    gui.frames(3);
    gui.click_menu(tr(MENUS[0]));
    gui.frames(3);
    let menu = *popups(&gui).first().expect("the File menu is open");
    // Where the first item is, if it is still in view.
    let first = |gui: &Gui| {
        gui.widgets
            .iter()
            .find(|w| named(w, tr("menu.new")) && menu.contains(w.rect.center()))
            .map(|w| w.rect.top())
    };
    let top = first(&gui).expect("the first item shows");
    // A click on an arrow neither closes the menu nor picks the item under it.
    let shown = |gui: &Gui| popups(gui).len();
    let rest = |gui: &mut Gui, y: f32, frames: usize| {
        gui.events
            .push(Event::PointerMoved(egui::pos2(menu.center().x, y)));
        gui.frames(frames);
    };
    gui.click_at(egui::pos2(menu.center().x, menu.bottom() - 12.0));
    assert_eq!(shown(&gui), 1, "the menu stays open");
    // Scrolled a little, it has an arrow at the top too.
    rest(&mut gui, menu.bottom() - 12.0, 10);
    gui.click_at(egui::pos2(menu.center().x, menu.top() + 12.0));
    assert_eq!(shown(&gui), 1, "the menu stays open");
    rest(&mut gui, menu.bottom() - 12.0, 60);
    assert!(
        first(&gui).is_none_or(|y| y < top - 40.0),
        "{:?} from {top}",
        first(&gui)
    );
    assert!(
        gui.app.open_dlg.is_none(),
        "resting on the arrow picks nothing"
    );
    // Long enough to scroll all the way up from wherever it got to, however long the menu.
    rest(&mut gui, menu.top() + 12.0, 200);
    assert_eq!(first(&gui), Some(top));
    // Opened again, it starts at the top, however far down it was left.
    rest(&mut gui, menu.bottom() - 12.0, 60);
    assert_ne!(first(&gui), Some(top));
    gui.click_menu(tr(MENUS[0]));
    gui.frames(3);
    gui.click_menu(tr(MENUS[0]));
    gui.frames(3);
    assert_eq!(first(&gui), Some(top));
    // The clicks taken back on the arrows leave the next click to work as ever.
    let tabs = gui.app.tabs.len();
    gui.click_at(egui::pos2(menu.center().x, top + 8.0));
    assert_eq!(shown(&gui), 0, "an item closes the menu");
    assert_eq!(gui.app.tabs.len(), tabs + 1, "New opened a tab");
}

#[test]
fn submenus_out_of_sight_or_under_an_arrow_do_not_open() {
    let mut gui = Gui::start("hidden_submenus", None);
    gui.screen = egui::vec2(640.0, 400.0);
    gui.frames(3);
    let file = gui.click_menu(tr(MENUS[0]));
    gui.frames(3);
    let menu = *popups(&gui).first().expect("the File menu is open");
    // Resting on the bottom arrow, the File menu scrolls its submenus under it.
    let at = egui::pos2(menu.center().x, menu.bottom() - 12.0);
    let mut under = false;
    for _ in 0..60 {
        gui.events.push(Event::PointerMoved(at));
        gui.frame();
        under |= file_submenu_at(&gui, at);
        assert_eq!(popups(&gui).len(), 1, "a submenu opened under the arrow");
    }
    assert!(under, "no submenu went under the arrow");
    // Scrolled down, the submenus near its top are out of sight, over the menu bar.
    let hidden = file_submenu_within(&gui, file)
        .expect("no submenu went out of sight under the File button");
    gui.events.push(Event::PointerMoved(hidden));
    gui.frames(10);
    assert_eq!(popups(&gui).len(), 1, "a submenu out of sight opened");
    // One in sight opens as ever.
    let export = gui
        .widgets
        .iter()
        .find(|w| named(w, tr("menu.export")) && menu.contains(w.rect.center()))
        .expect("Export is in sight")
        .rect;
    gui.events.push(Event::PointerMoved(export.center()));
    gui.frames(10);
    assert_eq!(popups(&gui).len(), 2, "Export opened");
}

#[test]
fn submenus_kept_from_opening_under_the_pointer_still_take_the_keyboard() {
    let mut gui = Gui::start("hidden_submenus_keyboard", None);
    gui.screen = egui::vec2(640.0, 400.0);
    gui.frames(3);
    let file = gui.click_menu(tr(MENUS[0]));
    gui.frames(3);
    let menu = *popups(&gui).first().expect("the File menu is open");
    let at = egui::pos2(menu.center().x, menu.bottom() - 12.0);
    gui.events.push(Event::PointerMoved(at));
    gui.frames(60);
    // The pointer left where the submenus near the top went out of sight, once they stop.
    gui.events.push(Event::PointerMoved(file.center()));
    gui.frames(10);
    let hidden = file_submenu_within(&gui, file)
        .expect("no submenu went out of sight under the File button");
    gui.events.push(Event::PointerMoved(hidden));
    gui.frames(3);
    assert!(
        file_submenu_at(&gui, hidden),
        "the submenu under the File button moved away"
    );
    let mut reached = Vec::new();
    for _ in 0..40 {
        gui.key(Modifiers::NONE, Key::ArrowUp);
        gui.frames(2);
        reached.extend(gui.focus.as_ref().map(|w| w.label.clone()));
    }
    assert!(
        reached.iter().any(|l| l == tr("menu.projects_jobs")),
        "{reached:?}"
    );
}

#[test]
fn menus_open_equally_wide() {
    let same = |widths: &[(&str, f32)]| widths.iter().all(|(_, w)| (w - widths[0].1).abs() < 0.01);
    let mut fresh = Vec::new();
    for lang in ["en", "ja", "zh-TW"] {
        let cfg = Config {
            language: lang.into(),
            ..config()
        };
        let widths = menu_widths(&mut Gui::with_config("menus_open_equally_wide", cfg, None));
        assert!(same(&widths), "{lang}: {widths:?}");
        fresh.push(widths[0].1);
    }
    // The fonts change a frame after the language.
    let cfg = Config {
        language: "ja".into(),
        ..config()
    };
    let mut gui = Gui::with_config("menus_open_equally_wide", cfg, None);
    gui.app.cfg.language = "zh-TW".into();
    gui.settle();
    let widths = menu_widths(&mut gui);
    assert!(same(&widths), "switched: {widths:?}");
    assert!(
        (widths[0].1 - fresh[2]).abs() < 0.01,
        "{widths:?} {fresh:?}"
    );
}

#[test]
fn requested_locks_reach_folder_and_image_views() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let roots: Vec<_> = ["left", "right"].iter().map(|n| d.join(n)).collect();
    for p in &roots {
        std::fs::create_dir(p).unwrap();
    }
    let request = |paths| {
        Some(OpenRequest {
            paths,
            read_only: vec![true, true],
            ..Default::default()
        })
    };
    let gui = Gui::start("locked_folders", request(roots));
    let Content::Folder(v) = &gui.app.tabs[0].content else {
        panic!("folder view");
    };
    assert_eq!(v.read_only, [true, true]);
    let images: Vec<_> = ["left.png", "right.png"]
        .iter()
        .map(|n| d.join(n))
        .collect();
    for (i, path) in images.iter().enumerate() {
        image::RgbaImage::from_pixel(1, 1, image::Rgba([i as u8 * 255, 0, 0, 255]))
            .save(path)
            .unwrap();
    }
    let before = std::fs::read(&images[0]).unwrap();
    let mut gui = Gui::start("locked_images", request(images.clone()));
    let Content::Image(v) = &mut gui.app.tabs[0].content else {
        panic!("image view");
    };
    assert_eq!(v.read_only, [true, true]);
    v.first_diff();
    v.copy_current(false);
    v.save().unwrap();
    assert!(!v.is_modified());
    assert_eq!(std::fs::read(&images[0]).unwrap(), before);
}

/// OK in Options gives open image compares its image settings: turning on Line up moved rows
/// compares an open tab again, with its rows lined up.
#[test]
fn image_options_reach_open_image_compares() {
    let dir = tempfile::tempdir().unwrap();
    let images: Vec<_> = ["a.png", "b.png"]
        .iter()
        .map(|n| dir.path().join(n))
        .collect();
    // Each row its own shade; the second image lacks rows 2 to 7, so all below them moved up.
    let row = |y: u32| image::Rgba([(y * 3) as u8, 0, 0, 255]);
    let a = image::RgbaImage::from_fn(16, 64, |_, y| row(y));
    let b = image::RgbaImage::from_fn(16, 58, |_, y| row(if y < 2 { y } else { y + 6 }));
    a.save(&images[0]).unwrap();
    b.save(&images[1]).unwrap();
    let request = Some(OpenRequest {
        paths: images,
        ..Default::default()
    });
    let mut gui = Gui::start("image_options", request);
    let regions = |gui: &Gui| match &gui.app.tabs[0].content {
        Content::Image(v) => v.diff_position().1,
        _ => panic!("image view"),
    };
    // Compared where they are, the rows that moved differ too: one region over them all.
    assert_eq!(regions(&gui), 1);
    let place = |gui: &Gui| match &gui.app.tabs[0].content {
        Content::Image(v) => v.status_line(),
        _ => panic!("image view"),
    };
    let before = place(&gui);
    let mut cfg = gui.app.cfg.clone();
    cfg.image_align_rows = true;
    gui.app.apply_options(cfg, false);
    // Lined up, only the six rows the first image alone has differ.
    assert_ne!(
        place(&gui),
        before,
        "the open compare was not compared again"
    );
    assert!(
        place(&gui).starts_with(&format!("{} ", 6 * 16)),
        "{}",
        place(&gui)
    );
}

/// Escape unselects the region selected in an image compare and leaves the tab open; with
/// none selected, it closes the tab as in any view.
#[test]
fn escape_unselects_an_image_region_before_closing_the_tab() {
    let dir = tempfile::tempdir().unwrap();
    let images: Vec<_> = ["left.png", "right.png"]
        .iter()
        .map(|n| dir.path().join(n))
        .collect();
    for (i, path) in images.iter().enumerate() {
        image::RgbaImage::from_pixel(8, 8, image::Rgba([i as u8 * 255, 0, 0, 255]))
            .save(path)
            .unwrap();
    }
    let mut gui = Gui::start(
        "image_escape",
        Some(OpenRequest {
            paths: images,
            ..Default::default()
        }),
    );
    gui.frames(2);
    let Content::Image(v) = &mut gui.app.tabs[0].content else {
        panic!("image view");
    };
    v.first_diff();
    assert!(v.handles_escape(), "a region is selected");
    // In focus mode Escape leaves it first, and the region stays selected.
    gui.app.toggle_focus_diff();
    gui.frames(2);
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert!(!gui.app.focus_diff, "Escape left focus mode");
    let Content::Image(v) = &gui.app.tabs[0].content else {
        panic!("image view");
    };
    assert!(v.handles_escape(), "the region is still selected");
    // A dialog open over the view takes Escape to close, and the region stays selected.
    gui.app.about = true;
    gui.frames(2);
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert!(!gui.app.about, "Escape closes the dialog");
    let Content::Image(v) = &gui.app.tabs[0].content else {
        panic!("image view");
    };
    assert!(v.handles_escape(), "the region is still selected");
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert_eq!(gui.app.tabs.len(), 1, "the compare stays open");
    let Content::Image(v) = &gui.app.tabs[0].content else {
        panic!("image view");
    };
    assert!(!v.handles_escape(), "Escape unselected the region");
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert!(gui.app.tabs.is_empty(), "a second Escape closes the tab");
}

#[test]
fn projects_round_trip_labels_locks_and_move_with_their_files() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original");
    std::fs::create_dir(&original).unwrap();
    write(&original, &[("a.txt", "old\n"), ("b.txt", "new\n")]);
    let paths = vec![original.join("a.txt"), original.join("b.txt")];
    let labels = vec![Some("Original".into()), Some("Edited".into())];
    let gui = Gui::start(
        "project_metadata",
        Some(OpenRequest {
            paths,
            descriptions: labels.clone(),
            read_only: vec![true, false],
            ..Default::default()
        }),
    );
    let file = original.join("compare.oxmproj");
    let project = gui.app.tabs[0]
        .project()
        .unwrap()
        .relative_to(&file)
        .unwrap();
    assert_eq!(project.paths, ["a.txt", "b.txt"]);
    assert_eq!(project.descriptions, labels);
    assert_eq!(project.read_only, [true, false]);
    project.save(&file).unwrap();
    let moved = dir.path().join("moved");
    std::fs::rename(&original, &moved).unwrap();
    let request = project_request(&moved.join("compare.oxmproj")).unwrap();
    let gui = Gui::start("project_reopened", Some(request));
    let view = gui.text_view();
    assert!(view.panes[0].doc.read_only);
    assert!(!view.panes[1].doc.read_only);
    assert_eq!(view.panes[0].doc.description.as_deref(), Some("Original"));
    assert_eq!(view.panes[1].doc.description.as_deref(), Some("Edited"));
    assert_eq!(
        view.panes[0].doc.path.as_deref(),
        Some(moved.join("a.txt").as_path())
    );
}

#[test]
fn applying_byte_patches_preserves_boms_and_crlf() {
    for (old, new) in [
        ("foo\nbar\n", "foo"),
        ("one\r\n", "one\n"),
        ("", "\u{feff}"),
        ("\u{feff}old\r\n", "\u{feff}new\r\n"),
        ("one\r\ntwo\n", "ONE\r\ntwo\n"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        write(d, &[("target.txt", old)]);
        let a = text::doc_from_bytes(None, old.as_bytes(), Some(text::TextEncoding::Utf8));
        let b = text::doc_from_bytes(None, new.as_bytes(), Some(text::TextEncoding::Utf8));
        let input = patch::PatchInput {
            name_a: "a/target.txt",
            name_b: "b/target.txt",
            date_a: "",
            date_b: "",
            a: &a.lines,
            b: &b.lines,
            final_newline_a: a.final_newline,
            final_newline_b: b.final_newline,
        };
        let opts = crate::core::diff::DiffOptions {
            ignore_eol: false,
            ignore_codepage: false,
            ..Default::default()
        };
        let patch =
            patch::make_doc_patch(&input, &[&a, &b], &opts, PatchStyle::Unified, 3).unwrap();
        std::fs::write(d.join("fix.patch"), patch).unwrap();
        let mut gui = Gui::start("patch_formats", None);
        gui.app.apply_patch_file(&d.join("fix.patch"));
        assert!(gui.errors().is_empty(), "{:?}", gui.errors());
        gui.app.tabs.last_mut().unwrap().save().unwrap();
        assert_eq!(std::fs::read(d.join("target.txt")).unwrap(), new.as_bytes());
    }
}

#[test]
fn csv_multiline_cells_open_edit_and_save_in_the_real_view() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.csv", "id,note\r\n1,\"old\r\nworld\"\r\n"),
            ("b.csv", "id,note\r\n1,\"new\r\nworld\"\r\n"),
        ],
    );
    let mut gui = Gui::start(
        "table_cell_edit",
        compare(&[d.join("a.csv"), d.join("b.csv")]),
    );
    assert!(gui.shows("Record"));
    assert!(gui.shows_text("old"));
    gui.click("old\r\nworld");
    gui.click("old\r\nworld");
    assert!(gui.shows("Edit cell"));
    gui.key(CMD, Key::A);
    gui.type_text("edited, value\nnext");
    gui.click("OK");
    gui.key(CMD, Key::S);
    assert_eq!(
        read(&d.join("a.csv")),
        "id,note\r\n1,\"edited, value\nnext\"\r\n"
    );
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn folder_review_reopens_without_sources_and_keeps_annotations_and_options() {
    let source = tempfile::tempdir().unwrap();
    let d = source.path();
    write(
        d,
        &[
            ("left/a.txt", "Hello\n"),
            ("right/a.txt", "hello\n"),
            ("left/skip.tmp", "skip"),
        ],
    );
    let mut cfg = config();
    cfg.diff.ignore_case = true;
    cfg.filter = "*.txt".into();
    let mut original = Gui::with_config(
        "review_capture",
        cfg,
        compare(&[d.join("left"), d.join("right")]),
    );
    let out = tempfile::tempdir().unwrap();
    let bundle = out.path().join("review.oxmreview");
    if let Content::Folder(view) = &mut original.app.tabs[0].content {
        view.notes
            .insert("a.txt".into(), "Check <this> & that".into());
        view.save_review(&bundle, false).unwrap();
    } else {
        panic!("Expected a folder comparison");
    }
    drop(original);
    drop(source);
    let mut gui = Gui::start("review_reopen", compare(&[bundle]));
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder review");
    };
    assert_eq!(view.notes["a.txt"], "Check <this> & that");
    assert!(view.read_only.iter().all(|&value| value));
    assert!(view.items.iter().all(|i| i.name != "skip.tmp"));
    assert_eq!(view.outcome(), Outcome::Identical);
    let html = view.report(ReportFormat::Html, &gui.app.cfg);
    assert!(html.contains("Check &lt;this&gt; &amp; that"));
    gui.app.cfg.diff.ignore_case = false;
    gui.app.run(Cmd::Refresh, &gui.ctx);
    gui.settle();
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder review");
    };
    assert_eq!(view.outcome(), Outcome::Identical);
    assert!(gui.shows_text("read-only snapshot"));
}

#[test]
fn the_review_is_said_to_be_done_only_once_there_were_files_to_review() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::create_dir_all(d.join("empty-left")).unwrap();
    std::fs::create_dir_all(d.join("empty-right")).unwrap();
    write(d, &[("left/a.txt", "a old\n"), ("right/a.txt", "a new\n")]);
    let reviewed = |done: usize, total: usize| {
        trf(
            "workspace.reviewed_of",
            &[("done", done.to_string()), ("total", total.to_string())],
        )
    };
    // Nothing to review: not said to be reviewed.
    let mut gui = Gui::with_config(
        "review_done_empty",
        config(),
        compare(&[d.join("empty-left"), d.join("empty-right")]),
    );
    gui.click(tr("drawer.toggle"));
    gui.settle();
    assert!(gui.shows(&reviewed(0, 0)));
    assert!(!gui.shows(tr("workspace.all_reviewed")));
    assert!(!gui.widget(tr("workspace.next")).enabled);
    drop(gui);

    // Every file decided: said so, and Next has nowhere to go.
    let mut gui = Gui::with_config(
        "review_done",
        config(),
        compare(&[d.join("left"), d.join("right")]),
    );
    gui.click(tr("drawer.toggle"));
    gui.settle();
    assert!(!gui.shows(tr("workspace.all_reviewed")));
    gui.click(tr("workspace.next"));
    gui.click(tr("workspace.accepted"));
    gui.settle();
    assert!(gui.shows(&reviewed(1, 1)));
    assert!(gui.shows(tr("workspace.all_reviewed")));
    assert!(!gui.widget(tr("workspace.next")).enabled);
    // A comparison stopped before its end may have left files out: not said to be reviewed.
    let Content::Folder(view) = &mut gui.app.tabs[0].content else {
        panic!("Expected a folder comparison");
    };
    view.mark_stopped();
    gui.settle();
    assert!(gui.shows(&reviewed(1, 1)));
    assert!(!gui.shows(tr("workspace.all_reviewed")));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn review_counts_and_next_follow_the_folder_filters() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "same\n"),
            ("right/a.txt", "same\n"),
            ("left/b.txt", "old\n"),
            ("right/b.txt", "new\n"),
        ],
    );
    let mut cfg = config();
    cfg.show_identical = false;
    let mut gui = Gui::with_config(
        "review_visible_files",
        cfg,
        compare(&[d.join("left"), d.join("right")]),
    );
    gui.click(tr("drawer.toggle"));
    let reviewed = |done: &str, total: &str| {
        trf(
            "workspace.reviewed_of",
            &[("done", done.into()), ("total", total.into())],
        )
    };
    assert!(gui.shows(&reviewed("0", "1")));
    gui.click(tr("workspace.next"));
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder comparison");
    };
    assert_eq!(view.workspace.current.as_deref(), Some("b.txt"));
    gui.click(tr("workspace.accepted"));
    assert!(gui.shows(&reviewed("1", "1")));
    assert!(!gui.widget(tr("workspace.next")).enabled);
    assert!(!gui.shows(tr("workspace.all_reviewed")));
    gui.app.cfg.show_identical = true;
    gui.settle();
    assert!(gui.shows(&reviewed("1", "2")));
    gui.click(tr("workspace.next"));
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder comparison");
    };
    assert_eq!(view.workspace.current.as_deref(), Some("a.txt"));
}

#[test]
fn review_pane_decisions_survive_a_saved_review_and_follow_renamed_files() {
    use crate::core::review_state::State;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "a old\n"),
            ("right/a.txt", "a new\n"),
            ("left/b.txt", "b old\n"),
            ("right/b.txt", "b new\n"),
            ("left/c.txt", "c old\n"),
            ("right/c.txt", "c new\n"),
        ],
    );
    let mut gui = Gui::with_config(
        "review_pane",
        config(),
        compare(&[d.join("left"), d.join("right")]),
    );
    let counts = |remaining: usize, accepted: usize, needs: usize| {
        trf(
            "workspace.counts",
            &[
                ("accepted", accepted.to_string()),
                ("needs", needs.to_string()),
                ("remaining", remaining.to_string()),
            ],
        )
    };
    gui.click(tr("drawer.toggle"));
    assert!(gui.shows(tr("workspace.title")));
    assert!(gui.shows_text(&counts(3, 0, 0)));
    // Progress first, the decision on the file selected second, the next action last; the
    // export and new inputs are kept in a menu.
    let reviewed = |done: usize| {
        trf(
            "workspace.reviewed_of",
            &[("done", done.to_string()), ("total", "3".into())],
        )
    };
    assert!(gui.shows(&reviewed(0)));
    assert!(gui.shows(tr("workspace.select_file")));
    assert!(!gui.shows(tr("workspace.export")));
    gui.click(tr("workspace.more"));
    assert!(gui.shows(tr("workspace.export")) && gui.shows(tr("workspace.update_inputs")));
    gui.key(Modifiers::NONE, Key::Escape);
    gui.settle();
    let at = |gui: &Gui, label: &str| gui.widgets.iter().position(|w| named(w, label));
    assert!(at(&gui, &reviewed(0)) < at(&gui, tr("workspace.select_file")));
    assert!(at(&gui, tr("workspace.select_file")) < at(&gui, tr("workspace.next")));
    gui.click(tr("workspace.next"));
    gui.click(tr("workspace.accepted"));
    assert!(gui.shows_text(&counts(2, 1, 0)));
    assert!(gui.shows(&reviewed(1)));
    gui.click(tr("workspace.next"));
    gui.click(tr("workspace.needs_action"));
    let comment = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::MultilineTextInput)
        .expect("a review comment box")
        .rect;
    gui.click_at(comment.center());
    gui.type_text("Check the wording");
    gui.settle();
    assert!(gui.shows_text(&counts(1, 1, 1)));
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder comparison");
    };
    assert_eq!(view.workspace.entries["a.txt"].state, State::Accepted);
    assert_eq!(view.workspace.entries["b.txt"].state, State::NeedsAction);
    assert_eq!(view.workspace.entries["b.txt"].comment, "Check the wording");
    let filter = gui
        .widgets
        .iter()
        .find(|w| named(w, tr("workspace.accepted")))
        .unwrap()
        .rect;
    gui.click_at(filter.center());
    assert!(gui.shows("a.txt") && !gui.shows("c.txt"));
    gui.click(tr("analysis.all"));
    assert!(gui.shows("c.txt"));
    gui.click(tr("workspace.next"));
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder comparison");
    };
    assert_eq!(view.workspace.current.as_deref(), Some("c.txt"));
    let out = tempfile::tempdir().unwrap();
    let bundle = out.path().join("review.oxmreview");
    view.save_review(&bundle, false).unwrap();
    drop(gui);

    write(
        d,
        &[
            ("next-left/renamed.txt", "a old\n"),
            ("next-right/renamed.txt", "a new\n"),
            ("next-left/b.txt", "b old\n"),
            ("next-right/b.txt", "b newer\n"),
            ("next-left/c.txt", "c old\n"),
            ("next-right/c.txt", "c new\n"),
        ],
    );
    let mut gui = Gui::start("review_pane_reopen", compare(&[bundle]));
    let Content::Folder(view) = &mut gui.app.tabs[0].content else {
        panic!("Expected a folder review");
    };
    assert_eq!(view.workspace.entries["a.txt"].state, State::Accepted);
    assert_eq!(view.workspace.entries["b.txt"].comment, "Check the wording");
    assert!(view.workspace.entries.values().all(|e| !e.stale));
    view.roots = vec![d.join("next-left"), d.join("next-right")];
    view.display_roots = view.roots.iter().map(|p| p.display().to_string()).collect();
    view.read_only = vec![true; 2];
    view.start_compare();
    gui.settle();
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder review");
    };
    let renamed = &view.workspace.entries["renamed.txt"];
    assert_eq!(renamed.state, State::Accepted);
    assert_eq!(renamed.renamed_from.as_deref(), Some("a.txt"));
    assert!(!renamed.stale && !renamed.ambiguous_rename);
    assert!(!view.workspace.entries.contains_key("a.txt"));
    assert!(view.workspace.entries["b.txt"].stale);
    assert!(!view.workspace.entries.contains_key("c.txt"));
    gui.click("renamed.txt");
    gui.click(tr("drawer.toggle"));
    assert!(gui.shows(&trf("workspace.renamed_from", &[("path", "a.txt".into())])));
    gui.click("b.txt");
    assert!(gui.shows(tr("workspace.stale")));
    // The changed file is to review again: counted with the remaining, not as needing action,
    // and its decision and comment are kept.
    assert!(gui.shows_text(&counts(2, 1, 0)));
    assert!(gui.shows(&trf("workspace.changed_count", &[("n", "1".into())])));
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder review");
    };
    assert_eq!(view.workspace.entries["b.txt"].state, State::NeedsAction);
    assert_eq!(view.workspace.entries["b.txt"].comment, "Check the wording");
    gui.click(tr("workspace.changed"));
    assert!(gui.shows("b.txt") && !gui.shows("renamed.txt") && !gui.shows("c.txt"));
    gui.click(tr("analysis.all"));
    // Next goes to each file still to review, the changed one among them.
    gui.click("renamed.txt");
    gui.click(tr("workspace.next"));
    let current = |gui: &Gui| {
        let Content::Folder(view) = &gui.app.tabs[0].content else {
            panic!("Expected a folder review");
        };
        view.workspace.current.clone()
    };
    assert_eq!(current(&gui).as_deref(), Some("b.txt"));
    gui.click(tr("workspace.next"));
    assert_eq!(current(&gui).as_deref(), Some("c.txt"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[cfg(unix)]
#[test]
fn converted_documents_stay_read_only_in_file_and_all_differences_views() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.docx", "\0container\nOLD\n"),
            ("right/a.docx", "\0container\nNEW\n"),
        ],
    );
    let mut cfg = config();
    cfg.unpackers = vec![Unpacker {
        enabled: true,
        pattern: "*.docx".into(),
        command: "tail -n +2 ${file}".into(),
    }];
    let mut gui = Gui::with_config(
        "converter_readonly",
        cfg.clone(),
        compare(&[d.join("left/a.docx"), d.join("right/a.docx")]),
    );
    assert!(gui.text_view().panes.iter().all(|p| p.doc.read_only));
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.app.run(Cmd::Save, &gui.ctx);
    assert_eq!(read(&d.join("right/a.docx")), "\0container\nNEW\n");
    let mut folder = Gui::with_config(
        "converter_folder",
        cfg,
        compare(&[d.join("left"), d.join("right")]),
    );
    folder.app.run(Cmd::AllDiffs, &folder.ctx);
    folder.settle();
    folder.app.run(Cmd::CopyRight, &folder.ctx);
    folder.app.run(Cmd::Save, &folder.ctx);
    folder.settle();
    assert_eq!(read(&d.join("right/a.docx")), "\0container\nNEW\n");
}

/// Two folders of an image whose last line, after its pixels, is text that a plugin reads.
#[cfg(unix)]
fn images_with_text(d: &Path) -> Config {
    for (side, text) in [("left", "camera A"), ("right", "camera B")] {
        std::fs::create_dir(d.join(side)).unwrap();
        for name in ["a.png", "a.jpg"] {
            let path = d.join(side).join(name);
            image::RgbImage::new(4, 4).save(&path).unwrap();
            let mut bytes = std::fs::read(&path).unwrap();
            bytes.extend(format!("\n{text}\n").as_bytes());
            std::fs::write(&path, bytes).unwrap();
        }
    }
    let mut cfg = config();
    cfg.unpackers = vec![Unpacker {
        enabled: true,
        pattern: "*.png".into(),
        command: "tail -n 1 ${file}".into(),
    }];
    cfg
}

/// A plugin set up for images shows their text, unless images are asked for or there is a
/// result to write.
#[cfg(unix)]
#[test]
fn images_that_a_plugin_reads_open_as_its_text() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let cfg = images_with_text(d);
    let [a, b] = ["left", "right"].map(|side| d.join(side).join("a.png"));
    let open = |cfg: &Config, change: &dyn Fn(&mut OpenRequest)| {
        let mut request = compare(&[a.clone(), b.clone()]).unwrap();
        change(&mut request);
        let mut gui = Gui::with_config("image_plugin", cfg.clone(), Some(request));
        gui.settle();
        assert!(gui.errors().is_empty(), "{:?}", gui.errors());
        gui
    };
    let is_image = |gui: &Gui| matches!(gui.app.tabs[0].content, Content::Image(_));

    let gui = open(&cfg, &|_| ());
    let panes = &gui.text_view().panes;
    assert_eq!(panes[0].doc.lines, ["camera A"]);
    assert_eq!(panes[1].doc.lines, ["camera B"]);
    assert!(panes.iter().all(|p| p.doc.read_only));
    // A side that is not there is an empty text.
    let gui = open(&cfg, &|r| {
        r.paths[1] = d.join("right/none.png");
        r.missing = vec![false, true];
    });
    assert_eq!(gui.text_view().panes[0].doc.lines, ["camera A"]);

    // Asked for, or with a result to write, which the text could not be saved to.
    assert!(is_image(&open(&cfg, &|r| r.kind = Some(FileKind::Image))));
    assert!(is_image(&open(&cfg, &|r| {
        r.output = Some(d.join("merged.png"));
        r.wait = true;
    })));
    // The plugin reads only one of the two.
    assert!(is_image(
        &open(&cfg, &|r| r.paths[1] = d.join("right/a.jpg"))
    ));
    let mut off = cfg.clone();
    off.unpackers[0].enabled = false;
    assert!(is_image(&open(&off, &|_| ())));
}

/// The same from a folder compare, in its docked preview, and in a review saved from it, which
/// holds the text and not the image.
#[cfg(unix)]
#[test]
fn images_that_a_plugin_reads_open_as_its_text_from_folders_and_reviews() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let mut cfg = images_with_text(d);
    cfg.folder_file_pane = true;
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("image_plugin_folder", cfg.clone(), compare(&roots));
    gui.settle();
    let review = d.join("kept.oxmreview");
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("folder expected");
    };
    view.save_review(&review, false).unwrap();
    // The review is read without the plugin.
    let plain = Config {
        folder_file_pane: true,
        ..config()
    };
    let reopened = Gui::with_config("image_plugin_review", plain, compare(&[review]));
    for mut gui in [gui, reopened] {
        gui.settle();
        gui.click("a.png");
        gui.wait_until("the preview", |g| {
            matches!(&g.app.tabs[0].content, Content::Folder(f)
                if f.docked().is_some_and(|(shown, _)| shown == "a.png"))
        });
        gui.double_click("a.png");
        gui.settle();
        assert!(gui.errors().is_empty(), "{}: {:?}", gui.name, gui.errors());
        assert_eq!(gui.text_view().panes[0].doc.lines, ["camera A"]);
        assert_eq!(gui.text_view().panes[1].doc.lines, ["camera B"]);
    }
}

/// The text of a revision of an image, too.
#[cfg(unix)]
#[test]
fn a_revision_of_an_image_that_a_plugin_reads_is_compared_as_its_text() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let cfg = images_with_text(d);
    let root = d.join("left");
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .current_dir(&root)
            .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q"]) {
        return; // git is not installed
    }
    assert!(git(&["add", "."]) && git(&["commit", "-q", "-m", "first"]));
    std::fs::copy(d.join("right/a.png"), root.join("a.png")).unwrap();
    let mut gui = Gui::with_config("image_plugin_revision", cfg, None);
    gui.app.open(OpenRequest {
        paths: vec![root.join("a.png")],
        git_rev: Some("HEAD".into()),
        ..Default::default()
    });
    gui.wait_until("the revision", |g| g.app.rev_load.is_none());
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(gui.text_view().panes[0].doc.lines, ["camera A"]);
    assert_eq!(gui.text_view().panes[1].doc.lines, ["camera B"]);
}

#[cfg(unix)]
#[test]
fn converted_review_opens_documents_without_running_local_converters() {
    let source = tempfile::tempdir().unwrap();
    let d = source.path();
    write(
        d,
        &[
            ("left/a.docx", "\0container-one\nold text\n"),
            ("right/a.docx", "\0container-two\nnew text\n"),
        ],
    );
    let mut cfg = config();
    cfg.unpackers = vec![Unpacker {
        enabled: true,
        pattern: "*.docx".into(),
        command: "tail -n +2 ${file}".into(),
    }];
    let mut original = Gui::with_config(
        "converted_review_capture",
        cfg,
        compare(&[d.join("left"), d.join("right")]),
    );
    original.click(tr("drawer.toggle"));
    original.click(tr("workspace.next"));
    original.click(tr("workspace.accepted"));
    original.settle();
    let out = tempfile::tempdir().unwrap();
    let path = out.path().join("review.oxmreview");
    let Content::Folder(view) = &original.app.tabs[0].content else {
        panic!("folder expected");
    };
    assert_eq!(
        view.workspace.entries["a.docx"].state,
        crate::core::review_state::State::Accepted
    );
    view.save_review(&path, false).unwrap();
    drop(original);
    drop(source);
    let mut cfg = config();
    cfg.unpackers = vec![Unpacker {
        enabled: true,
        pattern: "*.docx".into(),
        command: "exit 99 # ${file}".into(),
    }];
    let mut gui = Gui::with_config("converted_review_reopen", cfg, compare(&[path]));
    gui.settle();
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("folder review expected");
    };
    let decision = &view.workspace.entries["a.docx"];
    assert_eq!(decision.state, crate::core::review_state::State::Accepted);
    assert!(
        !decision.stale,
        "a decision on a converted document survives the reopen"
    );
    gui.click("a.docx");
    gui.click("a.docx");
    assert_eq!(gui.text_view().panes[0].doc.lines, ["old text"]);
    assert!(gui.text_view().panes.iter().all(|p| p.doc.read_only));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn table_keyboard_navigation_cell_editing_and_go_to_line_work() {
    let dir = tempfile::tempdir().unwrap();
    let left = format!(
        "id,note\n{}",
        (0..24)
            .map(|i| format!("{i},left-{i}\n"))
            .collect::<String>()
    );
    let right = left.replace("left-", "right-");
    write(dir.path(), &[("left.csv", &left), ("right.csv", &right)]);
    let mut gui = Gui::start(
        "table_keyboard",
        compare(&[dir.path().join("left.csv"), dir.path().join("right.csv")]),
    );
    gui.click("left-0");
    gui.key(Modifiers::NONE, Key::ArrowDown);
    let line = |gui: &Gui| {
        let v = gui.text_view();
        v.diff.rows[v.cursor_row.unwrap()]
            .line(v.active_pane)
            .unwrap()
    };
    assert_eq!(line(&gui), 2);
    gui.key(Modifiers::NONE, Key::ArrowUp);
    assert_eq!(line(&gui), 1);
    gui.key(Modifiers::NONE, Key::PageDown);
    assert!(line(&gui) > 1);
    gui.key(CMD, Key::Home);
    assert_eq!(line(&gui), 0);
    gui.key(CMD, Key::End);
    assert_eq!(line(&gui), 24);
    gui.key(Modifiers::NONE, Key::F2);
    assert!(gui.shows("Edit cell"));
    gui.key(CMD, Key::A);
    gui.type_text("edited-last");
    gui.click("OK");
    assert_eq!(gui.text_view().panes[0].doc.lines[24], "23,edited-last");
    gui.key(Modifiers::NONE, Key::Enter);
    assert!(gui.shows("Edit cell"));
    gui.click("Cancel");
    gui.key(CMD, Key::G);
    assert!(gui.text_view().goto.is_some());
    gui.type_text("3");
    gui.click("OK");
    assert!(gui.text_view().goto.is_none());
    assert_eq!(line(&gui), 2);
    gui.key(Modifiers::NONE, Key::PageUp);
    assert_eq!(line(&gui), 0);
}

/// From a row the filter does not list, the first step down goes to the first listed row after
/// it rather than past that one.
#[test]
fn arrow_down_from_a_row_that_is_not_listed_selects_the_next_listed_row() {
    let dir = tempfile::tempdir().unwrap();
    let left = "id,name\n1,a\n2,b\n3,c\n";
    let right = "id,name\n1,a\n2,x\n3,c\n4,d\n5,e\n";
    write(dir.path(), &[("left.csv", left), ("right.csv", right)]);
    let mut gui = Gui::start(
        "table_arrow_from_unlisted",
        compare(&[dir.path().join("left.csv"), dir.path().join("right.csv")]),
    );
    gui.click("Match rows by: Position");
    gui.click("Key columns");
    assert_eq!(
        gui.text_view().selected_record(1),
        Some(2),
        "starts on the changed record"
    );
    gui.click("Added  (2)");
    gui.key(Modifiers::NONE, Key::ArrowDown);
    gui.settle();
    assert_eq!(gui.text_view().selected_record(1), Some(4));
    gui.key(Modifiers::NONE, Key::ArrowDown);
    gui.settle();
    assert_eq!(gui.text_view().selected_record(1), Some(5));
}

/// *Fit columns* stays on until it is clicked again, which brings the widths set by hand back.
#[test]
fn fit_columns_is_turned_on_and_off_again() {
    let dir = tempfile::tempdir().unwrap();
    let left = "id,name\n1,a rather long name that needs room\n";
    write(
        dir.path(),
        &[("left.csv", left), ("right.csv", "id,name\n1,b\n")],
    );
    let mut gui = Gui::start(
        "table_fit_columns",
        compare(&[dir.path().join("left.csv"), dir.path().join("right.csv")]),
    );
    assert!(!gui.text_view().columns_fitted());
    gui.click("Fit columns");
    assert!(gui.text_view().columns_fitted());
    gui.click("Fit columns");
    assert!(
        !gui.text_view().columns_fitted(),
        "a second click turns it off"
    );
}

#[test]
fn a_first_row_not_read_as_a_header_is_compared_and_can_be_made_one() {
    let dir = tempfile::tempdir().unwrap();
    // A first row of names and cities, which could be a header or a record.
    let left = "Ada,London\nGrace,Paris\nLinus,Oslo\n";
    let right = "Bob,Rome\nAda,London\nGrace,Lyon\n";
    write(dir.path(), &[("left.csv", left), ("right.csv", right)]);
    let mut gui = Gui::start(
        "table_header_note",
        compare(&[dir.path().join("left.csv"), dir.path().join("right.csv")]),
    );
    gui.click("Match rows by: Position");
    gui.click("Key columns");
    let m = gui.text_view().table_match.clone();
    assert!(m.by_key() && !m.header);
    gui.click("Match rows by: 1 (Ada)");
    assert!(gui.shows_text("compared as a record"));
    gui.click("Use it as the header");
    let m = gui.text_view().table_match.clone();
    // The right table's header has no `Ada`, so the key keeps its place, and matches.
    assert!(m.header);
    assert_eq!(m.keys, vec![crate::core::table_match::KeyColumn::Index(0)]);
    assert!(!gui.shows_text("has no key column"));
    assert!(!gui.shows_text("compared as a record"));
    // The picker finds the key kept by its place in its column, with no entry of its own.
    gui.click("Match rows by: 1 (Ada)");
    assert!(gui.shows("Ada") && !gui.shows("1 (Ada)"));
}

#[test]
fn many_key_columns_are_picked_from_a_filtered_list_or_a_column_header() {
    let dir = tempfile::tempdir().unwrap();
    // Sixty columns, of which only `id` tells the records apart.
    let header: Vec<String> = std::iter::once("id".to_string())
        .chain((1..60).map(|i| format!("c{i}")))
        .collect();
    let record = |id: usize| -> String {
        std::iter::once(id.to_string())
            .chain((1..60).map(|i| format!("v{}", (id + i) % 2)))
            .collect::<Vec<_>>()
            .join(",")
    };
    let table = |ids: &[usize]| {
        let mut t = header.join(",") + "\n";
        for id in ids {
            t += &(record(*id) + "\n");
        }
        t
    };
    write(
        dir.path(),
        &[
            ("left.csv", &table(&[1, 2, 3])),
            ("right.csv", &table(&[3, 1, 2])),
        ],
    );
    let mut gui = Gui::start(
        "table_key_picker",
        compare(&[dir.path().join("left.csv"), dir.path().join("right.csv")]),
    );
    let window = Rect::from_min_size(Pos2::ZERO, egui::vec2(1280.0, 820.0));
    gui.click("Match rows by: Position");
    // The list of sixty columns scrolls in a picker that stays in the window, `id` suggested.
    assert!(gui.shows("Suggested: unique on both sides") && gui.shows("Other columns"));
    assert!(
        popups(&gui).iter().all(|r| window.contains_rect(*r)),
        "{:?}",
        popups(&gui)
    );
    let column_boxes = |gui: &Gui| -> Vec<String> {
        gui.widgets
            .iter()
            .filter(|w| w.role == accesskit::Role::CheckBox && w.label.starts_with('c'))
            .map(|w| w.label.clone())
            .collect()
    };
    // Typing filters the list at once, the field having the focus.
    gui.type_text("c4");
    let shown = column_boxes(&gui);
    assert!(shown.contains(&"c4".to_string()) && shown.contains(&"c49".to_string()));
    assert!(
        !shown.contains(&"c1".to_string()) && shown.len() == 11,
        "{shown:?}"
    );
    // Enter ticks the column the arrows are on.
    gui.key(Modifiers::NONE, Key::Enter);
    gui.key(Modifiers::NONE, Key::ArrowDown);
    gui.key(Modifiers::NONE, Key::Enter);
    let keys = |gui: &Gui| gui.text_view().table_match.keys.clone();
    assert_eq!(
        keys(&gui),
        vec![
            crate::core::table_match::KeyColumn::Name("c4".into()),
            crate::core::table_match::KeyColumn::Name("c40".into())
        ]
    );
    // The cursor follows the column ticked to its place among the keys: Enter again unticks it.
    gui.key(Modifiers::NONE, Key::Enter);
    assert_eq!(
        keys(&gui),
        vec![crate::core::table_match::KeyColumn::Name("c4".into())]
    );
    gui.key(Modifiers::NONE, Key::Enter);
    gui.click("Match rows by: c4 + c40");
    assert!(!gui.shows("Other columns"));

    // A column header's menu makes its column the key, or adds it to the keys.
    let right_click = |gui: &mut Gui, label: &str| {
        let pos = gui.widget(label).rect.center();
        gui.events.push(Event::PointerMoved(pos));
        gui.frame();
        for pressed in [true, false] {
            gui.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            gui.frame();
        }
        gui.settle();
    };
    right_click(&mut gui, "id");
    gui.click("Use as key");
    assert_eq!(
        keys(&gui),
        vec![crate::core::table_match::KeyColumn::Name("id".into())]
    );
    assert!(gui.shows("Match rows by: id"));
    right_click(&mut gui, "c1");
    gui.click("Add to keys");
    assert_eq!(
        keys(&gui),
        vec![
            crate::core::table_match::KeyColumn::Name("id".into()),
            crate::core::table_match::KeyColumn::Name("c1".into())
        ]
    );
    right_click(&mut gui, "c1");
    gui.click("Remove from keys");
    assert_eq!(
        keys(&gui),
        vec![crate::core::table_match::KeyColumn::Name("id".into())]
    );
}

#[test]
fn table_rows_matched_by_key_from_the_toolbar_copy_and_reopen_from_a_project() {
    let dir = tempfile::tempdir().unwrap();
    let left = "id,name,price\n1,Ann,10\n2,Bob,20\n3,Cy,30\n";
    let right = "id,name,price\n3,Cy,30\n2,Bob,20\n1,Ann,11\n";
    write(dir.path(), &[("left.csv", left), ("right.csv", right)]);
    let mut gui = Gui::start(
        "table_match_by_key",
        compare(&[dir.path().join("left.csv"), dir.path().join("right.csv")]),
    );
    assert!(gui.shows("Match rows by: Position"));
    gui.click("Match rows by: Position");
    gui.click("Key columns");
    assert!(gui.text_view().table_match.by_key());
    assert!(gui.shows_text("Modified  (1)") && gui.shows_text("Reordered  (2)"));
    assert_eq!(gui.text_view().diff_position(), (None, 2));
    // The picker stays open for more keys; its chip, now naming the key, closes it.
    assert!(gui.shows("name") && gui.shows("Suggested: unique on both sides"));
    gui.click("Match rows by: id");
    assert!(!gui.shows("Suggested: unique on both sides"));
    // The other settings of matching by key are under Options.
    gui.click("Options");
    gui.click("Ignore row order");
    assert!(gui.shows("(row order ignored)"));
    assert_eq!(gui.text_view().diff_position(), (None, 1));

    gui.app.run(Cmd::NextDiff, &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().diff_position(), (Some(0), 1));
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.settle();
    assert_eq!(
        gui.text_view().panes[1].doc.text(),
        right.replace("1,Ann,11", "1,Ann,10")
    );
    assert_eq!(gui.text_view().diff_position().1, 0);

    let file = dir.path().join("table.oxmproj");
    let project = gui.app.tabs[0]
        .project()
        .unwrap()
        .relative_to(&file)
        .unwrap();
    assert!(project.table.as_ref().is_some_and(|m| m.ignore_order));
    project.save(&file).unwrap();
    let gui = Gui::start(
        "table_match_reopened",
        Some(project_request(&file).unwrap()),
    );
    assert!(gui.text_view().table_match.by_key());
    assert!(gui.shows("(row order ignored)"));
}

/// The measurements panel counts what is near enough, its rules can be changed there, and a
/// profile brings them back.
#[test]
fn table_measurements_are_judged_by_rules_that_a_profile_keeps() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/measurements");
    let mut gui = Gui::start(
        "table_measurements",
        compare(&[samples.join("left.csv"), samples.join("right.csv")]),
    );
    gui.click(tr("table.measure"));
    assert!(gui.shows(tr("table.measure_need_key")));
    let profile = samples.join("readings.profile.json");
    let load = |gui: &mut Gui, path: &Path| {
        match &mut gui.app.tabs[0].content {
            Content::Text(v) => v.load_profile(path),
            _ => panic!(),
        }
        gui.settle();
    };
    load(&mut gui, &profile);
    let file = profile.display().to_string();
    assert!(gui.shows(&trf("table.profile_loaded", &[("file", file)])));
    let left_out = [("added", "1"), ("removed", "1"), ("ambiguous", "0")];
    let left_out = left_out.map(|(k, v)| (k, v.to_string()));
    assert!(gui.shows(&trf("table.measure_excluded", &left_out)));
    assert!(gui.shows("temp [°C]") && gui.shows("⚠ 1") && gui.shows("0.12"));
    let where_temp = [("outside", "1"), ("count", "4"), ("value", "0.12")];
    let where_temp = where_temp.map(|(k, v)| (k, v.to_string()));
    let strip = format!("temp [°C]: {}", trf("table.measure_stretch", &where_temp));
    // The strip has a place for each row, of which that of A2 is the third.
    let place = gui.widget(&strip).rect;
    gui.click_at(place.left_center() + egui::vec2(place.width() * 2.5 / 8.0, 0.0));
    let told = [
        trf("table.difference", &[("value", "+0.12 °C".into())]),
        "+0.555%".to_string(),
        trf("table.tolerance_is", &[("value", "±0.1 °C".into())]),
        tr("table.verdict_outside").to_string(),
    ];
    for told in told {
        assert!(gui.shows(&told), "{told}: {}", gui.describe());
    }
    // Only what is out of its tolerance.
    gui.click(&format!("{}  (2)", tr("table.filter_outside")));
    assert_eq!(gui.text_view().listed_rows(), 2);

    // Another limit for the column takes both back in.
    gui.click(tr("table.measure"));
    gui.click("temp [°C]");
    let field = gui.widget(tr("table.rule_absolute")).rect;
    gui.click_at(field.center());
    gui.key(Modifiers::COMMAND, Key::A);
    gui.type_text("0.2");
    gui.click(tr("table.rule_apply"));
    let limit = |gui: &Gui| gui.text_view().table_match.rules[0].absolute.clone();
    assert_eq!(limit(&gui).unwrap().to_string(), "0.2");
    assert_eq!(gui.text_view().listed_rows(), 1);
    let lines = gui.text_view().report_lines().join("\n");
    assert!(lines.contains("temp = Temperature"), "{lines}");
    let allowed = trf("table.tolerance_is", &[("value", "±0.2 °C".into())]);
    assert!(lines.contains(&format!("temp [°C]: {allowed}")), "{lines}");
    let dir = tempfile::tempdir().unwrap();
    let saved = dir.path().join("p.json");
    match &mut gui.app.tabs[0].content {
        Content::Text(v) => v.save_profile_to(&saved),
        _ => panic!(),
    }
    let kept = crate::core::table_report::TableProfile::load(&saved).unwrap();
    assert_eq!(kept.table, gui.text_view().table_match);
    assert!(kept.description.starts_with("Readings"));
    load(&mut gui, &profile);
    assert_eq!(limit(&gui).unwrap().to_string(), "0.1");

    // A profile that names no key goes with the one chosen, and a rule for the place of a
    // column, or for all of them, is where a change of a column starts from.
    let text = r##"{"version":1,"table":{"columns":"name","aliases":[["station","Station"],
        ["temp","Temperature"],["width_mm","Width m"]],"rules":[
        {"column":"#3","absolute":0.4,"unit":"K"},{"column":"*","absolute":7}]}}"##;
    write(dir.path(), &[("rules.json", text)]);
    let keys = gui.text_view().table_match.keys.clone();
    load(&mut gui, &dir.path().join("rules.json"));
    assert_eq!(gui.text_view().table_match.keys, keys);
    let edit = |gui: &mut Gui, column: &str, new: Option<&str>| {
        gui.click(column);
        if let Some(new) = new {
            let field = gui.widget(tr("table.rule_absolute")).rect;
            gui.click_at(field.center());
            gui.key(Modifiers::COMMAND, Key::A);
            gui.type_text(new);
        }
        gui.click(tr("table.rule_apply"));
        let rules = gui.text_view().table_match.rules.iter();
        let told = rules.map(|r| format!("{} {}", r.column, r.absolute.as_ref().unwrap()));
        told.collect::<Vec<_>>()
    };
    assert_eq!(edit(&mut gui, "temp [K]", None), ["#3 0.4", "* 7"]);
    assert_eq!(edit(&mut gui, "temp [K]", Some("0.5")), ["#3 0.5", "* 7"]);
    let all = ["#3 0.5", "* 7", "width_mm 7"];
    assert_eq!(edit(&mut gui, "width_mm", None), all);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// The formulas and formats of two workbooks are listed apart from their values, each with the
/// way to its cell.
#[test]
fn workbook_formulas_are_listed_and_lead_to_their_cells() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples/measurements");
    let mut gui = Gui::start(
        "table_workbook",
        compare(&[
            samples.join("lab-left.xlsx"),
            samples.join("lab-right.xlsx"),
        ]),
    );
    match &mut gui.app.tabs[0].content {
        Content::Text(v) => v.load_profile(&samples.join("lab.profile.json")),
        _ => panic!(),
    }
    gui.click(tr("table.workbook"));
    gui.wait_until("the comparison", |gui| gui.shows("D3"));
    let formula = format!("{}: =(B3+C3)/2 → =AVERAGE(B4:C4)", tr("table.wb_formula"));
    assert!(gui.shows(&formula), "{}", gui.describe());
    assert!(gui.shows_text(tr("table.wb_no_result")));
    let merged = format!("{}: A4:B4", tr("table.wb_merge_added"));
    assert!(gui.shows(&merged) && gui.shows_text("0.00 → 0.00%"));
    gui.click("D3");
    assert!(!gui.shows(&formula));
    // Below the heading of the sheet.
    assert_eq!(gui.text_view().selected_cell(), Some((3, 3)));
    gui.click(tr("table.workbook"));
    assert!(gui.shows(&formula));
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(!gui.shows(&formula));
    assert_eq!(gui.app.tabs.len(), 1);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// A table matched by key heads each pair of compared columns once, keeps its key columns at
/// the left edge as it is scrolled sideways, and tells of the selected cell below it.
#[test]
fn table_columns_are_grouped_keys_stay_and_the_selected_cell_is_described() {
    let dir = tempfile::tempdir().unwrap();
    let names: Vec<String> = (1..=14).map(|i| format!("col{i}")).collect();
    let header = format!("id,{}\n", names.join(","));
    let record = |id: &str, last: &str| {
        let mut cells: Vec<String> = (1..14).map(|i| format!("{id}-{i}")).collect();
        cells.push(last.to_string());
        format!("{id},{}\n", cells.join(","))
    };
    let left = format!("{header}{}{}", record("k1", "10.50"), record("k2", "7"));
    let right = format!("{header}{}{}", record("k2", "7"), record("k1", "10.505"));
    write(dir.path(), &[("left.csv", &left), ("right.csv", &right)]);
    let mut gui = Gui::start(
        "table_groups_frozen_details",
        compare(&[dir.path().join("left.csv"), dir.path().join("right.csv")]),
    );
    gui.click("Match rows by: Position");
    gui.click("Key columns");
    assert!(gui.text_view().table_match.by_key());
    gui.click("Match rows by: id");
    // One heading over the two sides of a column, each side named under it.
    assert!(gui.shows("col1") && gui.shows("Left · B") && gui.shows("Right · B"));
    let (heading, left) = (gui.widget("col1").rect, gui.widget("Left · B").rect);
    assert!(heading.bottom() <= left.top() && (heading.left() - left.left()).abs() < 1.0);

    // Widening one side of a column widens the other side with it.
    let width = |gui: &Gui, p: usize| gui.text_view().column_width(p, 1).unwrap_or(0.0);
    assert_eq!(width(&gui, 0), width(&gui, 1));
    let before = width(&gui, 0);
    let head = gui.widget("Left · B").rect;
    let border = Pos2::new(head.left() - 6.0 + before, head.center().y);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    gui.events.push(Event::PointerMoved(border));
    gui.frame();
    gui.events.push(button(border, true));
    gui.frame();
    for step in 1..=6 {
        gui.events.push(Event::PointerMoved(
            border + egui::vec2(10.0 * step as f32, 0.0),
        ));
        gui.frame();
    }
    gui.events
        .push(button(border + egui::vec2(60.0, 0.0), false));
    gui.settle();
    let after = width(&gui, 0);
    // as far as the pointer went once the drag began
    assert!(
        (40.0..=62.0).contains(&(after - before)),
        "{before} → {after}"
    );
    assert!(
        (width(&gui, 1) - after).abs() < 0.5,
        "the other side kept its width"
    );
    let (left, right) = (gui.widget("Left · B").rect, gui.widget("Right · B").rect);
    assert!((right.left() - left.left() - after).abs() < 1.0);

    // Scrolled sideways, the key column stays at the left edge with its values.
    let at_left = |gui: &Gui| {
        gui.widgets
            .iter()
            // in the table, not the details below it
            .filter(|w| named(w, "k1") && w.rect.left() >= 0.0 && w.rect.top() < 600.0)
            .map(|w| w.rect.left())
            .fold(f32::MAX, f32::min)
    };
    let before = at_left(&gui);
    let cell = gui.widget("k1-3").rect.center();
    // To the end, where the last column is.
    for _ in 0..12 {
        gui.events.push(Event::PointerMoved(cell));
        gui.events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-400.0, 0.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        gui.frames(3);
    }
    assert!(
        gui.widget("k1-1").rect.right() < 0.0,
        "the table was not scrolled past its first columns"
    );
    assert!((at_left(&gui) - before).abs() < 1.0, "the key column moved");
    // Its heading stays above it.
    assert!(gui.widgets.iter().any(|w| named(w, "id")
        && w.rect.top() < 600.0
        && (before..before + 20.0).contains(&w.rect.left())));

    // The selected cell: where it is, its column and record, what became of it, and by how much
    // the numbers differ.
    gui.click("10.505");
    assert!(gui.shows("col14"));
    assert!(gui.shows("id k1"), "the record is named by its key");
    assert!(gui.shows(tr("table.state_modified")));
    assert!(gui.shows("Difference +0.005"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn a_narrow_table_can_scroll_to_data_after_multiple_key_pairs() {
    use crate::core::table_match::KeyColumn;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left.csv", "id,site,kind,amount\nk1,west,A,10.50\n"),
            ("right.csv", "id,site,kind,amount\nk1,west,A,10.505\n"),
        ],
    );
    let mut gui = Gui::start(
        "table_narrow_key_pairs",
        compare(&[d.join("left.csv"), d.join("right.csv")]),
    );
    let view = text_view_mut(&mut gui);
    view.table_match.header = true;
    view.table_match.keys = ["id", "site", "kind"]
        .into_iter()
        .map(|key| KeyColumn::Name(key.into()))
        .collect();
    view.rediff();
    gui.screen.x = 640.0;
    gui.settle();
    let cell = gui.widget("west").rect.center();
    for _ in 0..6 {
        gui.events.push(Event::PointerMoved(cell));
        gui.events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-400.0, 0.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        gui.frames(3);
    }
    gui.click("10.505");
    assert!(gui.shows("Difference +0.005"));
}

#[test]
fn clicking_multiline_cell_selects_and_merges_a_later_line_difference() {
    let dir = tempfile::tempdir().unwrap();
    let left = "id,note\n1,\"same\nold\"\n";
    let right = "id,note\n1,\"same\nnew\"\n";
    write(dir.path(), &[("left.csv", left), ("right.csv", right)]);
    let mut gui = Gui::start(
        "table_record_selection",
        compare(&[dir.path().join("left.csv"), dir.path().join("right.csv")]),
    );
    gui.click("same\nold");
    assert!(gui.text_view().cur_block.is_some());
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().panes[1].doc.text(), left);
}

#[test]
fn meld_link_arrows_and_compact_pane_clicks_target_the_correct_change() {
    let dir = tempfile::tempdir().unwrap();
    let left = "start\ncommon\nend\nleft value\n";
    let right = "start\ninserted\nextra\ncommon\nend\nright value\n";
    write(dir.path(), &[("left.txt", left), ("right.txt", right)]);
    let mut gui = Gui::start(
        "meld_link_map",
        compare(&[dir.path().join("left.txt"), dir.path().join("right.txt")]),
    );
    // The last button belongs to the later block, below the unequal-length insertion.
    gui.click(tr("cmd.copy_right"));
    assert_eq!(
        gui.text_view().panes[1].doc.text(),
        right.replace("right value", "left value")
    );
    gui.key(CMD, Key::Z);
    assert_eq!(gui.text_view().panes[1].doc.text(), right);

    let header = gui
        .widgets
        .iter()
        .find(|w| w.label.starts_with("left.txt   "))
        .unwrap()
        .rect;
    let row_h = gui
        .ctx
        .fonts_mut(|f| f.row_height(&egui::FontId::monospace(config().code_px())))
        + 2.0;
    // Left line 4 is directly below line 3, with no two-row insertion spacer.
    gui.click_at(Pos2::new(
        header.left() + 100.0,
        header.center().y + 18.0 + 3.5 * row_h,
    ));
    let v = gui.text_view();
    let r = v.cursor_row.expect("clicked a real line");
    assert_eq!(v.active_pane, 0);
    assert_eq!(v.diff.rows[r].line(0), Some(3));
    assert!(
        v.cur_block.is_some(),
        "row: {:?}, blocks: {:?}",
        v.diff.rows[r],
        v.diff.blocks
    );
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.settle();
    assert_eq!(
        gui.text_view().panes[1].doc.text(),
        right.replace("right value", "left value")
    );
}

#[test]
fn compact_pane_keyboard_skips_the_other_sides_insertions() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("left.txt", "start\ncommon\nend\n"),
            ("right.txt", "start\ninserted\nextra\ncommon\nend\n"),
        ],
    );
    let mut gui = Gui::start(
        "meld_keyboard",
        compare(&[dir.path().join("left.txt"), dir.path().join("right.txt")]),
    );
    gui.key(CMD, Key::Home);
    gui.key(Modifiers::NONE, Key::ArrowDown);
    let v = gui.text_view();
    assert_eq!(v.diff.rows[v.cursor_row.unwrap()].line(0), Some(1));
    // F2 puts the caret at the end of the line; Shift+Home selects it, and typing replaces it.
    gui.key(Modifiers::NONE, Key::F2);
    gui.key(Modifiers::SHIFT, Key::Home);
    gui.type_text("edited common");
    assert_eq!(gui.text_view().panes[0].doc.lines[1], "edited common");
    gui.key(Modifiers::NONE, Key::ArrowDown);
    let v = gui.text_view();
    assert_eq!(v.diff.rows[v.cursor_row.unwrap()].line(0), Some(2));
}

#[test]
fn semantic_values_copy_between_sides_and_undo() {
    let dir = tempfile::tempdir().unwrap();
    let left = "{\n  \"name\": \"svc\",\n  \"timeout\": 30,\n  \"old\": true\n}\n";
    let right = "{\n  \"name\": \"svc\",\n  \"timeout\": 60\n}\n";
    write(dir.path(), &[("a.json", left), ("b.json", right)]);
    let mut gui = Gui::start(
        "semantic_copy",
        compare(&[dir.path().join("a.json"), dir.path().join("b.json")]),
    );
    gui.click(tr("view.mode_semantic"));
    gui.wait_until("semantic report", |gui| gui.shows_text("30 → 60"));
    // the last button belongs to the last change, the timeout
    gui.click(tr("analysis.copy_to_left"));
    gui.wait_until("copied", |gui| {
        gui.text_view().panes[0].doc.text().contains("60")
    });
    gui.wait_until("one change left", |gui| {
        !gui.shows_text("30 → 60") && gui.shows_text("true → ∅")
    });
    gui.click(tr("analysis.copy_to_right"));
    gui.wait_until("same", |gui| gui.shows(tr("analysis.semantic_identical")));
    assert_eq!(
        gui.text_view().panes[0].doc.text(),
        left.replace("30", "60")
    );
    assert_eq!(
        gui.text_view().panes[1].doc.text(),
        "{\n  \"name\": \"svc\",\n  \"timeout\": 60,\n  \"old\": true\n}\n"
    );
    gui.app.run(Cmd::Undo, &gui.ctx);
    gui.settle();
    assert_eq!(gui.text_view().panes[1].doc.text(), right);
    // nothing is saved until asked
    assert_eq!(read(&dir.path().join("b.json")), right);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// What a profile leaves out, and what a schema says, are in view: a file with either is not
/// taken for the same, or for a good one.
#[test]
fn the_semantic_view_tells_what_a_profile_leaves_out_and_what_a_schema_finds() {
    use crate::core::semantic::profile::Profile;
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("a.json", "{\"at\": 1, \"port\": 80}\n"),
            ("b.json", "{\"at\": 2, \"port\": \"x\"}\n"),
            ("s.json", r#"{"properties":{"port":{"type":"integer"}}}"#),
        ],
    );
    let text = r#"{"version":1,"ignore":["$.at"],"schema":{"file":"s.json"}}"#;
    let mut cfg = config();
    let profile = Profile::parse(text).unwrap();
    cfg.diff.semantic = Some(Box::new(profile.located(Some(dir.path()))));
    let mut gui = Gui::with_config(
        "semantic_profile",
        cfg,
        compare(&[dir.path().join("a.json"), dir.path().join("b.json")]),
    );
    gui.click(tr("view.mode_semantic"));
    let left_out = trf("analysis.ignored_one", &[("n", "1".into())]);
    gui.wait_until("the report", |gui| gui.shows(&left_out));
    let side = |key| tr(key).to_string();
    let valid = trf("analysis.schema_valid", &[("file", side("side.left"))]);
    assert!(gui.shows(&valid));
    let error = "$[\"port\"] (1): expected integer, found string".to_string();
    let args = [("file", side("side.right")), ("error", error)];
    assert!(gui.shows(&trf("analysis.schema_invalid_one", &args)));
    assert!(!gui.shows_text("$.at"));
    gui.click(&left_out);
    let row = format!("$[\"at\"] · {}: $.at", tr("analysis.ignored_path"));
    gui.wait_until("the path that was left out", |gui| gui.shows(&row));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn semantic_three_way_shows_conflicts_and_takes_a_side_into_the_middle() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("left.yaml", "port: 8080\nmode: fast\nname: a\n"),
            ("base.yaml", "port: 80\nmode: slow\nname: a\n"),
            ("right.yaml", "port: 80\nmode: safe\nname: b\n"),
        ],
    );
    let mut gui = Gui::start(
        "semantic_three_way",
        compare(&[
            dir.path().join("left.yaml"),
            dir.path().join("base.yaml"),
            dir.path().join("right.yaml"),
        ]),
    );
    gui.click(tr("view.mode_semantic"));
    let conflict = format!("{} · $[\"mode\"]", tr("analysis.state_conflict"));
    gui.wait_until("three-way report", |gui| gui.shows(&conflict));
    assert!(gui.shows(&format!("{} · $[\"port\"]", tr("analysis.state_left"))));
    assert!(gui.shows(&format!("{} · $[\"name\"]", tr("analysis.state_right"))));
    assert!(gui.shows_text(&trf(
        "analysis.three_way_summary",
        &[("n", "3".into()), ("conflicts", "1".into())]
    )));
    gui.click(tr("analysis.state_conflict"));
    assert!(!gui.shows(&format!("{} · $[\"port\"]", tr("analysis.state_left"))));
    gui.click(tr("analysis.use_right"));
    gui.wait_until("taken", |gui| {
        gui.text_view().panes[1].doc.text() == "port: 80\nmode: safe\nname: a\n"
    });
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn semantic_view_jumps_back_to_source_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("a.json", "{\n  \"timeout\": 30\n}\n"),
            ("b.json", "{\n  \"timeout\": 60\n}\n"),
        ],
    );
    let mut gui = Gui::start(
        "semantic_view",
        compare(&[dir.path().join("a.json"), dir.path().join("b.json")]),
    );
    gui.click(tr("view.mode_semantic"));
    gui.wait_until("semantic report", |gui| {
        gui.shows_text("timeout") && gui.shows_text("30 → 60")
    });
    assert!(gui.shows(tr("analysis.semantic_policy")));
    gui.click(&format!("{} 2:2", tr("analysis.source")));
    assert_eq!(gui.text_view().active_pane, 1);
    assert_eq!(gui.text_view().panes[1].doc.lines[1], "  \"timeout\": 60");
    assert_eq!(
        read(&dir.path().join("b.json")),
        "{\n  \"timeout\": 60\n}\n"
    );
}

#[test]
fn xml_tree_view_aligns_rows_navigates_and_shows_source_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let a = "<catalog>\n  <book id=\"1\">\n    <title>Rust</title>\n  </book>\n  <book id=\"2\" year=\"2020\"/>\n</catalog>\n";
    let b = "<catalog>\n  <book id=\"0\"/>\n  <book id=\"1\">\n    <title>Rust</title>\n  </book>\n  <book id=\"2\" year=\"2021\"/>\n</catalog>\n";
    write(dir.path(), &[("a.xml", a), ("b.xml", b)]);
    let mut gui = Gui::start(
        "xml_tree_view",
        compare(&[dir.path().join("a.xml"), dir.path().join("b.xml")]),
    );
    gui.click(tr("view.mode_tree"));
    // The filters count the changes; there is no sentence repeating them.
    let chip = |key: &'static str, n: usize| format!("{}  ({n})", tr(key));
    gui.wait_until("tree filters", |gui| {
        gui.shows(&chip("analysis.added", 1)) && gui.shows(&chip("analysis.modified", 1))
    });
    assert!(gui.shows(tr("analysis.tree_policy")));
    assert!(gui.shows(tr("analysis.tree_about")));
    // The Tree view only compares: copying and editing are neither shown nor on the keys.
    let menus = gui.app.menus();
    for cmd in [
        Cmd::CopyRight,
        Cmd::CopyAllLeft,
        Cmd::Undo,
        Cmd::Replace,
        Cmd::Indent(false),
        Cmd::DuplicateLines,
        Cmd::MoveLines(true),
        Cmd::SyncPoint,
    ] {
        assert!(!menus.enabled(cmd), "{cmd:?} in the Tree view");
    }
    gui.key(Modifiers::ALT, Key::ArrowRight);
    press(&mut gui, Cmd::DuplicateLines);
    press(&mut gui, Cmd::Indent(false));
    assert!(!gui.text_view().panes[0].doc.modified);
    assert!(!gui.text_view().panes[1].doc.modified);
    // the inserted book is one row with a placeholder on the left
    assert!(gui.shows_text(&format!(
        "{}: {} | <book>",
        tr("analysis.added"),
        tr("analysis.tree_missing")
    )));
    gui.key(Modifiers::ALT, Key::End);
    assert!(gui.text_view().tree.view.selected.is_some());
    // The toolbar counts the changes of the tree, not the lines of the text.
    assert_eq!(gui.text_view().diff_position(), (Some(1), 2));
    assert!(gui.shows_text("@year = \"2021\""));
    gui.key(Modifiers::ALT, Key::ArrowUp);
    assert_eq!(gui.text_view().diff_position(), (Some(0), 2));
    gui.key(Modifiers::ALT, Key::End);
    gui.click(&format!("{} 2:6", tr("analysis.source")));
    assert_eq!(gui.text_view().active_pane, 1);
    assert!(!gui.shows(tr("analysis.tree_policy")));
    assert!(
        gui.app.menus().enabled(Cmd::CopyRight),
        "copying is back in the Text view"
    );
    assert_eq!(read(&dir.path().join("a.xml")), a);
    assert_eq!(read(&dir.path().join("b.xml")), b);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn the_tree_details_are_resized_by_their_top_edge_and_fold_away() {
    let dir = tempfile::tempdir().unwrap();
    let a = "<catalog>\n  <book id=\"1\" year=\"2020\"/>\n</catalog>\n";
    let b = "<catalog>\n  <book id=\"1\" year=\"2021\"/>\n</catalog>\n";
    write(dir.path(), &[("a.xml", a), ("b.xml", b)]);
    let mut gui = Gui::start(
        "xml_tree_details",
        compare(&[dir.path().join("a.xml"), dir.path().join("b.xml")]),
    );
    gui.click(tr("view.mode_tree"));
    gui.wait_until("tree", |gui| gui.shows(tr("analysis.tree_about")));
    gui.key(Modifiers::ALT, Key::Home);
    gui.frames(2);
    let source = format!("{} 2:2", tr("analysis.source"));
    assert!(gui.shows(&source), "the details show where the change is");
    let heading = |gui: &Gui| gui.widget(tr("analysis.tree_details")).rect;
    let top = heading(&gui).top();
    // Tab and screen readers come to the rows before the details of the one selected.
    let at =
        |gui: &Gui, found: &dyn Fn(&Widget) -> bool| gui.widgets.iter().position(found).unwrap();
    let row = at(&gui, &|w| w.label.contains("@year = \"2021\""));
    assert!(row < at(&gui, &|w| named(w, tr("analysis.tree_details"))));
    assert!(row < at(&gui, &|w| named(w, &source)));
    // The button is the heading's one Tab stop, and the edge dragged to resize is none.
    gui.tab_to("the fold button", |w| {
        named(w, tr("analysis.tree_details_hide"))
    });
    gui.tab(false);
    let next = gui.focus.clone().map(|f| f.label);
    assert!(
        next.as_deref()
            .is_some_and(|l| l.starts_with(tr("analysis.source"))),
        "{next:?}"
    );
    gui.tab_to("the last source button", |w| named(w, &source));
    gui.tab(false);
    let after = gui.focus.clone().map(|f| f.label).unwrap_or_default();
    assert!(
        !after.is_empty(),
        "Tab after the details lands on something named"
    );

    // Dragged up by its top edge, the pane is taller.
    // just under the line between the tree and the pane
    let edge = Pos2::new(heading(&gui).center().x + 200.0, top - 2.0);
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    gui.events.push(Event::PointerMoved(edge));
    gui.frame();
    gui.events.push(button(edge, true));
    gui.frame();
    for step in 1..=6 {
        gui.events.push(Event::PointerMoved(
            edge - egui::vec2(0.0, 10.0 * step as f32),
        ));
        gui.frame();
    }
    gui.events.push(button(edge - egui::vec2(0.0, 60.0), false));
    gui.settle();
    let taller = heading(&gui).top();
    assert!((40.0..=62.0).contains(&(top - taller)), "{top} → {taller}");
    // What is remembered is kept in one place for every Tree view and every run, not under
    // this tab's id, which the next run will not have; the tab's own panel state is not saved.
    let memory = crate::ui::xml_tree_view::details_memory();
    let kept = |gui: &Gui| {
        gui.ctx
            .data_mut(|d| d.get_persisted::<(bool, Option<f32>)>(memory))
    };
    assert!(
        matches!(kept(&gui), Some((false, Some(h))) if h > 100.0),
        "{:?}",
        kept(&gui)
    );
    // The tab keeps no height of its own that would win over the one remembered.
    let remembered = kept(&gui).unwrap();
    let shorter = remembered.1.unwrap() - 30.0;
    gui.ctx
        .data_mut(|d| d.insert_persisted(memory, (false, Some(shorter))));
    gui.frames(2);
    assert!((heading(&gui).top() - (taller + 30.0)).abs() < 1.0);
    gui.ctx.data_mut(|d| d.insert_persisted(memory, remembered));
    gui.frames(2);
    assert!((heading(&gui).top() - taller).abs() < 1.0);

    // Folded, only the heading is left, at the bottom; shown again, it has its height back.
    gui.click(tr("analysis.tree_details"));
    gui.frames(2);
    assert!(gui.text_view().tree.view.details_hidden);
    assert!(!gui.shows(&source));
    // The fold is kept with the height, in the memory the window saves when it closes.
    assert!(matches!(kept(&gui), Some((true, Some(_)))));
    assert!(heading(&gui).top() > top, "the folded heading sits lower");
    assert!(gui.shows(tr("analysis.tree_details_show")));
    gui.click(tr("analysis.tree_details_show"));
    gui.frames(2);
    assert!(gui.shows(&source));
    assert!(matches!(kept(&gui), Some((false, Some(_)))));
    assert!((heading(&gui).top() - taller).abs() < 1.0);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());

    // A new run, with new ids for its tabs, starts where the last one was left.
    let saved = kept(&gui).unwrap();
    let mut gui = Gui::start(
        "xml_tree_details_again",
        compare(&[dir.path().join("a.xml"), dir.path().join("b.xml")]),
    );
    gui.ctx.data_mut(|d| d.insert_persisted(memory, saved));
    gui.click(tr("view.mode_tree"));
    gui.wait_until("tree", |gui| gui.shows(tr("analysis.tree_about")));
    gui.frames(2);
    assert!((heading(&gui).top() - taller).abs() < 1.0);
    // A height the window has no room for is drawn shorter, but is still the one remembered.
    let tall = (false, Some(5000.0_f32));
    gui.ctx.data_mut(|d| d.insert_persisted(memory, tall));
    gui.frames(2);
    assert!(heading(&gui).top() > 0.0, "the pane fits the window");
    assert_eq!(kept(&gui), Some(tall));
    gui.ctx
        .data_mut(|d| d.insert_persisted(memory, (true, saved.1)));
    gui.frames(2);
    assert!(gui.text_view().tree.view.details_hidden);
    assert!(gui.shows(tr("analysis.tree_details_show")));
}

#[test]
fn view_commands_offer_only_the_views_the_files_have() {
    use crate::ui::text_view::ViewMode;
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("a.xml", "<a><b>1</b></a>"),
            ("b.xml", "<a><b>2</b></a>"),
            ("a.txt", "one\n"),
            ("b.txt", "two\n"),
        ],
    );
    let mut gui = Gui::start(
        "view_commands",
        compare(&[dir.path().join("a.xml"), dir.path().join("b.xml")]),
    );
    let labels = |gui: &Gui| -> Vec<String> {
        gui.app
            .palette_entries()
            .into_iter()
            .map(|e| e.label)
            .collect()
    };
    let tree = tr(Cmd::ShowView(ViewMode::Tree).label()).to_string();
    let table = tr(Cmd::ShowView(ViewMode::Table).label()).to_string();
    let text = tr(Cmd::ShowView(ViewMode::Text).label()).to_string();
    let shown = labels(&gui);
    assert!(shown.contains(&tree), "{shown:?}");
    assert!(
        !shown.contains(&table) && !shown.contains(&text),
        "{shown:?}"
    );
    gui.app.run(Cmd::ShowView(ViewMode::Tree), &gui.ctx);
    gui.wait_until("tree", |gui| gui.shows(tr("analysis.tree_about")));
    assert!(gui.text_view().compare_only());
    // The view shown is not offered again, and the way back is.
    let shown = labels(&gui);
    assert!(!shown.contains(&tree) && shown.contains(&text), "{shown:?}");
    gui.app.run(Cmd::ShowView(ViewMode::Text), &gui.ctx);
    gui.frames(2);
    assert!(!gui.text_view().compare_only());
    // Plain text has no other view, so none is offered or shown.
    let mut gui = Gui::start(
        "view_commands_text",
        compare(&[dir.path().join("a.txt"), dir.path().join("b.txt")]),
    );
    gui.app.run(Cmd::ShowView(ViewMode::Tree), &gui.ctx);
    gui.frames(2);
    assert!(!gui.text_view().compare_only());
    assert!(!labels(&gui).iter().any(|l| l == &tree || l == &text));
}

#[test]
fn value_tree_view_aligns_json_yaml_and_toml_by_key() {
    let dir = tempfile::tempdir().unwrap();
    let a = "{\"name\":\"w\",\"server\":{\"port\":8080,\"timeout\":30},\"tags\":[\"x\",\"y\"],\"users\":[{\"id\":1},{\"id\":2}]}";
    let b = "{\n  \"server\": {\"timeout\": 45, \"port\": 8080},\n  \"name\": \"w\",\n  \"tags\": [\"x\", \"y\", \"z\"],\n  \"users\": [{\"id\": 1}, {\"id\": 2}]\n}\n";
    write(dir.path(), &[("a.json", a), ("b.json", b)]);
    let mut gui = Gui::start(
        "value_tree_view",
        compare(&[dir.path().join("a.json"), dir.path().join("b.json")]),
    );
    gui.click(tr("view.mode_tree"));
    let chip = |key: &'static str, n: usize| format!("{}  ({n})", tr(key));
    gui.wait_until("tree filters", |gui| {
        gui.shows(&chip("analysis.added", 1)) && gui.shows(&chip("analysis.modified", 1))
    });
    // What the view pairs and counts is a click away.
    gui.click(tr("analysis.tree_about"));
    gui.frames(2);
    assert!(gui.shows(tr("analysis.tree_policy_values")));
    // What the matching paired is in its menu.
    gui.click(tr("analysis.tree_matching"));
    gui.frames(2);
    assert!(gui.shows(&trf(
        "analysis.tree_identified",
        &[("n", "2".into()), ("member", "id".into())]
    )));
    assert!(gui.shows_text(&format!(
        "{}: timeout: 30 | timeout: 45",
        tr("analysis.modified")
    )));
    assert!(gui.shows_text(&format!(
        "{}: {} | [2]: \"z\"",
        tr("analysis.added"),
        tr("analysis.tree_missing")
    )));
    gui.key(Modifiers::ALT, Key::Home);
    assert!(gui.shows_text("$.server.timeout"));
    assert_eq!(read(&dir.path().join("a.json")), a);
    assert_eq!(read(&dir.path().join("b.json")), b);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn xml_tree_key_rules_pair_reordered_elements_and_warn_about_duplicates() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            (
                "a.xml",
                "<lib><book id='1'>A</book><book id='2'>B</book></lib>",
            ),
            (
                "b.xml",
                "<lib><book id='2'>B</book><book id='1'>A2</book></lib>",
            ),
            (
                "c.xml",
                "<lib><book id='1'>A</book><book id='1'>B</book></lib>",
            ),
        ],
    );
    let mut gui = Gui::start(
        "xml_tree_keys",
        compare(&[dir.path().join("a.xml"), dir.path().join("b.xml")]),
    );
    gui.click(tr("view.mode_tree"));
    gui.wait_until("tree", |gui| gui.shows(tr("analysis.tree_expand")));
    gui.click(tr("analysis.tree_matching"));
    gui.frames(2);
    gui.click(tr("analysis.tree_keys"));
    gui.type_text("book@id");
    // Closing the menu right after typing applies the rules, without waiting for the pause.
    gui.click(tr("analysis.tree_expand"));
    assert_eq!(gui.text_view().tree.view.applied_keys, "book@id");
    // The button shows the rules in force.
    gui.click(&format!("{}: book@id", tr("analysis.tree_matching")));
    let keyed = trf("analysis.tree_keyed", &[("n", "2".into())]);
    gui.wait_until("keyed pairing", |gui| gui.shows(&keyed));
    assert!(gui.shows_text(tr("analysis.moved")));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let mut gui = Gui::start(
        "xml_tree_duplicates",
        compare(&[dir.path().join("a.xml"), dir.path().join("c.xml")]),
    );
    gui.click(tr("view.mode_tree"));
    gui.wait_until("tree", |gui| gui.shows(tr("analysis.tree_expand")));
    gui.click(tr("analysis.tree_matching"));
    gui.frames(2);
    gui.click(tr("analysis.tree_keys"));
    gui.type_text("book@id");
    let warning = trf(
        "analysis.tree_key_warning",
        &[
            ("rule", "book@id".into()),
            ("duplicates", "2".into()),
            ("missing", "0".into()),
        ],
    );
    gui.wait_until("duplicate key warning", |gui| gui.shows(&warning));
}

#[test]
fn xml_tree_key_rules_typed_before_the_first_result_stay_in_an_open_menu() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("a.xml", "<lib><book id='1'>A</book></lib>"),
            ("b.xml", "<lib><book id='1'>B</book></lib>"),
        ],
    );
    let mut gui = Gui::start(
        "xml_tree_keys_carried",
        compare(&[dir.path().join("a.xml"), dir.path().join("b.xml")]),
    );
    gui.click(tr("view.mode_tree"));
    gui.wait_until("tree", |gui| gui.shows(tr("analysis.tree_expand")));
    // As the first comparison finishes: the field was drawn last frame, has focus, and is
    // now only in the Matching menu, which is closed.
    let field = crate::ui::xml_tree_view::keys_field_id();
    gui.click(tr("analysis.tree_matching"));
    gui.frames(2);
    gui.click(tr("analysis.tree_keys"));
    assert!(gui.ctx.memory(|m| m.has_focus(field)));
    let owner = text_view_mut(&mut gui).tree.view.owner.unwrap();
    egui::Popup::close_id(&gui.ctx, owner.with(("xml_tree_menu", "matching")));
    text_view_mut(&mut gui).tree.view.keys_alone = true;
    gui.frames(2);
    assert!(
        gui.shows(tr("analysis.tree_keys")),
        "the Matching menu opened"
    );
    assert!(
        gui.ctx.memory(|m| m.has_focus(field)),
        "the field kept focus"
    );
    // Without focus, a field drawn on its own does not open the menu.
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    text_view_mut(&mut gui).tree.view.keys_alone = true;
    gui.frames(2);
    assert!(!gui.shows(tr("analysis.tree_keys")));
}

#[test]
fn semantic_tree_groups_paths_and_an_array_key_pairs_moved_elements() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            (
                "a.json",
                r#"{"items":[{"id":"a","v":1},{"id":"b","v":2}],"name":"x"}"#,
            ),
            (
                "b.json",
                r#"{"items":[{"id":"b","v":2},{"id":"a","v":10}],"name":"y"}"#,
            ),
        ],
    );
    let mut gui = Gui::start(
        "semantic_tree",
        compare(&[dir.path().join("a.json"), dir.path().join("b.json")]),
    );
    gui.click(tr("view.mode_semantic"));
    let wait_for = |gui: &mut Gui, label: &str| gui.wait_until(label, |gui| gui.shows(label));
    wait_for(&mut gui, "[\"items\"] (4)");
    assert!(gui.shows("[\"name\"] (1)"));
    assert!(gui.shows("[0] (2)"));
    gui.click(tr("analysis.array_key"));
    gui.type_text("id");
    // In a swap of two, either element may be the one that moved.
    let moved = format!(
        "{} · {} · {}",
        tr("analysis.moved"),
        trf("analysis.moved_from", &[("path", "$[\"items\"][0]".into())]),
        tr("analysis.ambiguous")
    );
    wait_for(&mut gui, &moved);
    assert!(gui.shows(tr("analysis.ambiguous_hint")));
    assert!(gui.shows(tr("analysis.paired_by_key")));
    assert!(gui.shows("[\"items\"][1] (2)"));
    assert!(gui.shows("[\"v\"] (1)"));
    assert!(gui.shows("1 → 10"));
    gui.click(tr("analysis.moved"));
    assert!(gui.shows(&moved));
    assert!(!gui.shows("[\"name\"] (1)"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn yaml_and_toml_compares_offer_the_semantic_view() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("a.yaml", "db:\n  port: 5432\n"),
            ("b.yaml", "db:\n  port: 6543\n"),
            ("a.toml", "[db]\nport = 5432\n"),
            ("b.toml", "[db]\nport = 6543\n"),
        ],
    );
    for (name, ext, before) in [
        ("semantic_yaml", "yaml", "5432 → 6543"),
        ("semantic_toml", "toml", "5432 → 6543"),
    ] {
        let mut gui = Gui::start(
            name,
            compare(&[
                dir.path().join(format!("a.{ext}")),
                dir.path().join(format!("b.{ext}")),
            ]),
        );
        gui.click(tr("view.mode_semantic"));
        gui.wait_until(before, |gui| gui.shows(before));
        assert!(gui.shows("[\"db\"][\"port\"] (1)"));
        assert!(gui.shows(tr("analysis.array_key")));
        gui.click(&format!("{} 2:2", tr("analysis.source")));
        assert_eq!(gui.text_view().active_pane, 1);
    }
}

#[test]
fn merge_verification_preview_never_edits_the_middle_pane() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("left.txt", "a\nLEFT\nc\nd\n"),
            ("base.txt", "a\nb\nc\nd\n"),
            ("right.txt", "a\nb\nc\nRIGHT\n"),
        ],
    );
    let mut gui = Gui::start(
        "merge_verification",
        compare(&[
            dir.path().join("left.txt"),
            dir.path().join("base.txt"),
            dir.path().join("right.txt"),
        ]),
    );
    gui.click(tr("drawer.toggle"));
    assert!(gui.shows(tr("analysis.merge_verification")));
    gui.click(tr("analysis.preview_merge"));
    gui.wait_until("merge preview", |gui| {
        gui.shows_text(tr("analysis.planned_changes"))
    });
    assert!(gui.shows(tr("analysis.not_run")));
    assert_eq!(gui.text_view().panes[1].doc.text(), "a\nb\nc\nd\n");
    assert_eq!(read(&dir.path().join("base.txt")), "a\nb\nc\nd\n");
    gui.click(tr("analysis.validate_result"));
    assert!(
        gui.shows(tr("analysis.failed")),
        "unmerged base cannot validate as merged output"
    );
}

#[test]
fn start_page_baselines_open_frozen_binary_bytes_without_original_inputs() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("left");
    let b = dir.path().join("right");
    for path in [&a, &b] {
        std::fs::create_dir(path).unwrap();
    }
    std::fs::write(a.join("a.bin"), b"\0A").unwrap();
    std::fs::write(b.join("a.bin"), b"\0B").unwrap();
    let config: String = (0..10).map(|i| format!("key{i} = {i}\n")).collect();
    std::fs::write(a.join("old.cfg"), &config).unwrap();
    std::fs::write(b.join("new.cfg"), config.replace("key3 = 3", "key3 = 30")).unwrap();
    std::fs::write(a.join("merge.txt"), "one\n").unwrap();
    std::fs::write(b.join("merge.txt"), "<<<<<<< ours\none\n").unwrap();
    let mut gui = Gui::start("baseline_binary", None);
    gui.click(tr("start.task_baselines"));
    gui.click(tr("baseline.left"));
    gui.type_text(&format!("folder:{}", a.display()));
    gui.click(tr("baseline.right"));
    gui.type_text(&format!("folder:{}", b.display()));
    gui.click(tr("baseline.compare"));
    let wait_for = |gui: &mut Gui, label: &str| gui.wait_until(label, |gui| gui.shows(label));
    wait_for(&mut gui, tr("baseline.captured"));
    let category = |key: &'static str, rest: &str| format!("{} {rest}", tr(key));
    let renamed = category("baseline.cat.renamed_modified", "new.cfg");
    // a filter chip is named by its label and count
    let chip = |key: &'static str, n: &str| format!("{}  ({n})", tr(key));
    let priority = chip("baseline.high_priority", "1");
    assert!(gui.shows(&chip("baseline.cat.binary_changed", "1")));
    assert!(gui.shows(&priority));
    assert!(gui.shows(&renamed));
    assert!(gui.shows(&trf(
        "baseline.renamed_from",
        &[("path", "old.cfg".into()), ("n", "90".into())]
    )));
    assert!(gui.shows_text(&trf("baseline.captured_at", &[("time", String::new())])));
    let click = |gui: &mut Gui, label: &str| {
        gui.scroll_to(label);
        gui.click(label);
    };
    click(&mut gui, &chip("baseline.cat.renamed_modified", "1"));
    assert!(gui.shows(&renamed));
    assert!(!gui.shows(&category("baseline.cat.binary_changed", "a.bin")));
    click(&mut gui, tr("baseline.not_rename"));
    wait_for(&mut gui, &category("baseline.cat.added", "new.cfg"));
    assert!(gui.shows(&category("baseline.cat.deleted", "old.cfg")));
    let restore = trf("baseline.restore_renames", &[("n", "1".into())]);
    click(&mut gui, &restore);
    wait_for(&mut gui, &renamed);
    assert!(!gui.shows(&restore));
    click(&mut gui, &priority);
    assert!(gui.shows(&category("baseline.cat.modified", "merge.txt")));
    assert!(gui.shows(tr("baseline.high_priority")));
    assert!(!gui.shows(&renamed));
    click(&mut gui, tr("analysis.all"));
    std::fs::remove_file(a.join("a.bin")).unwrap();
    std::fs::remove_file(b.join("a.bin")).unwrap();
    let binary = category("baseline.cat.binary_changed", "a.bin");
    gui.scroll_to(&binary);
    gui.click(&binary);
    let Content::Binary(view) = gui.app.tabs[gui.app.active].content.view() else {
        panic!("captured binary compare expected")
    };
    assert_eq!(
        view.data
            .iter()
            .map(|data| data.as_slice())
            .collect::<Vec<_>>(),
        [b"\0A", b"\0B"]
    );
    assert!(view.read_only.iter().all(|r| *r));
}

#[test]
fn a_policy_is_checked_with_the_review_of_the_folder_and_opens_what_it_finds() {
    use crate::core::review_state::{prints, Decision, State};
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let lines = |last: &str| format!("one\ntwo\nthree\n{last}\n");
    write(
        d,
        &[
            ("left/src/a.c", &lines("four")),
            ("right/src/a.c", &lines("<<<<<<< mine")),
            ("left/src/b.c", "b\n"),
            ("right/src/b.c", "B\n"),
            (
                "policy.json",
                r#"{"version": 1, "name": "Team rules", "checks": [
                    {"check": "no_conflicts"},
                    {"check": "reviewed", "paths": ["src/b.c"]},
                    {"check": "reviewed", "name": "All of src", "paths": ["src/**"], "level": "warn"}
                ]}"#,
            ),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("policy_panel", config(), compare(&roots));
    gui.click(tr("drawer.toggle"));
    gui.click(tr("baseline.title"));
    let asked = super::super::file_dialog::asked();
    gui.click(tr("policy.choose"));
    assert_eq!(super::super::file_dialog::asked(), asked + 1);
    let check = |gui: &mut Gui| {
        let Content::Folder(view) = &mut gui.app.tabs[0].content else {
            panic!("a folder comparison")
        };
        view.baseline_panel.policy.chosen = Some(d.join("policy.json"));
    };
    let status = |name: &str, key: &'static str| format!("{name}: {}", tr(key));
    check(&mut gui);
    let outcome = status("Team rules", "policy.fail");
    gui.wait_until(&outcome, |gui| gui.shows(&outcome));
    let reviewed = tr("policy.reviewed");
    assert!(gui.shows(&status(tr("policy.no_conflicts"), "policy.fail")));
    assert!(gui.shows(&status(reviewed, "policy.fail")));
    assert!(gui.shows(&status("All of src", "policy.warn")));

    // The review of the open folders counts, saved or not.
    let options = gui.app.cfg.comparison_options();
    let Content::Folder(view) = &mut gui.app.tabs[0].content else {
        panic!("a folder comparison")
    };
    let decision = Decision {
        fingerprint: prints("src/b.c", &roots, &options).unwrap().fingerprint,
        state: State::Accepted,
        ..Decision::default()
    };
    view.workspace.entries.insert("src/b.c".into(), decision);
    check(&mut gui);
    let accepted = status(reviewed, "policy.pass");
    gui.wait_until(&accepted, |gui| gui.shows(&accepted));

    let finding = format!("src/a.c:4: {}", tr("policy.f_conflict_markers"));
    gui.scroll_to(&finding);
    gui.click(&finding);
    let view = gui.text_view();
    assert_eq!(view.panes[1].doc.lines[3], "<<<<<<< mine");
    assert_eq!((view.active_pane, view.cursor_row), (1, Some(3)));
    assert!(view.panes.iter().all(|pane| pane.doc.read_only));
}

#[test]
fn a_policy_is_checked_on_a_merge_before_it_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left.json", "{\n  \"a\": 5,\n  \"b1\": 1,\n  \"b2\": 1,\n  \"b3\": 1,\n  \"b4\": 1,\n  \"b5\": 1,\n  \"b6\": 1,\n  \"b7\": 1,\n  \"b8\": 1,\n  \"c\": 1\n}\n"),
            ("base.json", "{\n  \"a\": 1,\n  \"b1\": 1,\n  \"b2\": 1,\n  \"b3\": 1,\n  \"b4\": 1,\n  \"b5\": 1,\n  \"b6\": 1,\n  \"b7\": 1,\n  \"b8\": 1,\n  \"c\": 1\n}\n"),
            ("right.json", "{\n  \"a\": 1,\n  \"b1\": 1,\n  \"b2\": 1,\n  \"b3\": 1,\n  \"b4\": 1,\n  \"b5\": 1,\n  \"b6\": 1,\n  \"b7\": 1,\n  \"b8\": 1,\n  \"c\": 9\n}\n"),
            (
                "policy.json",
                r#"{"version": 1, "checks": [
                    {"check": "merge_verified"},
                    {"check": "field_limits", "paths": ["base.json"],
                     "fields": [{"path": "$.c", "max": 5}]}
                ]}"#,
            ),
        ],
    );
    let paths = ["left.json", "base.json", "right.json"].map(|name| d.join(name));
    let mut gui = Gui::start("merge_policy", compare(&paths));
    gui.click(tr("drawer.toggle"));
    assert!(gui.shows(tr("policy.choose")));
    let check = |gui: &mut Gui| {
        text_view_mut(gui).merge_policy.1.chosen = Some(d.join("policy.json"));
    };
    let status = |key: &'static str, status: &'static str| format!("{}: {}", tr(key), tr(status));
    let wait = |gui: &mut Gui, text: String| gui.wait_until(&text, |gui| gui.shows(&text));
    // Nothing is merged yet: the changes of both sides are missing.
    check(&mut gui);
    wait(&mut gui, status("policy.merge_verified", "policy.fail"));
    assert!(gui.shows(&status("policy.field_limits", "policy.pass")));

    text_view_mut(&mut gui).auto_merge();
    gui.settle();
    // What was said of the result before is not said of this one.
    assert!(!gui.shows(&status("policy.merge_verified", "policy.fail")));
    check(&mut gui);
    wait(&mut gui, status("policy.merge_verified", "policy.pass"));
    assert!(gui.shows(&status("policy.field_limits", "policy.fail")));
    let above = trf("policy.f_above_max", &[("limit", "5".into())]);
    let finding = format!("base.json:11: $[\"c\"]: {above} (1 → 9)");
    // Folding the lines alike changes how the result is shown, not what it is.
    for fold in [true, false] {
        text_view_mut(&mut gui).set_collapse(fold);
        gui.settle();
        assert!(gui.shows(&status("policy.field_limits", "policy.fail")));
    }
    gui.scroll_to(&finding);
    gui.click(&finding);
    let view = gui.text_view();
    assert_eq!((view.active_pane, view.cursor_row), (1, Some(10)));
    // Only looked at: the file is as it was.
    assert!(read(&paths[1]).contains("\"a\": 1"));
}

#[test]
fn semantic_source_navigation_merges_the_selected_later_block_only() {
    let dir = tempfile::tempdir().unwrap();
    let left = "{\n  \"a\": 1,\n  \"same1\": true,\n  \"same2\": true,\n  \"same3\": true,\n  \"b\": 2\n}\n";
    let right = left
        .replace("\"a\": 1", "\"a\": 10")
        .replace("\"b\": 2", "\"b\": 20");
    write(dir.path(), &[("a.json", left), ("b.json", &right)]);
    let mut gui = Gui::start(
        "semantic_source_merge",
        compare(&[dir.path().join("a.json"), dir.path().join("b.json")]),
    );
    gui.click(tr("view.mode_semantic"));
    let source = format!("{} 2:6", tr("analysis.source"));
    gui.wait_until(&source, |gui| gui.shows(&source));
    gui.click(&source);
    gui.app.run(Cmd::CopyRight, &gui.ctx);
    gui.settle();
    assert_eq!(
        gui.text_view().panes[1].doc.text(),
        right.replace("\"b\": 20", "\"b\": 2")
    );
}

#[test]
fn captured_impact_source_opens_at_its_evidence_line() {
    let mut gui = Gui::start("impact_source", None);
    let mut doc = text::doc_from_bytes(None, b"first\nreference here\nlast\n", None);
    doc.read_only = true;
    gui.app
        .open_captured(super::super::baseline_panel::CapturedComparison::Source {
            docs: vec![doc.clone(), doc],
            line: 2,
        });
    gui.settle();
    let view = gui.text_view();
    assert_eq!(view.cursor_row, Some(1));
    assert!(view.panes.iter().all(|pane| pane.doc.read_only));
}

#[test]
fn exact_impact_findings_link_to_the_folder_review_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/src/util.ts", "export const x = 1;\n"),
            ("right/src/util.ts", "export const x = 2;\n"),
            ("left/src/app.ts", "import { x } from \"./util\";\n"),
            ("right/src/app.ts", "import { x } from \"./util\";\n"),
        ],
    );
    let mut gui = Gui::with_config(
        "impact_review_link",
        config(),
        compare(&[d.join("left"), d.join("right")]),
    );
    gui.click(tr("drawer.toggle"));
    gui.click(tr("baseline.title"));
    gui.click(tr("impact.title"));
    gui.click(tr("baseline.compare"));
    let finding = format!("{} · src/app.ts:1", tr("impact.exact"));
    gui.wait_until(&finding, |gui| gui.shows(&finding));
    gui.scroll_to(tr("impact.review"));
    gui.click(tr("impact.review"));
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder comparison");
    };
    assert_eq!(
        view.drawer_tab,
        super::super::folder_view::FolderPanel::Review
    );
    assert_eq!(view.workspace.current.as_deref(), Some("src/app.ts"));
    assert!(gui.shows(tr("workspace.next")));
    assert!(gui.shows("src/app.ts"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn investigate_impact_from_folder_row_focuses_findings_for_that_change() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/src/util.ts", "export const x = 1;\n"),
            ("right/src/util.ts", "export const x = 2;\n"),
            ("left/src/app.ts", "import { x } from \"./util\";\n"),
            ("right/src/app.ts", "import { x } from \"./util\";\n"),
            ("left/src/other.ts", "export const y = 1;\n"),
            ("right/src/other.ts", "export const y = 2;\n"),
        ],
    );
    let mut gui = Gui::with_config(
        "impact_investigate",
        config(),
        compare(&[d.join("left"), d.join("right")]),
    );
    gui.click("Expand src");
    gui.settle();
    let right_click = |gui: &mut Gui, label: &str| {
        let pos = gui.widget(label).rect.center();
        gui.events.push(Event::PointerMoved(pos));
        gui.frame();
        for pressed in [true, false] {
            gui.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            gui.frame();
        }
        gui.settle();
    };
    right_click(&mut gui, "util.ts");
    gui.click(tr("impact.investigate"));
    gui.settle();
    let Content::Folder(view) = &gui.app.tabs[0].content else {
        panic!("Expected a folder comparison");
    };
    assert!(view.drawer_open);
    assert_eq!(
        view.drawer_tab,
        super::super::folder_view::FolderPanel::Baselines
    );
    let finding = format!("{} · src/app.ts:1", tr("impact.exact"));
    gui.wait_until(&finding, |gui| gui.shows(&finding));
    let focus = trf("impact.focus", &[("path", "src/util.ts".into())]);
    assert!(gui.shows(&focus));
    assert!(gui.shows(tr("impact.clear_focus")));
    assert!(gui.shows(&finding));
    gui.scroll_to(tr("impact.clear_focus"));
    gui.click(tr("impact.clear_focus"));
    gui.settle();
    assert!(
        !gui.shows(&focus),
        "clearing the focus filter should hide {focus}"
    );
}

/// A font's size is typed in points, or picked from the scale stops of the desktop's size;
/// 1x follows the desktop again.
#[test]
fn a_font_size_is_typed_or_picked_from_the_scale_stops() {
    use crate::config::FontChoice;
    let mut gui = Gui::start("font_size_scale", None);
    let system = crate::ui::system_fonts::code();
    let range = FontChoice::SIZES;
    let size_box = format!("{} \u{2013} {}", tr("opt.code_font"), tr("col.size"));
    let slider = format!("{} \u{2013} {}", tr("opt.code_font"), tr("opt.font_scale"));
    let open = |gui: &mut Gui| {
        gui.app.open_options(OptTab::General);
        gui.settle();
    };

    // The code-font scale sits under the fold on the General page; bring it above OK.
    let show_scale = |gui: &mut Gui| {
        open(gui);
        let ok_top = gui.widget(tr("btn.ok")).rect.top();
        let pane = egui::pos2(gui.widget(tr("btn.ok")).rect.left() - 300.0, ok_top - 120.0);
        for _ in 0..12 {
            let rail = gui
                .widgets
                .iter()
                .find(|w| w.role == accesskit::Role::Slider && named(w, &slider));
            if rail.is_some_and(|w| w.rect.bottom() < ok_top) {
                return;
            }
            gui.events.push(Event::PointerMoved(pane));
            gui.events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -120.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: Modifiers::NONE,
            });
            gui.frames(6);
        }
        panic!("code font scale stays under the dialog's buttons");
    };
    let rail = |gui: &Gui| {
        gui.widgets
            .iter()
            .find(|w| w.role == accesskit::Role::Slider && named(w, &slider))
            .expect("code font scale")
            .rect
    };

    // Typed, and taken with Enter.
    open(&mut gui);
    gui.click(&size_box);
    gui.key(CMD, Key::A);
    gui.type_text("15,5");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.click(tr("btn.ok"));
    assert_eq!(gui.app.cfg.code_font.size, 15.5);

    // The ends of the slider are its smallest and largest offered stops (0.9x … 1.5x).
    show_scale(&mut gui);
    let rect = rail(&gui);
    gui.click_at(egui::pos2(rect.left() + 2.0, rect.center().y));
    gui.click(tr("btn.ok"));
    assert_eq!(
        gui.app.cfg.code_font.size,
        FontChoice::scale_size(system, 1, &range)
    );
    show_scale(&mut gui);
    let rect = rail(&gui);
    gui.click_at(egui::pos2(rect.right() - 2.0, rect.center().y));
    gui.click(tr("btn.ok"));
    assert_eq!(
        gui.app.cfg.code_font.size,
        FontChoice::scale_size(system, 5, &range)
    );

    // From the keyboard: three stops down from 1.5x is 1x, which follows the desktop.
    show_scale(&mut gui);
    let rect = rail(&gui);
    gui.click_at(egui::pos2(rect.right() - 2.0, rect.center().y));
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    gui.click(tr("btn.ok"));
    assert_eq!(gui.app.cfg.code_font.size, 0.0);
    assert_eq!(
        gui.app
            .cfg
            .code_font
            .scale_stop(system, &range, crate::config::FontChoice::CODE_MIN_SCALE),
        Some(1)
    );
}

/// A setting's slider takes its value from where it is clicked, ends included, and steps by
/// one from the arrow keys; its value box is named after it.
#[test]
fn a_setting_slider_is_clicked_or_stepped() {
    let mut gui = Gui::start("setting_slider", None);
    let slider = tr("opt.bytes_per_line");
    let open = |gui: &mut Gui| {
        gui.app.open_options(OptTab::Media);
        gui.settle();
    };
    // The slider, not its label after it.
    let rail = |gui: &Gui| {
        gui.widgets
            .iter()
            .find(|w| w.role == accesskit::Role::Slider && named(w, slider))
            .expect("the slider")
            .rect
    };

    open(&mut gui);
    // Its value box is read out as the same setting.
    assert!(
        gui.widgets
            .iter()
            .any(|w| w.role == accesskit::Role::SpinButton && named(w, slider)),
        "the value box is named"
    );
    let rect = rail(&gui);
    gui.click_at(egui::pos2(rect.left() + 1.0, rect.center().y));
    gui.click(tr("btn.ok"));
    assert_eq!(gui.app.cfg.binary_bytes_per_line, 4);

    open(&mut gui);
    let rect = rail(&gui);
    gui.click_at(egui::pos2(rect.right() - 1.0, rect.center().y));
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    gui.key(Modifiers::NONE, Key::ArrowLeft);
    gui.click(tr("btn.ok"));
    assert_eq!(gui.app.cfg.binary_bytes_per_line, 62);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// Scrolls the General page of Options until the layout setting is above the dialog's
/// buttons: the fonts above it take most of a small window.
fn show_layout_setting(gui: &mut Gui) {
    let ok = gui.widget(tr("btn.ok")).rect;
    let ok_top = ok.top();
    // Over the page, above the buttons.
    let pane = egui::pos2(ok.left() - 300.0, ok_top - 120.0);
    for _ in 0..10 {
        if gui.widget(tr("view.layout_aligned")).rect.bottom() < ok_top {
            return;
        }
        gui.events.push(Event::PointerMoved(pane));
        gui.events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -120.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        gui.frames(6);
    }
    panic!("the layout setting stays under the dialog's buttons");
}

#[test]
fn text_layout_settings_apply_immediately_and_keep_merge_content_correct() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("a.txt", "start\nend\n"),
            ("b.txt", "start\ninserted\nend\n"),
        ],
    );
    let mut gui = Gui::start(
        "text_layout",
        compare(&[dir.path().join("a.txt"), dir.path().join("b.txt")]),
    );
    gui.click(tr("menu.options").trim_end_matches(['.', '…']));
    show_layout_setting(&mut gui);
    gui.click(tr("view.layout_aligned"));
    gui.click(tr("btn.cancel"));
    assert_eq!(gui.app.cfg.text_layout, TextLayout::Compact);
    gui.click(tr("menu.options").trim_end_matches(['.', '…']));
    show_layout_setting(&mut gui);
    gui.click(tr("view.layout_aligned"));
    gui.click(tr("btn.ok"));
    assert_eq!(gui.app.cfg.text_layout, TextLayout::Aligned);
    gui.app.run(Cmd::FirstDiff, &gui.ctx);
    gui.app.run(Cmd::CopyLeft, &gui.ctx);
    gui.settle();
    assert_eq!(
        gui.text_view().panes[0].doc.text(),
        "start\ninserted\nend\n"
    );
    gui.app.cfg.text_layout = TextLayout::Compact;
    gui.settle();
    assert_eq!(
        gui.text_view().panes[0].doc.text(),
        "start\ninserted\nend\n"
    );

    gui.click(tr("view.layout_aligned"));
    gui.settle();
    assert_eq!(
        gui.app.cfg.text_layout,
        TextLayout::Aligned,
        "the toolbar sets the shared layout"
    );
    gui.menu(&[
        tr("menu.view"),
        tr("view.layout"),
        tr("view.layout_compact"),
    ]);
    assert_eq!(gui.app.cfg.text_layout, TextLayout::Compact);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn escape_closes_only_the_active_compare_and_leaves_the_start_page_open() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "a\n"),
            ("b.txt", "b\n"),
            ("c.txt", "c\n"),
            ("d.txt", "d\n"),
        ],
    );
    let mut gui = Gui::start("escape_tabs", compare(&[d.join("a.txt"), d.join("b.txt")]));
    let first = gui.app.tabs[0].id;
    gui.drop_files(&[d.join("c.txt"), d.join("d.txt")]);
    assert_eq!(gui.app.tabs.len(), 2);
    gui.click(tr("menu.file"));
    assert!(
        egui::Popup::is_any_open(&gui.ctx),
        "clicked menu should be tracked as open"
    );
    gui.key(Modifiers::NONE, Key::Escape);
    assert_eq!(
        gui.app.tabs.len(),
        2,
        "menu dismissal must not also close a tab"
    );
    gui.key(CMD, Key::O);
    assert!(gui.app.open_dlg.is_some());
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.app.open_dlg.is_none());
    assert_eq!(
        gui.app.tabs.len(),
        2,
        "dialog dismissal must not also close a tab"
    );
    gui.key(Modifiers::NONE, Key::Escape);
    assert_eq!(gui.app.tabs.len(), 1);
    assert_eq!(gui.app.tabs[0].id, first);
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.app.tabs.is_empty());
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(!gui.closed);
}

#[test]
fn start_page_stays_in_front_of_open_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    std::fs::create_dir_all(d.join("keep-left")).unwrap();
    std::fs::create_dir_all(d.join("keep-right")).unwrap();
    write(&d.join("keep-left"), &[("a.txt", "a\n")]);
    write(&d.join("keep-right"), &[("a.txt", "b\n")]);
    let mut gui = Gui::start(
        "start_page_keeps_tabs",
        compare(&[d.join("keep-left"), d.join("keep-right")]),
    );
    assert_eq!(gui.app.tabs.len(), 1);
    assert!(!gui.shows(tr("start.task_sample")));
    gui.key(CMD, Key::N);
    assert_eq!(gui.app.tabs.len(), 2);
    gui.click(tr("tab.home"));
    assert_eq!(gui.app.tabs.len(), 2, "open tabs stay");
    assert!(
        gui.shows(tr("start.task_sample")),
        "the start page is in front"
    );
    gui.key(Modifiers::NONE, Key::Escape);
    assert_eq!(
        gui.app.tabs.len(),
        2,
        "Escape on the start page does not close a tab"
    );
    gui.key(CMD, Key::W);
    assert_eq!(
        gui.app.tabs.len(),
        2,
        "Close tab shortcut does not close a tab behind the start page"
    );
    let tab = gui
        .widgets
        .iter()
        .find(|w| {
            w.role == accesskit::Role::Button
                && w.rect.top() < 100.0
                && w.label.contains("keep-left")
        })
        .unwrap_or_else(|| panic!("no folder tab\n{}", gui.describe()))
        .rect;
    gui.click_at(tab.center());
    assert_eq!(gui.app.tabs.len(), 2);
    assert!(
        !gui.shows(tr("start.task_sample")),
        "choosing a tab comes back to it"
    );
    gui.click(tr("tab.layout_vertical"));
    gui.click(tr("tab.home"));
    assert_eq!(gui.app.tabs.len(), 2);
    assert!(gui.shows(tr("start.task_sample")));
}

#[test]
fn escape_search_and_unsaved_confirmation_take_priority_over_closing() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\nleft\n"), ("b.txt", "one\nright\n")]);
    let mut gui = Gui::start(
        "escape_priority",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    gui.key(CMD, Key::F);
    gui.type_text("one");
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(!gui.text_view().find.open);
    assert_eq!(gui.app.tabs.len(), 1);
    gui.key(ALT, Key::ArrowRight);
    assert!(gui.text_view().panes[1].doc.modified);
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.shows(tr("dlg.unsaved")));
    assert_eq!(gui.app.tabs.len(), 1);
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.app.prompt.is_none());
    assert_eq!(gui.app.tabs.len(), 1);
    gui.key(Modifiers::NONE, Key::Escape);
    gui.click(tr("btn.discard"));
    assert!(gui.app.tabs.is_empty());
    assert_eq!(read(&d.join("b.txt")), "one\nright\n");
}

#[test]
fn escape_closes_binary_and_folder_comparisons() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("left/a.bin", "\0left"), ("right/a.bin", "\0right")]);
    for paths in [
        [d.join("left/a.bin"), d.join("right/a.bin")],
        [d.join("left"), d.join("right")],
    ] {
        let mut gui = Gui::start("escape_other_views", compare(&paths));
        assert_eq!(gui.app.tabs.len(), 1);
        gui.key(Modifiers::NONE, Key::Escape);
        assert!(gui.app.tabs.is_empty());
        assert!(!gui.closed);
    }
}

#[test]
fn folder_chips_count_each_kind_and_hide_it() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/same.txt", "x\n"),
            ("right/same.txt", "x\n"),
            ("left/changed.txt", "a\n"),
            ("right/changed.txt", "b\n"),
            ("left/gone.txt", "old\n"),
        ],
    );
    let mut gui = Gui::start("folder_chips", compare(&[d.join("left"), d.join("right")]));
    gui.settle();
    let identical = format!("{}  (1)", tr("view.identical"));
    let only_left = format!(
        "{}  (1)",
        trf("stats.only_in", &[("side", tr("side.left").into())])
    );
    assert!(gui.shows(&format!("{}  (3)", tr("view.all"))));
    assert!(gui.shows(&format!("{}  (1)", tr("view.different"))));
    assert!(gui.shows(&only_left));
    assert!(gui.shows("same.txt"));

    gui.click(&identical);
    gui.frames(3);
    assert!(!gui.app.cfg.show_identical);
    assert!(!gui.shows("same.txt"));
    assert!(gui.shows("changed.txt"));

    gui.click(&only_left);
    gui.frames(3);
    assert!(!gui.shows("gone.txt"));

    gui.click(&format!("{}  (3)", tr("view.all")));
    gui.frames(3);
    assert!(gui.shows("same.txt") && gui.shows("gone.txt"));
}

/// The menus of the folder toolbar's chips (compare method, rules, filter) are as wide as what
/// they list needs, not as wide as the window has room for.
#[test]
fn the_folder_toolbars_menus_are_no_wider_than_what_they_list() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            (
                "left/a.txt",
                "a
",
            ),
            (
                "right/a.txt",
                "b
",
            ),
        ],
    );
    let mut gui = Gui::start("folder_menus", compare(&[d.join("left"), d.join("right")]));
    gui.settle();
    for chip in ["label.method", "label.rules", "label.filter"] {
        let at = gui
            .widgets
            .iter()
            .find(|w| w.label.starts_with(tr(chip)))
            .unwrap_or_else(|| panic!("{chip}: no chip"))
            .rect;
        gui.click_at(at.center());
        gui.frames(3);
        let menu = popups(&gui)
            .into_iter()
            .max_by(|a, b| a.width().total_cmp(&b.width()))
            .unwrap_or_else(|| panic!("{chip}: no menu"));
        assert!(menu.width() <= 300.0, "{chip}: {} wide", menu.width());
        gui.key(Modifiers::NONE, Key::Escape);
        gui.frames(2);
    }
}

#[test]
fn scrolling_reaches_a_row_the_list_has_not_drawn() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    for side in ["left", "right"] {
        std::fs::create_dir(d.join(side)).unwrap();
        for i in 0..120 {
            std::fs::write(d.join(side).join(format!("f{i:03}.txt")), "x\n").unwrap();
        }
    }
    let mut gui = Gui::start("folder_scroll", compare(&[d.join("left"), d.join("right")]));
    gui.settle();
    assert!(gui.shows("f000.txt") && !gui.shows("f119.txt"));
    gui.scroll_to("f119.txt");
    assert!(gui.widget("f119.txt").rect.bottom() < SCREEN.y);
}

/// The labels of the menu bar's row: what sits above the tabs.
fn bar_labels(gui: &Gui) -> Vec<String> {
    let tabs_top = gui.widget(tr("menu.file")).rect.bottom();
    gui.widgets
        .iter()
        .filter(|w| w.rect.bottom() <= tabs_top + 1.0 && w.rect.width() > 0.0)
        .map(|w| w.label.clone())
        .collect()
}

#[test]
fn the_menu_bar_does_not_repeat_the_app_name() {
    let mut gui = Gui::start("about_logo", None);
    gui.frames(3);
    let labels = bar_labels(&gui);
    assert!(
        !labels.iter().any(|l| l == "OxideMerge"),
        "the name is the window's title, not a label in the bar: {labels:?}"
    );
    let about = labels.iter().any(|l| l == tr("menu.about"));
    if cfg!(target_os = "macos") {
        // Its title bar is hidden: a compact logo names the app and opens About.
        assert!(about, "{labels:?}");
        let logo = gui.widget(tr("menu.about")).rect;
        assert!(logo.width() <= 24.0, "{logo:?}");
        gui.click_at(logo.center());
        assert!(gui.app.about, "the logo opens About");
        gui.app.about = false;
        gui.frames(2);
    } else {
        // The native title bar names the app, beside its icon.
        assert!(!about, "{labels:?}");
        // File starts the row, lined up with the first tab below it.
        let file = gui.widget(tr("menu.file")).rect;
        assert!(file.left() <= 9.0, "{file:?}");
    }
    // About stays in the Help menu everywhere.
    gui.menu(&[tr("menu.help"), tr("menu.about")]);
    assert!(gui.app.about);
}

#[test]
fn a_screenshot_starts_the_menu_bar_with_the_logo_on_every_system() {
    // A picture leaves out the title bar that names the app on Windows and Linux, so the
    // logo names it there, as macOS's bar always does.
    let dir = tempfile::tempdir().unwrap();
    let mut gui = Gui::start("screenshot_logo", None);
    gui.frames(3);
    let shown = |gui: &Gui| bar_labels(gui).iter().any(|l| l == tr("menu.about"));
    assert_eq!(shown(&gui), cfg!(target_os = "macos"));
    gui.app.screenshot = Some(Screenshot {
        path: dir.path().join("shot.png"),
        width: None,
        steps: Default::default(),
        stepped_at: 0.0,
        started: std::time::Instant::now(),
        frames: 0,
        tried: 0,
        trying_since: 0.0,
        taken: None,
    });
    gui.frames(2);
    assert!(shown(&gui), "{:?}", bar_labels(&gui));
    let logo = gui.widget(tr("menu.about")).rect;
    let file = gui.widget(tr("menu.file")).rect;
    assert!(logo.width() <= 24.0, "{logo:?}");
    assert!(logo.right() < file.left(), "{logo:?} {file:?}");
    // Narrow windows still give its room to the menus.
    gui.screen = crate::ui::theme::MIN_WINDOW;
    gui.frames(4);
    assert!(!shown(&gui), "{:?}", bar_labels(&gui));
    gui.app.screenshot = None;
}

#[test]
fn the_logo_goes_before_any_command_at_the_minimum_width() {
    use crate::ui::commands::Cmd;
    let mut gui = Gui::start("bar_min_width", None);
    gui.screen = crate::ui::theme::MIN_WINDOW;
    gui.frames(4);
    let labels = bar_labels(&gui);
    assert!(!labels.iter().any(|l| l == tr("menu.about")), "{labels:?}");
    // Every menu stays in the window, and the commands' search with them.
    for key in MENUS {
        let r = gui.widget(tr(key)).rect;
        assert!(r.right() <= gui.screen.x, "{key} {r:?}");
    }
    assert!(gui
        .widgets
        .iter()
        .any(|w| w.label.contains(&*Cmd::Palette.tip())));
    // Long German menu titles leave room for one icon at most (none beside macOS's window
    // buttons): the search for commands is the last to go.
    i18n::set_language("de");
    gui.frames(4);
    let labels = bar_labels(&gui);
    let icons = [
        Cmd::Help.tip().to_string(),
        tr("menu.options").trim_end_matches(['.', '…']).to_string(),
        tr("view.dark_mode").to_string(),
    ];
    if labels
        .iter()
        .any(|l| icons.iter().any(|i| l.contains(i.as_str())))
    {
        let search = Cmd::Palette.tip();
        assert!(labels.iter().any(|l| l.contains(&*search)), "{labels:?}");
    }
    for key in MENUS {
        let r = gui.widget(tr(key)).rect;
        assert!(r.right() <= gui.screen.x, "{key} {r:?}");
    }
    i18n::set_language("en");
}

#[test]
fn the_menu_bar_keeps_its_height_with_or_without_the_logo() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "x\n"), ("b.txt", "y\n")]);
    let mut gui = Gui::start("bar_height", compare(&[d.join("a.txt"), d.join("b.txt")]));
    gui.frames(3);
    let tab_top = |gui: &Gui| {
        gui.widgets
            .iter()
            .find(|w| w.label.contains("a.txt ↔ b.txt"))
            .expect("the tab")
            .rect
            .top()
    };
    let wide = tab_top(&gui);
    // Where the logo is shown, a narrow window leaves it out; nothing below moves.
    gui.screen = crate::ui::theme::MIN_WINDOW;
    gui.frames(4);
    assert_eq!(tab_top(&gui), wide);
}

#[test]
fn the_brand_fits_only_beside_every_command() {
    use super::brand_fits;
    assert!(brand_fits(1000.0, 500.0, 200.0));
    assert!(!brand_fits(700.0, 500.0, 200.0));
    // Exactly the logo, the menus and the icons.
    assert!(brand_fits(22.0 + 500.0 + 200.0, 500.0, 200.0));
}

#[test]
fn the_window_title_follows_the_active_comparison() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    for side in ["old", "new"] {
        std::fs::create_dir(d.join(side)).unwrap();
    }
    write(
        d,
        &[
            ("old/main.rs", "one\ntwo\n"),
            ("new/main.rs", "one\n2\n"),
            ("a.txt", "x\n"),
            ("b.txt", "y\n"),
        ],
    );
    let mut gui = Gui::start("window_title", None);
    assert_eq!(gui.app.window_title(), Some("OxideMerge"));
    let same = "old/main.rs ↔ new/main.rs — OxideMerge";
    gui.app
        .try_open(OpenRequest {
            paths: vec![d.join("old/main.rs"), d.join("new/main.rs")],
            ..Default::default()
        })
        .unwrap();
    gui.settle();
    assert_eq!(gui.app.window_title(), Some(same));

    // An edit marks it unsaved.
    gui.key(ALT, Key::ArrowDown);
    gui.key(ALT, Key::ArrowRight);
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some(&*format!("*{same}")));

    // Another tab names its own compare, and switching back the first one again.
    gui.app
        .try_open(OpenRequest {
            paths: vec![d.join("a.txt"), d.join("b.txt")],
            ..Default::default()
        })
        .unwrap();
    gui.settle();
    assert_eq!(gui.app.window_title(), Some("a.txt ↔ b.txt — OxideMerge"));
    gui.key(Modifiers::CTRL, Key::Tab);
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some(&*format!("*{same}")));
    // The tab keeps its own mark for the edit.
    assert!(gui.app.tabs[0].title().contains('*'));

    // Undo cleans it; redo and save, likewise.
    gui.key(CMD, Key::Z);
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some(same));
    gui.key(CMD, Key::Y);
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some(&*format!("*{same}")));
    gui.key(CMD, Key::S);
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some(same));

    // A title is sent only when it changes.
    let sent = gui.titles.len();
    gui.frames(5);
    assert_eq!(gui.titles.len(), sent);
    let mut deduped = gui.titles.clone();
    deduped.dedup();
    assert_eq!(deduped, gui.titles, "no title sent twice in a row");

    // Closing every tab leaves the app's name.
    gui.key(CMD, Key::W);
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some("a.txt ↔ b.txt — OxideMerge"));
    gui.key(CMD, Key::W);
    gui.frames(2);
    assert!(gui.app.tabs.is_empty());
    assert_eq!(gui.app.window_title(), Some("OxideMerge"));
    assert_eq!(gui.titles.last().map(String::as_str), Some("OxideMerge"));
}

#[test]
fn saving_one_of_two_unsaved_panes_keeps_the_mark() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("l.txt", "a\nb\nc\n"), ("r.txt", "a\nB\nc\n")]);
    let mut gui = Gui::start(
        "window_title_two_dirty",
        compare(&[d.join("l.txt"), d.join("r.txt")]),
    );
    text_view_mut(&mut gui).panes[0].doc.modified = true;
    text_view_mut(&mut gui).panes[1].doc.modified = true;
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some("*l.txt ↔ r.txt — OxideMerge"));
    text_view_mut(&mut gui).panes[0].doc.modified = false;
    gui.frames(2);
    assert_eq!(
        gui.app.window_title(),
        Some("*l.txt ↔ r.txt — OxideMerge"),
        "one side is still unsaved"
    );
    text_view_mut(&mut gui).panes[1].doc.modified = false;
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some("l.txt ↔ r.txt — OxideMerge"));
}

#[test]
fn the_window_title_follows_the_language() {
    let mut gui = Gui::start("window_title_language", None);
    let mut v = TextView::new(vec![blank_doc(), blank_doc()], &gui.app.cfg);
    v.rediff();
    gui.app.push_tab(Content::Text(v), Vec::new());
    gui.frames(2);
    assert_eq!(
        gui.app.window_title(),
        Some("Left ↔ Right — OxideMerge"),
        "unnamed sides take their panes' names"
    );
    i18n::set_language("zh-TW");
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some("左側 ↔ 右側 — OxideMerge"));
    i18n::set_language("en");
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some("Left ↔ Right — OxideMerge"));
}

#[test]
fn a_workspace_names_the_window_while_no_compare_is_shown() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "x\n"), ("b.txt", "y\n")]);
    let mut gui = Gui::start(
        "window_title_workspace",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    gui.app.save_workspace("Firmware Review".into(), &gui.ctx);
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some("a.txt ↔ b.txt — OxideMerge"));
    gui.app.showing_start = true;
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some("Firmware Review — OxideMerge"));
    gui.app.showing_start = false;
    gui.key(CMD, Key::W);
    gui.frames(2);
    assert_eq!(gui.app.window_title(), Some("OxideMerge"));
}

#[test]
fn about_displays_the_build_identifier_and_keeps_the_calendar_copyright_year() {
    let mut gui = Gui::start("about_build", None);
    gui.menu(&[tr("menu.help"), tr("menu.about")]);
    let build = env!("OXIDEMERGE_BUILD_ID");
    let date = env!("OXIDEMERGE_BUILD_DATE");
    assert!(gui.shows_text(build));
    assert!(gui.shows_text(date));
    // A clean build of the matching version tag has its date as its id and nothing more (see
    // `build_info::identifier`), and the release workflow runs these tests on such a build.
    // Any other build must show the date *and* the commit it was built from together, not the
    // commit alone.
    if build != date {
        assert!(gui.shows_text(&format!("{date}, {build}")));
    }
    let copyright = trf(
        "about.copyright",
        &[
            ("year", date[..4].to_owned()),
            ("license", env!("CARGO_PKG_LICENSE").to_owned()),
        ],
    );
    assert!(gui.shows_text(&copyright));
}

#[test]
fn a_fetched_folders_path_leaves_the_start_page_once_its_copy_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("a.txt", "local")]);
    remote::fake::install(
        remote::fake::Server::new()
            .dir("/srv/data")
            .file("/srv/data/a.txt", "remote"),
    );
    let mut gui = Gui::start("fetched_path_cleared", None);
    fetch_to_start_page_with_listing(&mut gui, 0, "/srv/data", false);
    let local = dir.path().display().to_string();
    gui.app.start_paths[2] = local.clone();
    gui.frame();
    let fetched = gui.app.start_paths[0].clone();
    assert!(Path::new(&fetched).is_dir());
    gui.click(tr("btn.compare"));
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 1);
    assert_eq!(
        gui.app.start_paths[0], fetched,
        "kept while the tab is open"
    );

    // Closing the tab deletes the copy, and its path with it; the local path stays.
    gui.app.close_tab(0, true);
    gui.frames(3);
    assert!(!Path::new(&fetched).exists());
    assert_eq!(gui.app.start_paths[0], "");
    assert_eq!(gui.app.start_paths[2], local);
    remote::fake::uninstall();
}

#[test]
fn the_mark_of_what_a_path_points_to_is_inside_its_field() {
    let dir = tempfile::tempdir().unwrap();
    let mut gui = Gui::start("path_status_mark", None);
    gui.app.start_paths[0] = dir.path().display().to_string();
    gui.frames(3);
    // The first path field of the start page, and the button after it.
    let field = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::TextInput)
        .expect("a path field")
        .rect;
    let browse = gui
        .widgets
        .iter()
        .find(|w| named(w, tr("btn.browse_file")))
        .expect("the browse button")
        .rect;
    let mark = path_status_rect(field);
    assert!(field.contains_rect(mark), "{mark:?} in {field:?}");
    assert!(
        mark.right() < browse.left(),
        "the mark keeps clear of the button: {mark:?}, {browse:?}"
    );
}

#[test]
fn dialogs_put_their_close_button_at_the_right_edge() {
    let mut gui = Gui::start("dialog_close_buttons", None);
    // How far the close button is from the right edge of the dialog, as each lays it out.
    let gap = |gui: &mut Gui, open: &[&str], id: &str| {
        gui.menu(open);
        gui.frames(3);
        let dialog = gui
            .ctx
            .memory(|m| m.area_rect(egui::Id::unique(id)))
            .expect(id);
        let close = gui.widget(tr("btn.close")).rect;
        let gap = dialog.right() - close.right();
        gui.click(tr("btn.close"));
        gui.frames(3);
        gap
    };
    let about = gap(
        &mut gui,
        &[tr("menu.help"), tr("menu.about")],
        "about_dialog",
    );
    let help = gap(
        &mut gui,
        &[tr("menu.help"), tr("help.title")],
        "help_dialog",
    );
    assert!((0.0..20.0).contains(&about), "about: {about}");
    assert!((help - about).abs() < 0.5, "help {help}, about {about}");
}

/// Notes the controls of `view` that a screen reader would announce without a word. Text,
/// scroll bars, rows (named by their cells), the window itself and the column splitters of
/// tables, which egui_extras leaves unnamed, are not controls here.
fn unnamed_controls(gui: &Gui, view: &str, found: &mut Vec<String>) {
    use accesskit::Role;
    for w in &gui.controls {
        let window = w.rect.width() >= SCREEN.x && w.rect.height() >= SCREEN.y;
        let splitter = w.role == Role::Unknown && w.rect.width() <= 8.0;
        if matches!(
            w.role,
            Role::Label | Role::ScrollBar | Role::GenericContainer
        ) || window
            || splitter
            || !w.rect.is_finite()
        {
            continue;
        }
        if !w.label.chars().any(char::is_alphanumeric) {
            found.push(format!(
                "{view}: {:?} {:?} at {:?} size {:?}",
                w.role,
                w.label,
                w.rect.min,
                w.rect.size()
            ));
        }
    }
}

#[test]
fn every_control_is_named_for_screen_readers() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "one\ntwo\nthree\n"),
            ("base.txt", "one\n2\nthree\n"),
            ("right/a.txt", "one\n2\n3\n"),
            ("left/sub/b.txt", "x\n"),
            ("right/sub/b.txt", "y\n"),
        ],
    );
    for (name, shade) in [("a.png", 10u8), ("b.png", 200)] {
        image::RgbaImage::from_pixel(4, 4, image::Rgba([shade, 0, 0, 255]))
            .save(d.join(name))
            .unwrap();
    }
    std::fs::write(d.join("a.bin"), [0u8, 1, 2, 255]).unwrap();
    std::fs::write(d.join("b.bin"), [0u8, 9, 2, 255]).unwrap();
    let mut found = Vec::new();

    let mut gui = Gui::start("named_controls_start", None);
    unnamed_controls(&gui, "start page", &mut found);
    for (open, id) in [
        (&[tr("menu.help"), tr("menu.about")], "about"),
        (&[tr("menu.help"), tr("help.title")], "help"),
    ] {
        gui.menu(open);
        gui.frames(3);
        unnamed_controls(&gui, id, &mut found);
        gui.click(tr("btn.close"));
        gui.frames(3);
    }
    gui.click(tr("menu.options").trim_end_matches(['.', '…']));
    gui.frames(3);
    unnamed_controls(&gui, "options", &mut found);

    let views: [(&'static str, Vec<PathBuf>); 5] = [
        (
            "named_controls_text",
            vec![d.join("left/a.txt"), d.join("right/a.txt")],
        ),
        (
            "named_controls_merge",
            vec![
                d.join("left/a.txt"),
                d.join("base.txt"),
                d.join("right/a.txt"),
            ],
        ),
        (
            "named_controls_folders",
            vec![d.join("left"), d.join("right")],
        ),
        (
            "named_controls_images",
            vec![d.join("a.png"), d.join("b.png")],
        ),
        (
            "named_controls_binary",
            vec![d.join("a.bin"), d.join("b.bin")],
        ),
    ];
    for (name, paths) in views {
        let mut gui = Gui::start(name, compare(&paths));
        gui.settle();
        unnamed_controls(&gui, name, &mut found);
        if gui.shows(tr("drawer.toggle")) {
            gui.click(tr("drawer.toggle"));
            gui.frames(3);
            unnamed_controls(&gui, &format!("{name} with the side panel"), &mut found);
        }
    }
    assert!(found.is_empty(), "controls without a name: {found:#?}");
}

/// A field's own text or hint does not say what the field is for: each one of *Compare two
/// revisions* has the name of its caption, in every mode of the form.
#[test]
fn the_two_revisions_form_names_its_fields_by_their_captions() {
    use accesskit::Role;
    let mut gui = Gui::start("named_revision_fields", None);
    gui.click(tr("start.task_revisions"));
    let fields = |gui: &Gui| -> Vec<(Role, String)> {
        let fields = [Role::TextInput, Role::ComboBox, Role::SpinButton];
        // In the dialog alone: the start page behind it has fields of its own.
        let top = gui.widget(tr("revisions.mode_two")).rect.bottom();
        let bottom = gui.widget(tr("btn.cancel")).rect.top();
        gui.widgets
            .iter()
            .filter(|w| fields.contains(&w.role) && w.rect.top() > top && w.rect.bottom() < bottom)
            .map(|w| (w.role, w.label.clone()))
            .collect()
    };
    let named = |names: &[(Role, &'static str)]| -> Vec<(Role, String)> {
        names.iter().map(|(r, n)| (*r, tr(n).to_string())).collect()
    };
    let two = named(&[
        (Role::TextInput, "label.path"),
        (Role::ComboBox, "revisions.provider"),
        (Role::TextInput, "revisions.left"),
        (Role::TextInput, "revisions.right"),
    ]);
    assert_eq!(fields(&gui), two);
    gui.click(tr("revisions.mode_merge_base"));
    assert_eq!(fields(&gui), two);
    gui.click(tr("revisions.mode_commit"));
    assert_eq!(
        fields(&gui),
        named(&[
            (Role::TextInput, "label.path"),
            (Role::ComboBox, "revisions.provider"),
            (Role::TextInput, "revisions.commit"),
            (Role::SpinButton, "revisions.parent"),
        ])
    );
}

/// Every frame of every test here fails if a field has no name (see [`unnamed_fields`]). This
/// opens the dialogs and bars that no other test does, and checks that each of their fields goes
/// by its own caption rather than by another's.
#[test]
fn fields_of_the_less_used_dialogs_and_bars_go_by_their_captions() {
    use crate::ui::commands::Cmd;
    use accesskit::Role;
    fn check(gui: &Gui, fields: &[(Role, &str)]) {
        for (role, name) in fields {
            assert!(
                gui.widgets
                    .iter()
                    .any(|w| w.role == *role && w.label == *name),
                "{}: no {role:?} named {name:?}\n{}",
                gui.name,
                gui.describe()
            );
        }
    }
    let right_click = |gui: &mut Gui, pos: Pos2| {
        gui.events.push(Event::PointerMoved(pos));
        gui.frame();
        for pressed in [true, false] {
            gui.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            gui.frame();
        }
        gui.settle();
    };
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "one\ntwo\nthree\n"),
            ("right/a.txt", "one\n2\nthree\n"),
        ],
    );
    for (name, shade) in [("a.png", 10u8), ("b.png", 200)] {
        image::RgbaImage::from_pixel(4, 4, image::Rgba([shade, 0, 0, 255]))
            .save(d.join(name))
            .unwrap();
    }
    std::fs::write(d.join("a.bin"), [0u8, 1, 2, 255]).unwrap();
    std::fs::write(d.join("b.bin"), [0u8, 9, 2, 255]).unwrap();

    // Options: a font's list and size, the snapshots to keep, a rules file and a converter.
    let cfg = Config {
        recovery: true,
        unpackers: vec![Unpacker {
            enabled: false,
            pattern: "*.ext".into(),
            command: "tool ${file}".into(),
        }],
        ..config()
    };
    let mut gui = Gui::with_config("named_fields_options", cfg, None);
    gui.app.open_options(OptTab::General);
    gui.frames(4);
    let sizes = ["opt.ui_font", "opt.code_font"]
        .map(|font| format!("{} \u{2013} {}", tr(font), tr("col.size")));
    check(
        &gui,
        &[
            (Role::ComboBox, tr("opt.ui_font")),
            (Role::TextInput, &sizes[0]),
            (Role::ComboBox, tr("opt.code_font")),
            (Role::TextInput, &sizes[1]),
            (Role::SpinButton, tr("opt.recovery_keep")),
        ],
    );
    gui.click_a(Role::ComboBox, tr("opt.ui_font"));
    gui.frames(3);
    check(&gui, &[(Role::TextInput, tr("folder.search_hint"))]);
    gui.key(Modifiers::NONE, Key::Escape);
    gui.app.open_options(OptTab::Rules);
    gui.frames(4);
    gui.click(tr("rules.new"));
    gui.frames(4);
    check(
        &gui,
        &[
            (Role::TextInput, tr("col.name")),
            (Role::TextInput, tr("filters.desc")),
            (Role::MultilineTextInput, tr("rules.lines")),
            (Role::MultilineTextInput, tr("rules.substitutions")),
            (Role::MultilineTextInput, tr("rules.blocks")),
        ],
    );
    gui.app.open_options(OptTab::Plugins);
    gui.frames(4);
    check(
        &gui,
        &[
            (
                Role::CheckBox,
                &trf("plugins.convert", &[("pattern", "*.ext".into())]),
            ),
            (Role::TextInput, tr("opt.pattern")),
            (Role::TextInput, tr("opt.command")),
        ],
    );

    // Text: the find bar with its replacement, a bookmark's comment, a line being edited, and a
    // rule made from the selection.
    let files = [d.join("left/a.txt"), d.join("right/a.txt")];
    let mut gui = Gui::start("named_fields_text", compare(&files));
    gui.settle();
    gui.app.run(Cmd::Replace, &gui.ctx);
    gui.frames(3);
    let find = tr("label.find").trim_end_matches([':', '\u{ff1a}']);
    check(
        &gui,
        &[
            (Role::TextInput, find),
            (Role::CheckBox, tr("label.match_case")),
            (Role::CheckBox, tr("label.whole_word")),
            (Role::CheckBox, tr("label.regex")),
            (Role::TextInput, tr("label.replace_with")),
        ],
    );
    let text = gui
        .widgets
        .iter()
        .find(|w| w.role == Role::Document)
        .unwrap_or_else(|| panic!("no text\n{}", gui.describe()))
        .rect;
    let second_line = Pos2::new(text.left() + 100.0, text.top() + 30.0);
    right_click(&mut gui, second_line);
    gui.click(tr("cmd.bookmark_comment"));
    gui.frames(3);
    check(
        &gui,
        &[(Role::MultilineTextInput, tr("dlg.bookmark_comment"))],
    );
    gui.click(tr("btn.cancel"));
    gui.frames(3);
    right_click(&mut gui, second_line);
    gui.click(tr("cmd.edit_line"));
    gui.frames(3);
    let line = format!("{} {} 2", tr("side.left"), tr("label.line"));
    check(&gui, &[(Role::TextInput, &line)]);
    for (kind, first, second) in [
        (RuleKind::IgnoreLine, "rules.lines", None),
        (RuleKind::Substitute, "rules.find", Some("rules.replace")),
        (
            RuleKind::IgnoreBlock,
            "rules.block_start",
            Some("rules.block_end"),
        ),
    ] {
        let (a, b) = ("two".to_string(), "2".to_string());
        gui.app.open_rule_dialog(0, RuleDraft { kind, a, b });
        gui.frames(3);
        check(
            &gui,
            &[
                (Role::TextInput, tr(first)),
                (Role::ComboBox, tr("rules.file")),
                (Role::TextInput, tr("rules.new_file")),
            ],
        );
        if let Some(second) = second {
            check(&gui, &[(Role::TextInput, tr(second))]);
        }
    }

    // Folders: the share of changes to list, the filter, a change's location, a file's comment,
    // and where a job writes its plan. The list of all differences has a location dialog too.
    let folders = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("named_fields_folders", compare_folders(&folders));
    gui.settle();
    gui.menu(&[
        tr("menu.view"),
        tr("view.folder_menu"),
        tr("view.columns"),
        tr("folder.stats_options"),
    ]);
    // Without room beside its menu, this one opens over it.
    gui.click(tr("folder.stats_filter"));
    gui.frames(3);
    check(
        &gui,
        &[
            (Role::SpinButton, tr("folder.stats_filter_min")),
            (Role::SpinButton, tr("folder.stats_filter_max")),
        ],
    );
    // Once more than it takes would close the tab.
    while egui::Popup::is_any_open(&gui.ctx) {
        gui.key(Modifiers::NONE, Key::Escape);
        gui.frames(2);
    }
    let chip = gui
        .widgets
        .iter()
        .find(|w| w.label.starts_with(tr("label.filter")))
        .expect("the filter's chip")
        .rect;
    gui.click_at(chip.center());
    gui.frames(3);
    check(&gui, &[(Role::TextInput, tr("label.filter"))]);
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    gui.app.run(Cmd::GotoLine, &gui.ctx);
    gui.frames(3);
    check(&gui, &[(Role::TextInput, tr("dlg.goto_location"))]);
    gui.click(tr("btn.cancel"));
    gui.frames(3);
    let row = gui.widget("a.txt").rect.center();
    right_click(&mut gui, row);
    gui.click(tr("dlg.bookmark_comment"));
    gui.frames(3);
    check(
        &gui,
        &[(Role::MultilineTextInput, tr("dlg.bookmark_comment"))],
    );
    gui.click(tr("btn.cancel"));
    gui.frames(3);
    gui.menu(&[
        tr("menu.file"),
        tr("menu.projects_jobs"),
        tr("menu.save_job"),
    ]);
    gui.click(tr("job.kind_sync_plan"));
    gui.frames(3);
    check(
        &gui,
        &[
            (Role::TextInput, tr("job.name")),
            (Role::TextInput, tr("job.plan")),
        ],
    );
    gui.click(tr("btn.cancel"));
    gui.frames(3);
    gui.app.run(Cmd::AllDiffs, &gui.ctx);
    gui.settle();
    gui.app.run(Cmd::GotoLine, &gui.ctx);
    gui.frames(3);
    check(&gui, &[(Role::TextInput, tr("dlg.goto_location"))]);

    // Images: the opacity of the overlay, and the size of a block when it is not automatic.
    let mut gui = Gui::start(
        "named_fields_images",
        compare(&[d.join("a.png"), d.join("b.png")]),
    );
    gui.settle();
    gui.click(tr("img.overlay"));
    gui.frames(3);
    check(&gui, &[(Role::Slider, tr("img.alpha"))]);
    gui.click(tr("img.advanced"));
    gui.frames(3);
    if !gui.shows(tr("img.block_size")) {
        panic!("no image options\n{}", gui.describe());
    }
    gui.click_a(Role::CheckBox, tr("img.block_auto"));
    gui.frames(3);
    check(
        &gui,
        &[
            (Role::SpinButton, tr("img.threshold")),
            (Role::SpinButton, tr("img.block_size")),
        ],
    );

    // Binary files: the find bar.
    let mut gui = Gui::start(
        "named_fields_binary",
        compare(&[d.join("a.bin"), d.join("b.bin")]),
    );
    gui.settle();
    gui.app.run(Cmd::Find, &gui.ctx);
    gui.frames(3);
    check(&gui, &[(Role::TextInput, tr("label.find_bytes"))]);
}

/// Neither what a field holds, its hint nor its tooltip counts as its name.
#[test]
fn a_field_named_only_by_its_text_hint_or_tooltip_is_reported_as_unnamed() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut text = "typed".to_string();
    let mut number = 3;
    let mut fields = |ui: &mut egui::Ui, name: bool| {
        let caption = ui.label("Caption").id;
        let named = |r: egui::Response| if name { r.labelled_by(caption) } else { r };
        named(ui.add(egui::TextEdit::singleline(&mut text)));
        let mut empty = String::new();
        named(ui.add(egui::TextEdit::singleline(&mut empty).hint_text("a hint")));
        named(ui.add(egui::DragValue::new(&mut number))).on_hover_text("a tooltip");
        let list = egui::ComboBox::from_id_salt("list").selected_text("chosen");
        named(list.show_ui(ui, |_| {}).response);
        let mut on = false;
        named(ui.checkbox(&mut on, ""));
        let own = ui.add(egui::TextEdit::multiline(&mut empty));
        if name {
            own.accessible_name("Its own name");
        }
    };
    let mut unnamed = |name: bool| {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| fields(ui, name));
        out.textures_delta.clear();
        unnamed_fields(&out.platform_output.accesskit_update.unwrap()).len()
    };
    assert_eq!(unnamed(false), 6);
    assert_eq!(unnamed(true), 0);
}

/// A tree is one stop in the Tab order, as a tree widget should be: the keyboard reaches it
/// without a click, the row it is on is what a screen reader reads, the arrow keys move from
/// there, and Tab leaves the tree rather than walking through every row.
#[test]
fn the_xml_tree_takes_the_keyboard_with_tab_alone_and_moves_with_the_arrow_keys() {
    let dir = tempfile::tempdir().unwrap();
    let a = "<catalog>
  <book id=\"1\">
    <title>Rust</title>
  </book>
  <book id=\"2\" year=\"2020\"/>
</catalog>
";
    let b = "<catalog>
  <book id=\"0\"/>
  <book id=\"1\">
    <title>Rust</title>
  </book>
  <book id=\"2\" year=\"2021\"/>
</catalog>
";
    write(dir.path(), &[("a.xml", a), ("b.xml", b)]);
    let mut gui = Gui::start(
        "xml_tree_keyboard",
        compare(&[dir.path().join("a.xml"), dir.path().join("b.xml")]),
    );
    gui.click(tr("view.mode_tree"));
    gui.wait_until("the tree rows", |gui| {
        gui.widgets
            .iter()
            .filter(|w| w.role == accesskit::Role::ListItem)
            .count()
            > 2
    });
    assert!(
        gui.text_view().tree.view.selected.is_none(),
        "a row was selected before the keyboard or the mouse picked one"
    );

    let tree = gui.tab_to("the tree", |w| w.role == accesskit::Role::Tree);
    assert_eq!(tree.label, tr("view.mode_tree"), "the tree is not named");

    // The arrow keys move through the rows from there, with no click first, and what the
    // keyboard is on is named after the row, which is what a screen reader reads out.
    gui.key(Modifiers::NONE, Key::ArrowDown);
    let first = gui
        .focus
        .as_ref()
        .expect("nothing has the keyboard")
        .clone();
    assert_eq!(first.role, accesskit::Role::Tree, "{:?}", first.label);
    assert!(
        gui.text_view().tree.view.selected.is_some(),
        "the arrow keys did not reach the rows"
    );
    // What it says is the state of the row and then both of its sides.
    let (status, sides) = first
        .label
        .split_once(": ")
        .unwrap_or_else(|| panic!("{:?} does not say what the row is", first.label));
    assert!(
        status.chars().any(char::is_alphanumeric),
        "{:?}",
        first.label
    );
    assert!(sides.contains(" | "), "{:?} is not both sides", first.label);

    gui.key(Modifiers::NONE, Key::ArrowDown);
    let next = gui
        .focus
        .as_ref()
        .expect("nothing has the keyboard")
        .clone();
    assert_ne!(
        next.label, first.label,
        "the keyboard stayed on the same row"
    );

    // Every row is still there to be read, one by one, even though only the tree is a stop.
    assert!(
        gui.widgets
            .iter()
            .filter(|w| w.role == accesskit::Role::ListItem)
            .count()
            > 2
    );

    // One stop: Tab leaves the tree instead of stepping from row to row.
    gui.tab(false);
    assert!(
        gui.focus
            .as_ref()
            .is_none_or(|f| f.role != accesskit::Role::Tree),
        "Tab stayed in the tree: {:?}",
        gui.focus.as_ref().map(|f| f.label.clone())
    );
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// Difference navigation without the mouse: the file list takes the arrow keys as it is, the
/// Previous and Next buttons can be reached with Tab and run with the space bar, and the count
/// of files and differences follows along for anyone reading the window out.
#[test]
fn differences_are_walked_with_the_keyboard_alone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            (
                "left/a.txt",
                "1
x
3
4
5
6
7
8
y
10
",
            ),
            (
                "right/a.txt",
                "1
X
3
4
5
6
7
8
Y
10
",
            ),
            (
                "left/b.txt",
                "same
",
            ),
            (
                "right/b.txt",
                "same
",
            ),
            (
                "left/c.txt",
                "one
",
            ),
            (
                "right/c.txt",
                "two
",
            ),
        ],
    );
    let cfg = Config {
        folder_file_pane: true,
        ..config()
    };
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("keyboard_only_nav", cfg, compare_folders(&roots));
    gui.settle();

    // The list takes the arrow keys without being clicked into first.
    gui.key(Modifiers::NONE, Key::Home);
    gui.settle();
    gui.wait_until("the first file", |gui| {
        gui.shows_text(&format!(
            "{} · {}",
            trf("nav.file_of", &[("n", "1".into()), ("total", "2".into())]),
            trf("nav.diff_of", &[("n", "1".into()), ("total", "2".into())])
        ))
    });

    // Alt+Down steps through the differences and on to the next changed file.
    gui.key(ALT, Key::ArrowDown);
    gui.frames(3);
    assert!(gui.shows_text(&trf(
        "nav.diff_of",
        &[("n", "2".into()), ("total", "2".into())]
    )));

    // The buttons are reachable with Tab and run with the space bar.
    let next = gui.tab_to(&format!("the {} button", tr("cmd.next_diff")), |w| {
        w.role == accesskit::Role::Button && named(w, tr("cmd.next_diff"))
    });
    assert!(next.enabled, "{:?} is disabled", next.label);
    gui.key(Modifiers::NONE, Key::Space);
    gui.frames(3);
    assert!(
        gui.shows_text(&trf(
            "nav.file_of",
            &[("n", "2".into()), ("total", "2".into())]
        )),
        "the space bar did not step on to the next file"
    );
    let previous = gui.tab_to(&format!("the {} button", tr("cmd.prev_diff")), |w| {
        w.role == accesskit::Role::Button && named(w, tr("cmd.prev_diff"))
    });
    assert!(previous.enabled);
    gui.key(Modifiers::NONE, Key::Enter);
    gui.frames(3);
    assert!(
        gui.shows_text(&trf(
            "nav.file_of",
            &[("n", "1".into()), ("total", "2".into())]
        )),
        "Enter did not step back"
    );
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// Every primary comparison mode opens with a finished outcome (portable R1 smoke; also covered
/// by `scripts/gui-smoke.sh` for a real window). Settings and XML Tree are exercised here too.
#[test]
fn primary_comparison_modes_open_with_a_clear_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "one\ntwo\nthree\n"),
            ("b.txt", "one\n2\nthree\n"),
            ("left.txt", "a\nleft\nc\n"),
            ("base.txt", "a\nb\nc\n"),
            ("right.txt", "a\nright\nc\n"),
            ("left/same.txt", "same\n"),
            ("right/same.txt", "same\n"),
            ("left/changed.txt", "left\n"),
            ("right/changed.txt", "right\n"),
            ("a.csv", "id,name\n1,one\n2,two\n"),
            ("b.csv", "id,name\n1,one\n2,TWO\n"),
            ("a.xml", "<catalog><book id=\"1\"/></catalog>\n"),
            ("b.xml", "<catalog><book id=\"2\"/></catalog>\n"),
        ],
    );
    std::fs::write(d.join("a.bin"), [0_u8; 64]).unwrap();
    std::fs::write(d.join("b.bin"), [1_u8; 64]).unwrap();
    // Tiny distinct PNGs so image compare needs no samples/ checkout.
    image::RgbaImage::from_pixel(1, 1, image::Rgba([10, 20, 30, 255]))
        .save(d.join("a.png"))
        .unwrap();
    image::RgbaImage::from_pixel(1, 1, image::Rgba([40, 50, 60, 255]))
        .save(d.join("b.png"))
        .unwrap();

    let cases: [(&'static str, Option<OpenRequest>, Outcome); 8] = [
        (
            "text",
            compare(&[d.join("a.txt"), d.join("b.txt")]),
            Outcome::Different,
        ),
        (
            "three-way",
            compare(&[d.join("left.txt"), d.join("base.txt"), d.join("right.txt")]),
            Outcome::Different,
        ),
        (
            "folder",
            compare(&[d.join("left"), d.join("right")]),
            Outcome::Different,
        ),
        (
            "table",
            compare(&[d.join("a.csv"), d.join("b.csv")]),
            Outcome::Different,
        ),
        (
            "binary",
            compare(&[d.join("a.bin"), d.join("b.bin")]),
            Outcome::Different,
        ),
        (
            "xml-text",
            compare(&[d.join("a.xml"), d.join("b.xml")]),
            Outcome::Different,
        ),
        (
            "image",
            compare(&[d.join("a.png"), d.join("b.png")]),
            Outcome::Different,
        ),
        (
            "identical",
            compare(&[d.join("a.txt"), d.join("a.txt")]),
            Outcome::Identical,
        ),
    ];
    for (name, open, want) in cases {
        let mut gui = Gui::start(name, open);
        gui.settle();
        assert_eq!(gui.app.tabs.len(), 1, "{name}: tab count");
        assert_eq!(
            gui.app.tabs[0].content.outcome(),
            Some(want),
            "{name}: {}",
            gui.app.tabs[0].status_line()
        );
        assert!(gui.errors().is_empty(), "{name}: {:?}", gui.errors());
    }

    // XML Tree view: same files, switch mode, still different and no errors.
    let mut gui = Gui::start("xml-tree", compare(&[d.join("a.xml"), d.join("b.xml")]));
    gui.settle();
    gui.app.run(
        Cmd::ShowView(crate::ui::text_view::ViewMode::Tree),
        &gui.ctx,
    );
    gui.settle();
    assert_eq!(
        gui.app.tabs[0].content.outcome(),
        Some(Outcome::Different),
        "xml-tree: {}",
        gui.app.tabs[0].status_line()
    );
    assert!(gui.errors().is_empty(), "xml-tree: {:?}", gui.errors());

    // Settings: Options opens and closes without a compare.
    let mut gui = Gui::start("settings", None);
    gui.settle();
    assert!(gui.app.tabs.is_empty());
    gui.app.run(Cmd::Options, &gui.ctx);
    gui.frames(2);
    assert!(gui.app.options_dlg.is_some(), "Options did not open");
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert!(gui.app.options_dlg.is_none(), "Options did not close");
    assert!(gui.errors().is_empty(), "settings: {:?}", gui.errors());
}

/// Notes controls of `view` that reach past the window's edges or lie over one another.
fn crowded_controls(gui: &Gui, view: &str, found: &mut Vec<String>) {
    crowded_among(gui.controls.iter(), gui.screen.x, view, found);
}

/// [`crowded_controls`] for some of the controls, in a window `width` wide.
fn crowded_among<'a>(
    controls: impl Iterator<Item = &'a Widget>,
    width: f32,
    view: &str,
    found: &mut Vec<String>,
) {
    use accesskit::Role;
    let controls: Vec<&Widget> = controls
        .filter(|w| {
            w.rect.is_finite()
                && w.rect.area() > 0.0
                && !matches!(
                    w.role,
                    Role::Label
                        | Role::ScrollBar
                        | Role::GenericContainer
                        | Role::Document
                        | Role::Image
                        | Role::TitleBar
                        | Role::Unknown
                )
        })
        .collect();
    for w in &controls {
        if w.rect.left() < -1.0 || w.rect.right() > width + 1.0 {
            found.push(format!(
                "{view}: {:?} {:?} is cut off at {:?}",
                w.role, w.label, w.rect
            ));
        }
    }
    for (i, a) in controls.iter().enumerate() {
        for b in &controls[i + 1..] {
            let both = a.rect.intersect(b.rect);
            if both.width() > 2.0 && both.height() > 2.0 {
                found.push(format!(
                    "{view}: {:?} at {:?} lies over {:?} at {:?}",
                    a.label, a.rect, b.label, b.rect
                ));
            }
        }
    }
}

#[test]
fn controls_fit_scaled_and_narrow_windows() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "one\ntwo\nthree\n"),
            ("base.txt", "one\n2\nthree\n"),
            ("right/a.txt", "one\n2\n3\n"),
            ("left/sub/b.txt", "x\n"),
            ("right/sub/b.txt", "y\n"),
            ("a.csv", "id,name\n1,one\n2,two\n"),
            ("b.csv", "id,name\n1,one\n2,TWO\n"),
        ],
    );
    std::fs::write(d.join("a.bin"), [0_u8; 64]).unwrap();
    std::fs::write(d.join("b.bin"), [1_u8; 64]).unwrap();
    let views: [(&'static str, Option<OpenRequest>); 6] = [
        ("fit_start", None),
        (
            "fit_text",
            compare(&[d.join("left/a.txt"), d.join("right/a.txt")]),
        ),
        (
            "fit_merge",
            compare(&[
                d.join("left/a.txt"),
                d.join("base.txt"),
                d.join("right/a.txt"),
            ]),
        ),
        ("fit_folders", compare(&[d.join("left"), d.join("right")])),
        ("fit_binary", compare(&[d.join("a.bin"), d.join("b.bin")])),
        ("fit_table", compare(&[d.join("a.csv"), d.join("b.csv")])),
    ];
    // Window sizes in points with their scale: the default window at 100%, 125%, 150% and
    // 200%, a smaller one at 150%, and the smallest window the app allows.
    let sizes = [
        (egui::vec2(1280.0, 820.0), 1.0),
        (egui::vec2(1280.0, 820.0), 1.25),
        (egui::vec2(1280.0, 820.0), 1.5),
        (egui::vec2(1280.0, 820.0), 2.0),
        (egui::vec2(960.0, 640.0), 1.5),
        (egui::vec2(640.0, 400.0), 2.0),
    ];
    let mut found = Vec::new();
    for (name, open) in views {
        let mut gui = Gui::start(name, open);
        for (size, scale) in sizes {
            gui.screen = size;
            gui.ctx.set_pixels_per_point(scale);
            gui.frames(4);
            let view = format!("{name} {}x{} at {}%", size.x, size.y, scale * 100.0);
            crowded_controls(&gui, &view, &mut found);
            // Tools that don't fit go in a toolbar's More menu rather than on another row.
            widgets::WRAPPED_TOOLBARS.with_borrow_mut(|w| w.clear());
            gui.frames(1);
            widgets::WRAPPED_TOOLBARS.with_borrow(|w| {
                found.extend(w.iter().map(|r| {
                    let inside: Vec<String> = gui
                        .widgets
                        .iter()
                        .filter(|c| r.contains_rect(c.rect) && c.role != accesskit::Role::TextRun)
                        .map(|c| format!("{:?} {:?} {:?}", c.role, c.label, c.rect))
                        .collect();
                    format!("{view}: a toolbar wraps at {r:?}: {inside:#?}")
                }))
            });
        }
    }
    assert!(found.is_empty(), "crowded controls: {found:#?}");
}

/// The views' controls fit in every language too, with the largest default font: in the
/// default window, a smaller one and the smallest the app allows, nothing is cut off at the
/// window's edges, lies over another control or wraps a toolbar onto a second row.
#[test]
fn controls_fit_narrow_windows_in_every_language() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "one\ntwo\nthree\n"),
            ("base.txt", "one\n2\nthree\n"),
            ("right/a.txt", "one\n2\n3\n"),
            ("left/sub/b.txt", "x\n"),
            ("right/sub/b.txt", "y\n"),
            ("a.csv", "id,name\n1,one\n2,two\n"),
            ("b.csv", "id,name\n1,one\n2,TWO\n"),
            ("a.xml", "<r><a>1</a></r>\n"),
            ("b.xml", "<r><a>2</a></r>\n"),
        ],
    );
    std::fs::write(d.join("a.bin"), [0_u8; 64]).unwrap();
    std::fs::write(d.join("b.bin"), [1_u8; 64]).unwrap();
    let views = || -> [(&'static str, Option<OpenRequest>); 7] {
        [
            ("fit_lang_start", None),
            (
                "fit_lang_text",
                compare(&[d.join("left/a.txt"), d.join("right/a.txt")]),
            ),
            (
                "fit_lang_merge",
                compare(&[
                    d.join("left/a.txt"),
                    d.join("base.txt"),
                    d.join("right/a.txt"),
                ]),
            ),
            (
                "fit_lang_folders",
                compare(&[d.join("left"), d.join("right")]),
            ),
            (
                "fit_lang_binary",
                compare(&[d.join("a.bin"), d.join("b.bin")]),
            ),
            (
                "fit_lang_table",
                compare(&[d.join("a.csv"), d.join("b.csv")]),
            ),
            ("fit_lang_xml", compare(&[d.join("a.xml"), d.join("b.xml")])),
        ]
    };
    let sizes = [
        egui::vec2(1280.0, 820.0),
        egui::vec2(960.0, 640.0),
        egui::vec2(640.0, 400.0),
    ];
    let mut found = Vec::new();
    for lang in i18n::languages().iter().map(|l| l.code.clone()) {
        for (name, open) in views() {
            let mut gui = Gui::with_config(name, largest_default_config(&lang), open);
            gui.settle();
            if name == "fit_lang_merge" {
                // An unsaved result, whose header says so too: the most it holds.
                text_view_mut(&mut gui).panes[1].doc.modified = true;
                gui.frames(2);
            }
            for size in sizes {
                gui.screen = size;
                gui.frames(4);
                let view = format!("{lang} {name} {}x{}", size.x, size.y);
                crowded_controls(&gui, &view, &mut found);
                crowded_labels(&gui, &view, &mut found);
                widgets::WRAPPED_TOOLBARS.with_borrow_mut(|w| w.clear());
                gui.frames(1);
                widgets::WRAPPED_TOOLBARS.with_borrow(|w| {
                    found.extend(
                        w.iter()
                            .map(|r| format!("{view}: a toolbar wraps at {r:?}")),
                    )
                });
            }
        }
    }
    assert!(found.is_empty(), "crowded controls: {found:#?}");
}

/// The labels that lie over each other.
fn crowded_labels(gui: &Gui, view: &str, found: &mut Vec<String>) {
    // Accessibility bounds include portions of a scrolled label that are clipped. Use the clip
    // of the painted text when checking for visible overlaps.
    let labels: Vec<_> = gui
        .widgets
        .iter()
        .filter(|w| w.role == accesskit::Role::Label)
        .filter_map(|w| {
            let visible = gui.shapes.iter().find_map(|shape| {
                let egui::Shape::Text(text) = &shape.shape else {
                    return None;
                };
                (text.galley.text() == w.label && w.rect.expand(1.0).contains(text.pos))
                    .then(|| w.rect.intersect(shape.clip_rect))
            })?;
            visible.is_positive().then_some((&w.label, visible))
        })
        .collect();
    for (i, (a, ra)) in labels.iter().enumerate() {
        for (b, rb) in &labels[i + 1..] {
            let both = ra.intersect(*rb);
            let nested = ra.contains_rect(*rb) || rb.contains_rect(*ra);
            if !nested && both.width() > 2.0 && both.height() > 2.0 {
                found.push(format!(
                    "{view}: label {a:?} at {ra:?} lies over {b:?} at {rb:?}"
                ));
            }
        }
    }
}

/// The side panel is no wider than leaves the comparison its room, what stands in the narrower
/// panes beside it does not run into each other, and the panel's own rows, long as their paths
/// are, stay within it. In every language, for the panel `tab` of the comparison of `paths`,
/// where a click on `button` ends in `ready`.
fn side_panel_leaves_room(
    name: &'static str,
    paths: &[&str],
    tab: &'static str,
    button: &'static str,
    ready: &'static str,
) {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let long = "a folder of notes/that is nested/deeper-than-a-panel-is-wide/chapter_and_verse";
    let moved: String = (0..10).map(|i| format!("key{i} = {i}\n")).collect();
    let used = |n: i32| format!("export const x = {n};\n");
    for (side, line, n) in [("left", "x\n", 1), ("base", "y\n", 2), ("right", "z\n", 2)] {
        let name = |rest: &str| format!("{side}/{long}{rest}");
        let old = name(if n == 1 { "_old.cfg" } else { "_new.cfg" });
        write(
            d,
            &[
                (name(".txt").as_str(), line),
                (old.as_str(), moved.as_str()),
                (name("_util.ts").as_str(), used(n).as_str()),
                (
                    name("_app.ts").as_str(),
                    "import { x } from \"./chapter_and_verse_util\";\n",
                ),
            ],
        );
    }
    write(
        d,
        &[
            ("left.txt", "one\ntwo\nthree\nfour\n"),
            ("base.txt", "one\n2\nthree\nfour\n"),
            ("right.txt", "one\n2\nthree\n4\n"),
        ],
    );
    let paths: Vec<_> = paths.iter().map(|path| d.join(path)).collect();
    let mut found = Vec::new();
    for lang in i18n::languages().iter().map(|l| l.code.clone()) {
        let mut gui = Gui::with_config(name, largest_default_config(&lang), compare(&paths));
        gui.settle();
        gui.click(tr("drawer.toggle"));
        gui.click(tr(tab));
        gui.click(tr(button));
        gui.wait_until(ready, |gui| gui.shows_text(tr(ready)));
        for width in [1280.0, 1067.0, 960.0, 800.0] {
            gui.screen = egui::vec2(width, 1400.0);
            gui.frames(4);
            let view = format!("{lang} {name} {width}");
            let ready = gui.widget(tr(button)).rect;
            let edge = ready.left() - f32::from(theme::space::LG);
            // What is typed in a field scrolls within it.
            let shown = |w: &&Widget| w.rect.left() >= edge && w.role != accesskit::Role::TextRun;
            for w in gui.widgets.iter().filter(shown) {
                if w.rect.is_finite() && w.rect.right() > width + 1.0 {
                    found.push(format!("{view}: {:?} is cut off at {:?}", w.label, w.rect));
                }
            }
            // Only beside the comparison has it an edge to drag.
            let dragged =
                |w: &Widget| w.label == "Resize panel" && (w.rect.center().x - edge).abs() < 8.0;
            if gui.widgets.iter().any(dragged) {
                if edge < crate::ui::tabs::MIN_COMPARE_WIDTH {
                    found.push(format!(
                        "{view}: the comparison has {edge} beside the panel"
                    ));
                }
                crowded_controls(&gui, &view, &mut found);
                crowded_labels(&gui, &view, &mut found);
                continue;
            }
            // Without that room it lies over the comparison, but not over the button that closes
            // it; what the comparison has below it is told too.
            let title = gui.widget(tr(tab)).rect;
            let toggle = gui.widget(tr("drawer.toggle")).rect;
            if title.top() < toggle.bottom() || width == 1280.0 {
                found.push(format!("{view}: the panel lies at {title:?}"));
            }
            let inside = |w: &&Widget| w.rect.left() >= edge && w.rect.top() >= ready.top();
            crowded_among(gui.controls.iter().filter(inside), width, &view, &mut found);
        }
    }
    i18n::set_language("en");
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_verification_panel_leaves_a_text_merge_its_room_in_every_language() {
    side_panel_leaves_room(
        "room_merge",
        &["left.txt", "base.txt", "right.txt"],
        "analysis.merge_verification",
        "analysis.preview_merge",
        "analysis.planned_changes",
    );
}

#[test]
fn the_verification_panel_leaves_a_folder_merge_its_room_in_every_language() {
    side_panel_leaves_room(
        "room_folder_merge",
        &["left", "base", "right"],
        "analysis.merge_verification",
        "analysis.preview_merge",
        "analysis.not_run",
    );
}

/// With a font that makes the panel's tabs wider than the panel is otherwise allowed to be, it is
/// as wide as they are: what is in it stays beside the edge that is dragged, and in the window.
#[test]
fn the_side_panel_is_as_wide_as_its_tabs_with_a_wide_font() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let files = ["left", "base", "right"].map(|side| format!("{side}/a.txt"));
    write(d, &files.each_ref().map(|file| (file.as_str(), "x\n")));
    let sides = ["left", "base", "right"].map(|side| d.join(side));
    let mut cfg = largest_default_config("es");
    cfg.ui_font.size *= 1.5;
    let mut gui = Gui::with_config("wide_tabs", cfg, compare(&sides));
    // Wide enough for the panel beside the comparison, and then only over it.
    gui.screen = egui::vec2(1800.0, 1000.0);
    gui.settle();
    gui.click(tr("drawer.toggle"));
    let tabs = [
        "workspace.title",
        "analysis.merge_verification",
        "baseline.title",
    ]
    .map(tr);
    gui.click(tabs[1]);
    gui.frames(4);
    let across = |gui: &Gui| tabs.map(|tab| gui.widget(tab).rect);
    let [first, _, last] = across(&gui);
    let wide = last.right() - first.left();
    assert!(wide > widgets::DRAWER_MAX, "the tabs take {wide}");
    let edge = gui.widget("Resize panel").rect;
    assert!(edge.right() < first.left(), "{edge:?} is on {first:?}");
    assert!(last.right() < 1800.0, "{last:?} is cut off");

    gui.screen.x = 1280.0;
    gui.frames(4);
    let [first, _, last] = across(&gui);
    assert!(
        first.left() > 0.0 && last.right() < 1280.0,
        "{first:?} {last:?}"
    );
    i18n::set_language("en");
}

#[test]
fn the_baselines_panel_leaves_the_folder_list_its_room_in_every_language() {
    side_panel_leaves_room(
        "room_folders",
        &["left", "right"],
        "baseline.title",
        "baseline.compare",
        "baseline.captured",
    );
}

/// What a screen reader is told without being asked: the status bar is a polite live region,
/// so moving to another difference, or the conflicts left in a merge, are read out; an error
/// is an assertive one, read out at once.
#[test]
fn changes_and_errors_are_read_out_by_screen_readers() {
    use crate::ui::commands::Cmd;
    use accesskit::Live;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "one\ntwo\nthree\nfour\nfive\nsix\nseven\n"),
            ("b.txt", "one\n2\nthree\nfour\nfive\n6\nseven\n"),
            ("base.txt", "a\nb\nc\n"),
            ("left.txt", "a\nleft\nc\n"),
            ("right.txt", "a\nright\nc\n"),
        ],
    );
    let live = |gui: &Gui, kind: Live| -> Vec<String> {
        gui.widgets
            .iter()
            .filter(|w| w.live == Some(kind))
            .map(|w| w.label.clone())
            .collect()
    };
    let mut gui = Gui::start("live_regions", compare(&[d.join("a.txt"), d.join("b.txt")]));
    gui.settle();
    let before = live(&gui, Live::Polite);
    assert!(
        !before.is_empty(),
        "the status bar is a live region\n{}",
        gui.describe()
    );
    press(&mut gui, Cmd::NextDiff);
    press(&mut gui, Cmd::NextDiff);
    gui.frames(2);
    let after = live(&gui, Live::Polite);
    assert_ne!(
        after, before,
        "moving to a difference changes what is read out"
    );
    let second = trf("msg.diff_of", &[("n", "2".into()), ("total", "2".into())]);
    assert!(after.contains(&second), "{after:?}");

    gui.app.error("Could not save b.txt");
    gui.frames(2);
    assert!(
        live(&gui, Live::Assertive)
            .iter()
            .any(|t| t.contains("Could not save b.txt")),
        "an error is read out at once: {:?}",
        live(&gui, Live::Assertive)
    );
    assert!(
        !live(&gui, Live::Polite)
            .iter()
            .any(|t| t.contains("Could not save")),
        "and only once"
    );

    let mut merge = Gui::start(
        "live_regions_merge",
        compare(&[d.join("left.txt"), d.join("base.txt"), d.join("right.txt")]),
    );
    merge.settle();
    let said = live(&merge, Live::Polite);
    let conflicts = trf("merge.conflicts_left_one", &[("n", "1".into())]);
    assert!(
        said.contains(&conflicts),
        "the conflicts left are read out: {said:?}"
    );
}

/// Check boxes tell a screen reader whether they are on, and the state follows a click.
#[test]
fn check_boxes_report_their_state() {
    let mut gui = Gui::start("check_box_states", None);
    gui.click(tr("menu.options").trim_end_matches(['.', '…']));
    gui.frames(3);
    let boxes: Vec<Widget> = gui
        .controls
        .iter()
        .filter(|w| w.role == accesskit::Role::CheckBox)
        .cloned()
        .collect();
    assert!(boxes.len() > 5, "{}", gui.describe());
    let unknown: Vec<&String> = boxes
        .iter()
        .filter(|w| w.toggled.is_none())
        .map(|w| &w.label)
        .collect();
    assert!(
        unknown.is_empty(),
        "check boxes without a state: {unknown:?}"
    );
    // The accessibility tree lists them in no set order, and those low in the dialog may be
    // scrolled out of sight: scroll the options' column until one is above the buttons' row,
    // then click the top one in sight. Start-page task tiles also report as check boxes and
    // sit further left; pick the densest column so the click lands in Options.
    let column = {
        let lefts: Vec<f32> = boxes.iter().map(|w| w.rect.left()).collect();
        lefts
            .iter()
            .copied()
            .max_by(|&a, &b| {
                let count = |x: f32| lefts.iter().filter(|&&l| (l - x).abs() < 0.5).count();
                count(a).cmp(&count(b)).then(b.total_cmp(&a)) // denser first; on a tie prefer the right-hand pane
            })
            .expect("check boxes")
    };
    let footer = gui.widget(tr("btn.ok")).rect.top();
    let same_column = |w: &Widget| (w.rect.left() - column).abs() < 0.5;
    let in_sight = |gui: &Gui| {
        gui.controls
            .iter()
            .filter(|w| {
                w.role == accesskit::Role::CheckBox
                    && same_column(w)
                    && w.rect.top() > 0.0
                    && w.rect.bottom() < footer
            })
            .min_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
            .cloned()
    };
    let mut first = in_sight(&gui);
    for _ in 0..6 {
        if first.is_some() {
            break;
        }
        gui.events.push(Event::PointerMoved(egui::pos2(
            column + 40.0,
            footer - 60.0,
        )));
        gui.events.push(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -80.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: Modifiers::NONE,
        });
        gui.frames(12);
        first = in_sight(&gui);
    }
    let first = first.unwrap_or_else(|| panic!("no check box in sight: {}", gui.describe()));
    gui.click_at(first.rect.center());
    gui.frames(2);
    let now = gui
        .controls
        .iter()
        .find(|w| w.role == accesskit::Role::CheckBox && w.label == first.label)
        .unwrap();
    assert_ne!(
        now.toggled, first.toggled,
        "{} did not change state",
        first.label
    );
}

/// Each accessibility look (high contrast, reduced motion, compact rows),
/// alone, with large text on a short window: no control is crowded or cut off. Reduced motion
/// also turns animation off.
#[test]
fn accessibility_looks_fit_large_text_and_short_windows() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[("a.txt", "one\ntwo\nthree\n"), ("b.txt", "one\n2\nthree\n")],
    );
    type Look = (&'static str, fn(&mut Config));
    let looks: [Look; 3] = [
        ("high contrast", |c| c.high_contrast = true),
        ("reduced motion", |c| c.reduce_motion = true),
        ("compact", |c| c.compact_density = true),
    ];
    let mut found = Vec::new();
    for (look, set) in looks {
        let mut cfg = config();
        set(&mut cfg);
        let mut gui = Gui::with_config(
            "accessibility_looks",
            cfg,
            compare(&[d.join("a.txt"), d.join("b.txt")]),
        );
        gui.settle();
        if look == "reduced motion" {
            let style = gui.ctx.global_style();
            assert_eq!(style.animation_time, 0.0, "no animation");
        }
        for (size, scale) in [
            (egui::vec2(1024.0, 560.0), 1.5),
            (egui::vec2(800.0, 480.0), 2.0),
        ] {
            gui.screen = size;
            gui.ctx.set_pixels_per_point(scale);
            gui.frames(4);
            crowded_controls(
                &gui,
                &format!("{look}, {}x{} at {}%", size.x, size.y, scale * 100.0),
                &mut found,
            );
        }
    }
    assert!(found.is_empty(), "crowded controls: {found:#?}");
}

#[test]
fn comparison_controls_fit_with_large_fonts() {
    let dir = tempfile::tempdir().unwrap();
    let text_paths = [dir.path().join("a.txt"), dir.path().join("b.txt")];
    std::fs::write(&text_paths[0], "first\nsecond\n").unwrap();
    std::fs::write(&text_paths[1], "first\nchanged\n").unwrap();
    let binary_paths = [dir.path().join("a.bin"), dir.path().join("b.bin")];
    std::fs::write(&binary_paths[0], [0_u8; 32]).unwrap();
    std::fs::write(&binary_paths[1], [1_u8; 32]).unwrap();
    let mut found = Vec::new();
    for (name, paths) in [("text", &text_paths), ("binary", &binary_paths)] {
        let mut cfg = config();
        cfg.ui_font.size = *crate::config::FontChoice::UI_SIZES.end();
        cfg.code_font.size = 20.0;
        let mut gui = Gui::with_config("large_fonts_layout", cfg, compare(paths));
        for size in [egui::vec2(1280.0, 820.0), egui::vec2(800.0, 480.0)] {
            gui.screen = size;
            gui.frames(4);
            crowded_controls(&gui, &format!("{name} {size:?}"), &mut found);
        }
    }
    assert!(found.is_empty(), "crowded controls: {found:#?}");
}

#[test]
fn binary_large_font_scrolls_to_and_selects_text_column() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().join("a.bin"), dir.path().join("b.bin")];
    std::fs::write(&paths[0], [0_u8; 32]).unwrap();
    std::fs::write(&paths[1], [1_u8; 32]).unwrap();
    let mut cfg = config();
    cfg.code_font.size = 20.0;
    let mut gui = Gui::with_config("binary_large_font_scroll", cfg, compare(&paths));
    let body = gui.widget(tr("help.binary_compare")).rect;
    // The shared horizontal bar sits immediately beneath the comparison body.
    gui.click_at(Pos2::new(body.right() - 2.0, body.bottom() + 7.0));
    let font = egui::FontId::monospace(gui.app.cfg.code_px());
    let (char_w, row_h) = gui
        .ctx
        .fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font) + 2.0));
    gui.click_at(Pos2::new(
        body.right() - 8.0 - char_w / 2.0,
        body.top() + row_h / 2.0,
    ));
    let Content::Binary(view) = gui.app.tabs[gui.app.active].content.view() else {
        panic!("binary compare expected");
    };
    assert_eq!(view.pane, Some(1));
    assert!(
        view.ascii,
        "the text column should be clickable after scrolling"
    );
}

#[test]
fn clicked_bytes_take_typed_digits_and_text_and_save() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().join("a.bin"), dir.path().join("b.bin")];
    std::fs::write(&paths[0], [0x00, 0x11, 0x22]).unwrap();
    std::fs::write(&paths[1], [0x00, 0x11, 0x33]).unwrap();
    let mut gui = Gui::start("binary_typing", compare(&paths));
    let body = gui.widget(tr("help.binary_compare")).rect;
    let font = egui::FontId::monospace(config().code_px());
    let (char_w, row_h) = gui
        .ctx
        .fonts_mut(|f| (f.glyph_width(&font, '0'), f.row_height(&font) + 2.0));
    let bpl = config().binary_bytes_per_line as f32;
    // Each line is the offset, a hexadecimal "HH " for each byte, a space and the text.
    let at = |col: f32| {
        Pos2::new(
            body.left() + body.width() / 2.0 + 4.0 + (col + 0.5) * char_w,
            body.top() + row_h / 2.0,
        )
    };
    let binary = |gui: &Gui| match gui.app.tabs[gui.app.active].content.view() {
        Content::Binary(v) => (v.data[1].to_vec(), v.pane, v.is_modified()),
        _ => panic!("binary compare expected"),
    };

    gui.click_at(at(10.0 + 3.0));
    gui.type_text("4");
    gui.type_text("1");
    assert_eq!(binary(&gui), (vec![0x00, 0x41, 0x33], Some(1), true));

    gui.click_at(at(10.0 + 3.0 * bpl + 1.0));
    for pressed in [true, false] {
        gui.events.push(Event::Key {
            key: Key::Questionmark,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::SHIFT,
        });
    }
    gui.type_text("?");
    assert!(!gui.app.help, "? in the text column is typed, not Help");
    assert_eq!(binary(&gui).0, [b'?', 0x41, 0x33]);

    gui.key(CMD, Key::S);
    assert_eq!(std::fs::read(&paths[1]).unwrap(), [b'?', 0x41, 0x33]);
    assert_eq!(std::fs::read(&paths[0]).unwrap(), [0x00, 0x11, 0x22]);
}

#[test]
fn a_folder_compare_saves_as_a_job_and_a_sync_job_runs_only_once_allowed() {
    use crate::ui::job_dialog::{SaveJob, SaveKind};
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "new\n"),
            ("right/a.txt", "old\n"),
            ("right/extra.txt", "extra\n"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("save_job", compare_folders(&roots));
    gui.wait_until("the compare", |g| !g.busy());

    // Save as job offers the three kinds and names the folders.
    gui.menu(&[
        tr("menu.file"),
        tr("menu.projects_jobs"),
        tr("menu.save_job"),
    ]);
    assert!(gui.shows(tr("job.kind_compare")), "{}", gui.describe());
    assert!(gui.shows_text(&roots[0].display().to_string()));
    gui.click(tr("job.kind_sync"));
    assert!(gui.shows_text(tr("job.sync_note")));
    assert!(gui.shows(tr("job.mirror")));
    gui.click(tr("btn.cancel"));
    assert!(!gui.shows(tr("job.kind_sync")));

    // The tab as a mirror job, written as the dialog's Save would.
    let Content::Folder(v) = gui.app.tabs[0].content.view() else {
        panic!("not a folder compare");
    };
    let mut save = SaveJob::new(v.as_job(&gui.app.cfg), "mirror");
    save.kind = SaveKind::Sync;
    save.relative = true;
    let file = d.join("mirror.oxjob");
    save.write(&file).unwrap();

    gui.app.start_run_job(file);
    gui.frames(2);
    assert!(gui.shows_text(tr("job.confirm")), "{}", gui.describe());
    assert_eq!(
        read(&roots[1].join("a.txt")),
        "old\n",
        "changed before allowed"
    );
    gui.click(tr("job.run_changes"));
    let applied = trf("job.applied", &[("n", "2".into())]);
    gui.wait_until("the results", |g| g.shows_text(&applied));
    assert_eq!(read(&roots[1].join("a.txt")), "new\n");
    assert!(!roots[1].join("extra.txt").exists());
    // Compare opens the job's folders in a tab.
    gui.click(tr("job.open_compare"));
    gui.wait_until("the compare tab", |g| g.app.tabs.len() == 2 && !g.busy());
    assert!(!gui.shows_text(&applied), "the results close");
}

/// A job saved from a tab of two revisions compares the commits the tab did, also once the branch
/// has moved, unless it is told to follow the branch.
#[test]
fn a_job_of_two_revisions_keeps_the_commits_or_follows_the_branch() {
    use crate::core::{job::JobFile, revisions};
    use crate::ui::job_dialog::{RunJob, SaveKind};
    let temp = tempfile::tempdir().unwrap();
    // By its full name, as a repository is shown and kept: Windows can give the temporary folder
    // with a short one in it, `RUNNER~1`.
    let dir = crate::core::git::canonical_path(temp.path()).unwrap();
    let repo = dir.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let git = |args: &[&str]| {
        let run = std::process::Command::new("git")
            .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_GLOBAL", dir.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output();
        run.is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q", "-b", "main"]) {
        eprintln!("git is not installed; skipped");
        return;
    }
    let commit = |name: &str| {
        write(&repo, &[(name, "text\n")]);
        assert!(git(&["add", "."]) && git(&["commit", "-qm", name]));
    };
    commit("first.txt");
    assert!(git(&["tag", "v1"]));
    commit("second.txt");
    let request = revisions::Request {
        path: repo.clone(),
        left: "v1".into(),
        right: "main".into(),
        ..Default::default()
    };
    let mut gui = Gui::start("revisions_job", None);
    let tab = SessionTab {
        paths: request.pinned_entry(&[None, None]),
        kind: Some("revisions".into()),
        ..Default::default()
    };
    gui.app.open_saved_tabs(&[tab], 0);
    gui.wait_until("the revisions", |g| g.app.tabs.len() == 1 && !g.busy());
    commit("third.txt");

    gui.menu(&[
        tr("menu.file"),
        tr("menu.projects_jobs"),
        tr("menu.save_job"),
    ]);
    assert!(gui.shows(tr("job.floating")), "{}", gui.describe());
    let shown = format!("{} @ v1", repo.display());
    assert!(gui.shows_text(&shown), "{}", gui.describe());
    // Two revisions are read-only: there is nothing to synchronize.
    let save = gui.app.save_job.as_mut().expect("the dialog");
    save.kind = SaveKind::Sync;
    assert!(save.job(&dir.join("x.oxjob")).is_err());
    save.kind = SaveKind::Compare;

    // Written as the dialog's Save would, and run: the report's text and what was compared.
    let run = |gui: &mut Gui, stem: &str| {
        let save = gui.app.save_job.as_mut().expect("the dialog");
        save.relative = true;
        save.output = format!("{stem}.html");
        let file = dir.join(format!("{stem}.oxjob"));
        save.write(&file).unwrap();
        let mut run = RunJob::new(file.clone());
        assert!(!run.needs_confirmation());
        run.start(gui.app.cfg.clone(), false);
        while !run.poll() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(run.exit_code(), Some(1), "{:?}", run.results());
        let job = JobFile::read(&file).unwrap().jobs.remove(0);
        assert_eq!(job.right.as_deref(), Some("repo"));
        assert_eq!(job.left, None, "not the temporary copy");
        (read(&dir.join(format!("{stem}.html"))), job)
    };
    let (report, job) = run(&mut gui, "kept");
    assert!(report.contains("second.txt"), "{report}");
    assert!(!report.contains("third.txt"), "the branch moved since");
    assert!(job.revisions.unwrap().right_commit.is_some());
    gui.click(tr("job.floating"));
    let (report, job) = run(&mut gui, "follows");
    assert!(report.contains("second.txt") && report.contains("third.txt"));
    assert!(job.revisions.unwrap().floating);
    gui.click(tr("btn.cancel"));

    // The results open the two revisions, and not the working folder.
    gui.app.start_run_job(dir.join("kept.oxjob"));
    gui.wait_until("the results", |g| {
        (g.app.run_job.as_ref()).is_some_and(|run| run.exit_code().is_some())
    });
    gui.frames(2);
    gui.click(tr("job.open_compare"));
    gui.wait_until("the second tab", |g| g.app.tabs.len() == 2 && !g.busy());
    let again = gui.app.tabs[1].revisions().expect("two revisions");
    assert_eq!((again.left.as_str(), again.right.as_str()), ("v1", "main"));
    let Content::Folder(v) = gui.app.tabs[1].content.view() else {
        panic!("not a folder compare");
    };
    assert!(!v.roots[1].join("third.txt").exists());
}

#[test]
fn a_folder_against_its_revision_leaves_out_what_git_ignores() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q"]) {
        return; // git is not installed
    }
    std::fs::write(root.join(".gitignore"), "target/\n").unwrap();
    std::fs::write(root.join("kept.txt"), "same\n").unwrap();
    std::fs::write(root.join("new.txt"), "untracked\n").unwrap();
    std::fs::create_dir(root.join("target")).unwrap();
    std::fs::write(root.join("target/app.bin"), "built\n").unwrap();
    // The revision's copy, as vcs::copy_of writes it.
    let temp = tempfile::tempdir().unwrap();
    let copy = temp.path().join("rev");
    std::fs::create_dir(&copy).unwrap();
    std::fs::write(copy.join(".gitignore"), "target/\n").unwrap();
    std::fs::write(copy.join("kept.txt"), "same\n").unwrap();

    let mut gui = Gui::start("rev_folder", None);
    gui.app.show_revision(root, "HEAD", temp, copy).unwrap();
    gui.settle();
    let Content::Folder(v) = gui.app.tabs[0].content.view() else {
        panic!("not a folder compare");
    };
    let mut listed: Vec<String> = v.items.iter().map(|i| i.rel_path()).collect();
    listed.sort();
    // Build output and the repository's own folder are in no revision: left out, not new.
    assert_eq!(listed, [".gitignore", "kept.txt", "new.txt"]);
}

#[test]
fn compare_with_revision_lists_and_opens_subversion_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let svn = |cwd: &Path, program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .current_dir(cwd)
            .stdin(std::process::Stdio::null())
            .output()
    };
    let repo = d.join("repo");
    if svn(d, "svnadmin", &["create", repo.to_str().unwrap()]).is_err() {
        eprintln!("Subversion is not installed; skipped");
        return;
    }
    let url = format!(
        "file:///{}",
        repo.to_str()
            .unwrap()
            .replace('\\', "/")
            .trim_start_matches('/')
    );
    let wc = d.join("wc");
    let ok = |cwd: &Path, args: &[&str]| {
        let out = svn(cwd, "svn", args).unwrap();
        assert!(
            out.status.success(),
            "svn {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    ok(d, &["checkout", "-q", &url, wc.to_str().unwrap()]);
    write(&wc, &[("f.txt", "one\n")]);
    ok(&wc, &["add", "-q", "f.txt"]);
    ok(&wc, &["commit", "-q", "-m", "first"]);
    write(&wc, &[("f.txt", "two\n")]);
    ok(&wc, &["commit", "-q", "-m", "second"]);
    ok(&wc, &["update", "-q"]);
    write(&wc, &[("f.txt", "three\n")]);
    let file = wc.join("f.txt");

    let mut gui = Gui::start("svn_revision", None);
    gui.menu(&[
        tr("menu.file"),
        tr("menu.more_compares"),
        tr("menu.git_compare"),
    ]);
    gui.app.git_dlg.as_mut().unwrap().path = file.display().to_string();
    gui.wait_until("the revisions", |g| {
        g.app.git_dlg.as_ref().is_some_and(|d| d.commits.len() == 2)
    });
    let commits = gui.app.git_dlg.as_ref().unwrap().commits.clone();
    assert_eq!(
        commits,
        vec![
            ("r2".into(), "second".into()),
            ("r1".into(), "first".into())
        ]
    );
    // An empty revision is BASE, the revision the working copy was updated to.
    gui.click(tr("btn.compare"));
    gui.wait_until("the compare tab", |g| g.app.tabs.len() == 1 && !g.busy());
    let v = gui.text_view();
    assert_eq!(v.panes[0].doc.text(), "two\n");
    assert_eq!(v.panes[1].doc.text(), "three\n");
    assert!(v.panes[0].doc.read_only, "the revision is read-only");
    assert!(
        v.panes[0]
            .doc
            .description
            .as_ref()
            .is_some_and(|t| t.ends_with("@ BASE")),
        "{:?}",
        v.panes[0].doc.description
    );

    // A revision picked from the list, as svn log names it.
    gui.menu(&[
        tr("menu.file"),
        tr("menu.more_compares"),
        tr("menu.git_compare"),
    ]);
    gui.app.git_dlg.as_mut().unwrap().path = file.display().to_string();
    gui.wait_until("the revisions", |g| {
        g.app.git_dlg.as_ref().is_some_and(|d| d.commits.len() == 2)
    });
    // Once typing pauses, the example revisions are those of Subversion.
    let svn_hint = crate::core::vcs::Vcs::Subversion.rev_hint();
    gui.wait_until("the Subversion hint", |g| {
        g.app
            .git_dlg
            .as_ref()
            .is_some_and(|d| d.rev_hint == svn_hint)
    });
    gui.click(tr("label.recent_commits"));
    gui.click("r1  first");
    assert_eq!(gui.app.git_dlg.as_ref().unwrap().rev, "r1");
    gui.click(tr("btn.compare"));
    gui.wait_until("the second tab", |g| g.app.tabs.len() == 2 && !g.busy());
    assert_eq!(gui.text_view().panes[0].doc.text(), "one\n");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn compare_with_revision_lists_and_opens_mercurial_revisions() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let hgrc = dir.path().join("hgrc");
    std::fs::write(&hgrc, "").unwrap();
    let hg = |args: &[&str]| {
        std::process::Command::new("hg")
            .args(args)
            .current_dir(&repo)
            .env("HGRCPATH", &hgrc)
            .env("HGUSER", "test")
            .stdin(std::process::Stdio::null())
            .output()
    };
    if hg(&["init"]).is_err() {
        eprintln!("Mercurial is not installed; skipped");
        return;
    }
    let ok = |args: &[&str]| {
        let out = hg(args).unwrap();
        assert!(
            out.status.success(),
            "hg {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    write(&repo, &[("f.txt", "one\n")]);
    ok(&["add", "-q", "f.txt"]);
    ok(&["commit", "-q", "-m", "first"]);
    write(&repo, &[("f.txt", "two\n")]);
    ok(&["commit", "-q", "-m", "second"]);
    write(&repo, &[("f.txt", "three\n")]);
    let file = repo.join("f.txt");
    let first = String::from_utf8(
        hg(&["log", "-r", "0", "-T", "{node|short}"])
            .unwrap()
            .stdout,
    )
    .unwrap();

    let mut gui = Gui::start("hg_revision", None);
    gui.menu(&[
        tr("menu.file"),
        tr("menu.more_compares"),
        tr("menu.git_compare"),
    ]);
    gui.app.git_dlg.as_mut().unwrap().path = file.display().to_string();
    gui.wait_until("the revisions", |g| {
        g.app.git_dlg.as_ref().is_some_and(|d| d.commits.len() == 2)
    });
    let commits = gui.app.git_dlg.as_ref().unwrap().commits.clone();
    assert_eq!(commits[0].1, "second");
    assert_eq!(commits[1], (first.clone(), "first".into()));
    // An empty revision is the working copy's parent.
    gui.click(tr("btn.compare"));
    gui.wait_until("the compare tab", |g| g.app.tabs.len() == 1 && !g.busy());
    let v = gui.text_view();
    assert_eq!(v.panes[0].doc.text(), "two\n");
    assert_eq!(v.panes[1].doc.text(), "three\n");
    assert!(v.panes[0].doc.read_only, "the revision is read-only");
    assert!(
        v.panes[0]
            .doc
            .description
            .as_ref()
            .is_some_and(|t| t.ends_with("@ .")),
        "{:?}",
        v.panes[0].doc.description
    );

    gui.menu(&[
        tr("menu.file"),
        tr("menu.more_compares"),
        tr("menu.git_compare"),
    ]);
    gui.app.git_dlg.as_mut().unwrap().path = file.display().to_string();
    gui.wait_until("the revisions", |g| {
        g.app.git_dlg.as_ref().is_some_and(|d| d.commits.len() == 2)
    });
    gui.click(tr("label.recent_commits"));
    gui.click(&format!("{first}  first"));
    assert_eq!(gui.app.git_dlg.as_ref().unwrap().rev, first);
    gui.click(tr("btn.compare"));
    gui.wait_until("the second tab", |g| g.app.tabs.len() == 2 && !g.busy());
    assert_eq!(gui.text_view().panes[0].doc.text(), "one\n");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn a_revision_of_a_file_opens_in_the_same_views_as_two_files() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    // Check the available views independently of transient loading controls.
    let views = |gui: &Gui| {
        ["view.mode_text", "view.mode_table", "view.mode_formatted"].map(|key| {
            gui.controls
                .iter()
                .any(|w| w.role == accesskit::Role::Button && named(w, tr(key)))
        })
    };
    for name in ["report.pdf", "report.docx", "budget.xlsx", "report.ipynb"] {
        let (old, now) = (
            samples.join("left/docs").join(name),
            samples.join("right/docs").join(name),
        );
        // The two files, opened as files.
        let mut gui = Gui::start("rev_document_files", None);
        gui.app.open(OpenRequest {
            paths: vec![old.clone(), now.clone()],
            wait: true,
            ..Default::default()
        });
        gui.settle();
        assert!(gui.errors().is_empty(), "{name}: {:?}", gui.errors());
        let as_files = views(&gui);
        let kind = std::mem::discriminant(gui.app.tabs[0].content.view());

        // The same file against a revision's copy of it, as `vcs::copy_of` writes it: under
        // the file's own name.
        let temp = tempfile::tempdir().unwrap();
        let copy = temp.path().join(name);
        std::fs::copy(&old, &copy).unwrap();
        let mut gui = Gui::start("rev_document", None);
        gui.app
            .show_revision(&now, "HEAD", temp, copy.clone())
            .unwrap();
        gui.settle();
        assert!(gui.errors().is_empty(), "{name}: {:?}", gui.errors());
        let tab = &gui.app.tabs[0];
        assert!(
            std::mem::discriminant(tab.content.view()) == kind,
            "{name}: the same kind of view"
        );
        assert_eq!(views(&gui), as_files, "{name}: the same view switches");
        assert!(gui.shows_text("@ HEAD"), "{name}: named by its revision");
        let copy = copy.display().to_string();
        assert!(
            !gui.app.cfg.recent_paths.contains(&copy),
            "{name}: the copy is not a recent path"
        );
    }
}

/// What `--rev` is given with on the command line reaches the compare it opens: the names of
/// the two sides and the working copy kept read-only, for a file and for a folder.
#[test]
fn a_compare_with_a_revision_keeps_the_options_it_was_opened_with() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q"]) {
        return; // git is not installed
    }
    for args in [
        &["config", "user.email", "t@example.com"][..],
        &["config", "user.name", "T"],
        &["config", "commit.gpgsign", "false"],
    ] {
        assert!(git(args));
    }
    let file = root.join("notes.txt");
    std::fs::write(&file, "old\n").unwrap();
    assert!(git(&["add", "."]) && git(&["commit", "-q", "-m", "first"]));
    std::fs::write(&file, "new\n").unwrap();

    let request = |path: &Path| OpenRequest {
        paths: vec![path.to_path_buf()],
        git_rev: Some("HEAD".into()),
        descriptions: vec![Some("Release".into()), Some("Mine".into())],
        read_only: vec![true],
        ..Default::default()
    };
    let mut gui = Gui::start("rev_options_file", None);
    gui.app.open(request(&file));
    gui.wait_until("the revision", |g| g.app.rev_load.is_none());
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let Content::Text(v) = gui.app.tabs[0].content.view() else {
        panic!("not a text compare");
    };
    assert!(v.panes[0].doc.read_only && v.panes[1].doc.read_only);
    assert!(gui.shows_text("Release") && gui.shows_text("Mine"));

    let mut gui = Gui::start("rev_options_folder", None);
    gui.app.open(request(root));
    gui.wait_until("the revision", |g| g.app.rev_load.is_none());
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    let Content::Folder(v) = gui.app.tabs[0].content.view() else {
        panic!("not a folder compare");
    };
    assert_eq!(
        v.read_only,
        [true, true],
        "--wr keeps the working folder read-only"
    );
    assert_eq!(v.display_roots, ["Release", "Mine"]);
}

/// A folder beside a revision lists what changed, says how many files did not, and finds what
/// changed since when it is compared again.
#[test]
fn a_folder_beside_a_revision_lists_what_changed() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .current_dir(root)
            .args(["-c", "user.email=t@example.com", "-c", "user.name=T"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q"]) {
        return; // git is not installed
    }
    let names = ["a.txt", "b.txt", "c.txt"];
    for name in names {
        std::fs::write(root.join(name), "old\n").unwrap();
    }
    assert!(git(&["add", "."]) && git(&["commit", "-q", "-m", "first"]));
    std::fs::write(root.join("b.txt"), "new\n").unwrap();

    fn folder(gui: &mut Gui) -> &mut FolderView {
        let Content::Folder(v) = gui.app.tabs[0].content.view_mut() else {
            panic!("not a folder compare");
        };
        v
    }
    let listed = |gui: &mut Gui| {
        let mut names: Vec<_> = folder(gui).items.iter().map(|i| i.rel_path()).collect();
        names.sort();
        names
    };
    let left_out = |n: usize| trf("revisions.unchanged_omitted", &[("n", n.to_string())]);
    let mut gui = Gui::start("rev_changed", None);
    gui.app.open_git_revision(root, "HEAD", None);
    gui.wait_until("the revision", |g| g.app.rev_load.is_none());
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    assert_eq!(listed(&mut gui), ["b.txt"]);
    assert_eq!(folder(&mut gui).status, left_out(2));

    std::fs::write(root.join("a.txt"), "new\n").unwrap();
    folder(&mut gui).start_compare();
    gui.settle();
    assert_eq!(listed(&mut gui), ["a.txt", "b.txt"]);
    assert_eq!(folder(&mut gui).status, left_out(1));

    // With every file, when that is asked for.
    let mut gui = Gui::start("rev_whole", None);
    gui.app.open(OpenRequest {
        paths: vec![root.to_path_buf()],
        git_rev: Some("HEAD".into()),
        whole_revision: true,
        ..Default::default()
    });
    gui.wait_until("the revision", |g| g.app.rev_load.is_none());
    gui.settle();
    assert_eq!(listed(&mut gui), names);
}

/// Opening two captured revisions the way the command line does must remember the revisions,
/// not the temporary copies, which are gone by the next start.
#[test]
fn a_command_line_revision_compare_does_not_remember_its_temporary_copies() {
    let repo = tempfile::tempdir().unwrap();
    let root = repo.path();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q"]) {
        return;
    }
    for args in [
        &["config", "user.email", "t@example.com"][..],
        &["config", "user.name", "T"],
        &["config", "commit.gpgsign", "false"],
    ] {
        assert!(git(args));
    }
    let file = root.join("notes.txt");
    std::fs::write(&file, "old\n").unwrap();
    assert!(git(&["add", "."]) && git(&["commit", "-q", "-m", "first"]));
    std::fs::write(&file, "new\n").unwrap();
    assert!(git(&["commit", "-q", "-am", "second"]));

    let req = crate::core::revisions::Request {
        path: file.clone(),
        left: "HEAD~1".into(),
        right: "HEAD".into(),
        ..Default::default()
    };
    let capture =
        crate::core::revisions::capture(&req, &std::sync::atomic::AtomicBool::new(false)).unwrap();
    let copies: Vec<String> = capture
        .paths
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    let recent = capture.request.recent_entry();
    let mut gui = Gui::start("cli_rev_recent", None);
    gui.app.open(OpenRequest {
        paths: capture.paths.to_vec(),
        descriptions: capture.labels().iter().cloned().map(Some).collect(),
        read_only: vec![true, true],
        recent: Some(recent.clone()),
        pins: capture.pins.clone(),
        wait: true,
        ..Default::default()
    });
    gui.settle();
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
    for copy in &copies {
        assert!(
            !gui.app.cfg.recent_paths.contains(copy),
            "temporary copy remembered: {copy} in {:?}",
            gui.app.cfg.recent_paths
        );
    }
    assert_eq!(gui.app.cfg.recent_compares.first(), Some(&recent));
    let _keep = capture;
}

#[test]
fn a_revision_is_read_on_another_thread_and_its_error_brings_the_dialog_back() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("loose.txt");
    std::fs::write(&file, "text\n").unwrap();
    let mut gui = Gui::start("rev_thread", None);
    gui.menu(&[
        tr("menu.file"),
        tr("menu.more_compares"),
        tr("menu.git_compare"),
    ]);
    let dialog = gui.app.git_dlg.take();
    gui.app.open_git_revision(&file, "HEAD", dialog);
    assert!(
        gui.app.rev_load.is_some(),
        "reading goes on without the window"
    );
    assert!(gui.app.git_dlg.is_none());
    gui.wait_until("the error", |g| g.app.rev_load.is_none());
    assert!(!gui.errors().is_empty());
    assert!(gui.app.git_dlg.is_some(), "the dialog is back to try again");
    assert!(gui.app.tabs.is_empty());
}

#[test]
fn a_project_saved_from_a_revision_tab_names_the_revision_not_its_copy() {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    let empty = dir.path().join("empty.gitconfig");
    std::fs::write(&empty, "").unwrap();
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .env("GIT_CONFIG_GLOBAL", &empty)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "core.hooksPath=",
            ])
            .args(args)
            .current_dir(&repo)
            .output()
            .is_ok_and(|o| o.status.success())
    };
    if !git(&["init", "-q"]) {
        eprintln!("git is not installed; skipped");
        return;
    }
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    assert!(git(&["add", "."]) && git(&["commit", "-q", "-m", "first"]));
    std::fs::write(repo.join("a.txt"), "two\n").unwrap();

    let mut gui = Gui::start("rev_project", None);
    gui.app.open_git_revision(&repo, "HEAD", None);
    gui.wait_until("the revision tab", |g| {
        g.app.rev_load.is_none() && !g.app.tabs.is_empty()
    });
    let project = gui.app.tabs[0].project().expect("a project");
    assert_eq!(project.paths, [repo.display().to_string()]);
    assert_eq!(project.rev.as_deref(), Some("HEAD"));

    let file = dir.path().join("rev.oxmproj");
    let mut project = project.relative_to(&file).unwrap();
    project.filter = Some("*.md".into());
    project.recursive = Some(false);
    project.save(&file).unwrap();
    let req = project_request(&file).unwrap();
    assert_eq!(req.paths, std::slice::from_ref(&repo));
    assert_eq!(req.git_rev.as_deref(), Some("HEAD"));

    // Opened again, it reads the revision afresh and compares with the project's settings.
    gui.app.try_open(req).unwrap();
    gui.wait_until("the reopened tab", |g| {
        g.app.rev_load.is_none() && g.app.tabs.len() == 2
    });
    let Content::Folder(v) = &gui.app.tabs[1].content else {
        panic!("a folder compare");
    };
    assert_eq!(v.filter_spec, "*.md");
    assert!(!v.scan_settings().0, "without subfolders, as saved");
    let again = gui.app.tabs[1].project().unwrap();
    assert_eq!(again.rev.as_deref(), Some("HEAD"));
    assert_eq!(again.filter.as_deref(), Some("*.md"));
}

#[test]
fn the_revision_list_waits_for_typing_and_drops_a_stale_log() {
    let ms = Duration::from_millis;
    // the list is for the typed path, or its log is already running
    assert_eq!(log_step(false, ms(5000), None), LogStep::Idle);
    // typing has not paused yet
    assert_eq!(
        log_step(true, ms(100), None),
        LogStep::WaitFor(GIT_LOG_DELAY - ms(100))
    );
    assert_eq!(log_step(true, GIT_LOG_DELAY, None), LogStep::Start);
    // an earlier path's log is let finish for a while, then replaced
    assert_eq!(
        log_step(true, ms(5000), Some(ms(500))),
        LogStep::WaitFor(STALE_LOG - ms(500))
    );
    assert_eq!(log_step(true, ms(5000), Some(STALE_LOG)), LogStep::Start);

    // replacing a job drops it, which stops its log
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (_tx, rx) = std::sync::mpsc::channel();
    drop(LogJob {
        path: "old".into(),
        rx,
        started: std::time::Instant::now(),
        cancel: cancel.clone(),
    });
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn the_text_caret_takes_the_word_keys_before_the_difference_commands() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[("a.txt", "one two\nsame\n"), ("b.txt", "one 2\nsame\n")],
    );
    let mut gui = Gui::start("word_keys", compare(&[d.join("a.txt"), d.join("b.txt")]));
    gui.key(ALT, Key::ArrowDown);
    assert_eq!(gui.text_view().cur_block, Some(0));
    match gui.app.tabs[0].content.view_mut() {
        Content::Text(v) => v.place_caret(1, (0, 0), false),
        _ => unreachable!(),
    }
    let word = if cfg!(target_os = "macos") {
        ALT
    } else {
        Modifiers::CTRL.plus(CMD)
    };
    gui.key(word, Key::ArrowRight);
    assert_eq!(gui.text_view().caret().unwrap().pos, (0, 3));
    assert_eq!(
        gui.text_view().panes[1].doc.lines[0],
        "one 2",
        "Alt+Right did not copy the difference while the caret had it"
    );
    // Without the caret, Alt+Right copies the difference as before.
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.text_view().caret().is_none());
    gui.key(ALT, Key::ArrowRight);
    assert_eq!(gui.text_view().panes[1].doc.lines[0], "one two");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn navigation_keys_in_the_text_move_the_caret_and_never_the_difference() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let same: String = (0..60).map(|i| format!("same {i}\n")).collect();
    write(
        d,
        &[
            ("a.txt", &format!("one two\n{same}old\n{same}")),
            ("b.txt", &format!("one 2\n{same}new\n{same}")),
        ],
    );
    let mut gui = Gui::start("caret_nav", compare(&[d.join("a.txt"), d.join("b.txt")]));
    assert_eq!(
        gui.text_view().cur_block,
        Some(0),
        "the first difference is selected"
    );
    match gui.app.tabs[0].content.view_mut() {
        Content::Text(v) => v.place_caret(1, (0, 2), false),
        _ => unreachable!(),
    }
    let mac = cfg!(target_os = "macos");
    // ⌘ on macOS is reported as both the Mac command key and the command modifier.
    let (word, line) = if mac {
        (ALT, Modifiers::MAC_CMD.plus(CMD))
    } else {
        (Modifiers::CTRL.plus(CMD), Modifiers::CTRL.plus(CMD))
    };
    let shift = Modifiers::SHIFT;
    let keys = [
        (Modifiers::NONE, Key::ArrowDown),
        (Modifiers::NONE, Key::ArrowUp),
        (Modifiers::NONE, Key::ArrowRight),
        (Modifiers::NONE, Key::ArrowLeft),
        (shift, Key::ArrowDown),
        (shift, Key::ArrowUp),
        (Modifiers::NONE, Key::PageDown),
        (shift, Key::PageUp),
        (Modifiers::NONE, Key::End),
        (Modifiers::NONE, Key::Home),
        (word, Key::ArrowRight),
        (word.plus(shift), Key::ArrowLeft),
        (line, Key::ArrowRight),
        (line.plus(shift), Key::ArrowLeft),
        (Modifiers::NONE, Key::Escape),
    ];
    let mut lines_seen = Vec::new();
    for (m, k) in keys {
        gui.key(m, k);
        let v = gui.text_view();
        let c = v
            .caret()
            .unwrap_or_else(|| panic!("{m:?}+{k:?} ended the caret"));
        lines_seen.push(c.pos.0);
        // The current difference follows the caret's row (or is none); no key jumps to one.
        if let Some(b) = v.cur_block {
            assert!(
                v.diff.blocks[b].ranges[1].contains(&c.pos.0),
                "{m:?}+{k:?} selected difference {b} away from the caret at {:?}",
                c.pos
            );
        }
        assert_eq!(
            v.panes[1].doc.lines[0], "one 2",
            "{m:?}+{k:?} changed the text"
        );
    }
    assert_eq!(lines_seen[..4], [1, 0, 0, 0], "Down, Up, Right, Left");
    assert_eq!(
        gui.app.tabs.len(),
        1,
        "Esc ended the selection, not the tab"
    );
    // Alt+Down is still the next difference, with the caret in the text.
    match gui.app.tabs[0].content.view_mut() {
        Content::Text(v) => v.select_block(0),
        _ => unreachable!(),
    }
    gui.key(ALT, Key::ArrowDown);
    assert_eq!(gui.text_view().cur_block, Some(1));
    assert!(gui.text_view().caret().is_some());
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn shift_tab_outdents_in_the_text_rather_than_moving_the_focus() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[("a.txt", "one\ntwo\n"), ("b.txt", "one\n    two\nthree\n")],
    );
    let mut gui = Gui::start("shift_tab", compare(&[d.join("a.txt"), d.join("b.txt")]));
    match gui.app.tabs[0].content.view_mut() {
        Content::Text(v) => {
            v.place_caret(1, (1, 6), false);
            v.place_caret(1, (2, 2), true);
        }
        _ => unreachable!(),
    }
    gui.key(Modifiers::SHIFT, Key::Tab);
    let v = gui.text_view();
    assert_eq!(v.panes[1].doc.lines[1..], ["two", "three"]);
    assert_eq!(v.caret_text().as_deref(), Some("o\nth"));
    gui.key(Modifiers::NONE, Key::Tab);
    let v = gui.text_view();
    assert_eq!(v.panes[1].doc.lines[1..], ["    two", "    three"]);
    assert_eq!(gui.app.tabs.len(), 1);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

fn text_view_mut(gui: &mut Gui) -> &mut TextView {
    match gui.app.tabs[0].content.view_mut() {
        Content::Text(v) => v,
        _ => unreachable!(),
    }
}

#[test]
fn option_with_a_letter_types_into_the_text_on_macos_instead_of_running_a_command() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let mut gui = Gui::start("option_types", compare(&[d.join("a.txt"), d.join("b.txt")]));
    let wrap = gui.app.cfg.word_wrap;
    // Without the caret in the text, Alt+Z switches wrapping.
    gui.key(ALT, Key::Z);
    assert_eq!(gui.app.cfg.word_wrap, !wrap);
    text_view_mut(&mut gui).place_caret(1, (0, 3), false);
    // Option+Z on macOS: the key and the character it types come together.
    gui.modifiers = ALT;
    gui.events.push(Event::Key {
        key: Key::Z,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: ALT,
    });
    gui.events.push(Event::Text("Ω".into()));
    gui.frames(2);
    gui.modifiers = Modifiers::NONE;
    if cfg!(target_os = "macos") {
        assert_eq!(
            gui.app.cfg.word_wrap, !wrap,
            "Option+Z typed, it did not wrap"
        );
        assert_eq!(gui.text_view().panes[1].doc.lines[0], "twoΩ");
    } else {
        assert_eq!(
            gui.app.cfg.word_wrap, wrap,
            "Alt+Z is still the wrap command"
        );
    }
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn line_keys_duplicate_and_move_lines_and_leave_the_difference_keys_alone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "one\ntwo\nthree\nx\n"),
            ("b.txt", "one\ntwo\nthree\ny\n"),
        ],
    );
    let mut gui = Gui::start("line_keys", compare(&[d.join("a.txt"), d.join("b.txt")]));
    text_view_mut(&mut gui).place_caret(1, (0, 1), false);
    let shift_alt = ALT.plus(Modifiers::SHIFT);
    gui.key(CMD, Key::D);
    assert_eq!(
        gui.text_view().panes[1].doc.lines[..3],
        ["one", "one", "two"]
    );
    gui.key(shift_alt, Key::ArrowDown);
    gui.key(shift_alt, Key::ArrowDown);
    assert_eq!(
        gui.text_view().panes[1].doc.lines[..4],
        ["one", "two", "three", "one"]
    );
    assert_eq!(gui.text_view().caret().map(|c| c.pos), Some((3, 1)));
    gui.key(shift_alt, Key::ArrowUp);
    assert_eq!(
        gui.text_view().panes[1].doc.lines[..4],
        ["one", "two", "one", "three"]
    );
    // Each is one undo step.
    gui.key(CMD, Key::Z);
    assert_eq!(
        gui.text_view().panes[1].doc.lines[..4],
        ["one", "two", "three", "one"]
    );
    // Alt+Down still goes to the next difference.
    text_view_mut(&mut gui).select_block(0);
    let before = gui.text_view().panes[1].doc.lines.clone();
    gui.key(ALT, Key::ArrowDown);
    assert_eq!(gui.text_view().panes[1].doc.lines, before);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn carets_added_above_and_below_type_together_and_escape_steps_back() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("a.txt", "a\nb\nc\nd\n"), ("b.txt", "a\nb\nc\ne\n")]);
    let mut gui = Gui::start("multi_caret", compare(&[d.join("a.txt"), d.join("b.txt")]));
    text_view_mut(&mut gui).place_caret(1, (1, 1), false);
    let add = CMD.plus(ALT);
    gui.key(add, Key::ArrowDown);
    gui.key(add, Key::ArrowUp);
    assert_eq!(gui.text_view().carets().len(), 3);
    gui.type_text("!");
    assert_eq!(gui.text_view().panes[1].doc.lines, ["a!", "b!", "c!", "e"]);
    gui.key(CMD, Key::Z);
    assert_eq!(gui.text_view().panes[1].doc.lines, ["a", "b", "c", "e"]);
    // Esc: one caret, then none, then the tab.
    gui.key(Modifiers::NONE, Key::Escape);
    assert_eq!(gui.text_view().carets().len(), 1);
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.text_view().caret().is_none());
    assert_eq!(gui.app.tabs.len(), 1);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn a_file_can_be_edited_and_saved_with_the_keyboard_alone() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "same\nold\nsame\n"),
            ("b.txt", "same\nnew\nsame\n"),
        ],
    );
    let mut gui = Gui::start(
        "keyboard_only",
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    // To the difference, into the text at its line end, and edit.
    gui.key(ALT, Key::ArrowDown);
    gui.key(Modifiers::NONE, Key::F2);
    assert!(
        gui.text_view().caret().is_some(),
        "F2 puts the text cursor in"
    );
    gui.type_text("er");
    gui.key(Modifiers::SHIFT, Key::Home);
    gui.key(Modifiers::NONE, Key::Tab);
    // Out of the text again, and save.
    gui.key(Modifiers::NONE, Key::Escape);
    gui.key(Modifiers::NONE, Key::Escape);
    assert!(gui.text_view().caret().is_none());
    gui.key(CMD, Key::S);
    let read = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
    let (a, b) = (read("a.txt"), read("b.txt"));
    // F2 goes into the active side: one file has the edit, saved, and the other is unchanged.
    assert!(
        (a == "same\n    older\nsame\n" && b == "same\nnew\nsame\n")
            || (a == "same\nold\nsame\n" && b == "same\n    newer\nsame\n"),
        "{a:?} {b:?}"
    );
    assert!(!gui.text_view().panes.iter().any(|p| p.doc.modified));
    assert_eq!(gui.app.tabs.len(), 1);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn the_inline_view_is_read_only_and_switching_views_keeps_every_edit() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "one\ntwo\nthree\nfour\n"),
            ("b.txt", "one\nTWO\nthree\nfour\nfive\n"),
        ],
    );
    let mut gui = Gui::start("inline_edit", compare(&[d.join("a.txt"), d.join("b.txt")]));
    // A typed edit and a selection over several lines, then the inline view.
    text_view_mut(&mut gui).place_caret(1, (2, 5), false);
    gui.type_text("!");
    let v = text_view_mut(&mut gui);
    v.place_caret(1, (0, 1), false);
    v.place_caret(1, (2, 2), true);
    let selection = v.caret().map(|c| (c.anchor, c.pos));
    let block = v.cur_block;
    v.unified = true;
    gui.frames(3);
    assert!(gui.shows_text(tr("msg.inline_read_only")));
    let v = gui.text_view();
    assert!(v.shows_inline() && !v.takes_text() && !v.handles_escape());
    assert_eq!(v.panes[1].doc.lines[2], "three!", "the edit is kept");
    // Indenting, Replace and typing do nothing here.
    gui.key(Modifiers::CTRL.plus(CMD), Key::CloseBracket);
    gui.type_text("x");
    assert_eq!(
        gui.text_view().panes[1].doc.lines,
        ["one", "TWO", "three!", "four", "five"]
    );
    // Back with the toggle: the selection and the selected difference are as they were.
    text_view_mut(&mut gui).unified = false;
    gui.frames(3);
    let v = gui.text_view();
    assert_eq!(v.caret().map(|c| (c.anchor, c.pos)), selection);
    assert_eq!(v.cur_block, block);
    assert!(v.takes_text());
    // Edit side by side from another line of the inline view: the caret goes to its start.
    text_view_mut(&mut gui).unified = true;
    gui.frames(3);
    gui.key(Modifiers::NONE, Key::ArrowDown);
    gui.key(Modifiers::NONE, Key::ArrowDown);
    let (row, pane) = {
        let v = gui.text_view();
        (v.cursor_row.unwrap(), v.active_pane)
    };
    gui.key(Modifiers::NONE, Key::Enter);
    let v = gui.text_view();
    assert!(!v.unified);
    let line = v.diff.rows[row].line(pane).unwrap();
    assert_eq!(v.caret().map(|c| (c.pane, c.pos)), Some((pane, (line, 0))));
    // The button does the same, and typing then edits that line.
    text_view_mut(&mut gui).unified = true;
    gui.frames(3);
    gui.click(tr("cmd.edit_side_by_side"));
    assert!(!gui.text_view().unified);
    assert!(gui.text_view().caret().is_some());
    gui.type_text("+");
    let v = gui.text_view();
    let c = v.caret().unwrap();
    assert!(v.panes[c.pane].doc.lines[c.pos.0].starts_with('+'));
    // Every edit is still one undo step away.
    text_view_mut(&mut gui).undo();
    text_view_mut(&mut gui).undo();
    assert_eq!(
        gui.text_view().panes[1].doc.lines,
        ["one", "TWO", "three", "four", "five"]
    );
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn ime_selection_commit_cancel_and_save_keep_unicode_and_format_in_both_themes() {
    use crate::config::TextLayout;
    for theme in [ThemeMode::Light, ThemeMode::Dark] {
        for layout in [TextLayout::Aligned, TextLayout::Compact] {
            let dir = tempfile::tempdir().unwrap();
            let d = dir.path();
            let original = "\u{feff}keep alpha e\u{301} 😀\r\n中文 tail";
            write(d, &[("left.txt", original), ("right.txt", original)]);
            let cfg = Config {
                theme,
                text_layout: layout,
                ..config()
            };
            let mut gui = Gui::with_config(
                "ime_unicode_format",
                cfg,
                compare(&[d.join("left.txt"), d.join("right.txt")]),
            );
            text_view_mut(&mut gui).place_caret(1, (0, 5), false);
            text_view_mut(&mut gui).place_caret(1, (0, 10), true);
            let preedit = |text: &str| {
                Event::Ime(egui::ImeEvent::Preedit {
                    text: text.into(),
                    active_range_chars: None,
                })
            };
            gui.events.push(preedit("ni"));
            gui.frame();
            assert_eq!(gui.text_view().caret_text().as_deref(), Some("alpha"));
            assert!(!gui.text_view().panes[1].doc.modified);
            // A comparison refresh during preedit keeps the selection and the text.
            text_view_mut(&mut gui).rediff();
            gui.events.push(preedit(""));
            gui.frame();
            assert_eq!(gui.text_view().caret_text().as_deref(), Some("alpha"));
            assert!(!gui.text_view().panes[1].doc.modified);
            gui.events.push(preedit("ni"));
            gui.frame();
            let committed = "你好 e\u{301} 👩\u{200d}💻";
            gui.events
                .push(Event::Ime(egui::ImeEvent::Commit(committed.into())));
            gui.frame();
            let expected = original.replacen("alpha", committed, 1);
            assert_eq!(
                gui.text_view().panes[1].doc.lines[0],
                "keep 你好 e\u{301} 👩\u{200d}💻 e\u{301} 😀"
            );
            gui.key(CMD, Key::Z);
            assert_eq!(
                gui.text_view().panes[1].doc.lines[0],
                "keep alpha e\u{301} 😀"
            );
            gui.key(CMD.plus(Modifiers::SHIFT), Key::Z);
            gui.key(CMD, Key::S);
            assert_eq!(
                std::fs::read(d.join("right.txt")).unwrap(),
                expected.as_bytes()
            );
            assert_eq!(
                std::fs::read(d.join("left.txt")).unwrap(),
                original.as_bytes()
            );
            assert!(gui.errors().is_empty(), "{:?}", gui.errors());
        }
    }
}

#[test]
fn binary_moved_blocks_toggle_and_navigate_without_changing_merge_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (a, b, c): (Vec<u8>, Vec<u8>, Vec<u8>) =
        ((0..64).collect(), (64..128).collect(), (128..192).collect());
    let left = [a.clone(), b.clone(), c.clone()].concat();
    let right = [a, c, b].concat();
    std::fs::write(d.join("left.bin"), &left).unwrap();
    std::fs::write(d.join("right.bin"), &right).unwrap();
    let mut gui = Gui::start(
        "binary_moved_blocks",
        compare(&[d.join("left.bin"), d.join("right.bin")]),
    );
    let binary = |g: &Gui| match g.app.tabs[g.app.active].content.view() {
        Content::Binary(v) => (
            v.data.clone(),
            v.diffs.clone(),
            v.moved.clone(),
            v.pane,
            v.cursor,
        ),
        _ => panic!("expected a binary comparison"),
    };
    let wait_for_moves = |g: &mut Gui| {
        g.frame();
        if let Content::Binary(v) = g.app.tabs[g.app.active].content.view_mut() {
            v.wait_for_moved_scan();
        }
        g.frame();
    };
    wait_for_moves(&mut gui);
    let original = binary(&gui);
    assert_eq!(original.2.len(), 2);
    match gui.app.tabs[gui.app.active].content.view_mut() {
        Content::Binary(v) => {
            v.pane = Some(0);
            v.move_cursor(69);
        }
        _ => unreachable!(),
    }
    gui.frames(2);
    gui.tab_to("go to matching block", |w| {
        w.role == accesskit::Role::Button && w.label == tr("binary.moved_partner")
    });
    gui.key(Modifiers::NONE, Key::Enter);
    let after = binary(&gui);
    assert_eq!((after.3, after.4), (Some(1), Some(133)));
    assert_eq!(after.0, original.0);
    assert_eq!(after.1, original.1);
    gui.key(Modifiers::NONE, Key::ArrowRight);
    assert_eq!((binary(&gui).3, binary(&gui).4), (Some(1), Some(134)));
    gui.click(tr("binary.moved_blocks"));
    assert!(binary(&gui).2.is_empty());
    assert!(!gui.app.cfg.binary_moved_blocks);
    gui.click(tr("binary.moved_blocks"));
    assert!(gui.app.cfg.binary_moved_blocks);
    wait_for_moves(&mut gui);
    assert_eq!(binary(&gui).2, original.2);
    if let Content::Binary(v) = gui.app.tabs[gui.app.active].content.view_mut() {
        v.ascii = true;
    }
    gui.tab_to("moved-block checkbox", |w| {
        w.role == accesskit::Role::CheckBox && w.label == tr("binary.moved_blocks")
    });
    gui.events.push(Event::Text(" ".into()));
    gui.key(Modifiers::NONE, Key::Space);
    assert_eq!(
        binary(&gui).0,
        original.0,
        "Space on a toolbar control must not type into the byte pane"
    );
    assert!(binary(&gui).2.is_empty());
    gui.click(tr("binary.moved_blocks"));
    wait_for_moves(&mut gui);
    assert_eq!(binary(&gui).2, original.2);
    assert_eq!(std::fs::read(d.join("left.bin")).unwrap(), left);
    assert_eq!(std::fs::read(d.join("right.bin")).unwrap(), right);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[test]
fn binary_aligned_rows_follow_the_text_layout_and_move_the_cursor_by_rows() {
    fn binary(g: &mut Gui) -> &mut crate::ui::binary_view::BinaryView {
        match g.app.tabs[g.app.active].content.view_mut() {
            Content::Binary(v) => v,
            _ => panic!("expected a binary comparison"),
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let (a, inserted, c): (Vec<u8>, Vec<u8>, Vec<u8>) =
        ((0..64).collect(), (200..232).collect(), (64..128).collect());
    std::fs::write(d.join("left.bin"), [a.clone(), c.clone()].concat()).unwrap();
    std::fs::write(d.join("right.bin"), [a, inserted, c].concat()).unwrap();
    let mut gui = Gui::start(
        "binary_aligned_rows",
        compare(&[d.join("left.bin"), d.join("right.bin")]),
    );
    gui.app.cfg.binary_bytes_per_line = 16;
    gui.app.cfg.text_layout = TextLayout::Compact;
    gui.frame();
    binary(&mut gui).wait_for_moved_scan();
    gui.frame();
    let rows = |g: &mut Gui| (binary(g).row_of(0, 64), binary(g).row_of(1, 96));
    assert_eq!(
        rows(&mut gui),
        (4, 6),
        "compact rows keep each byte at its offset"
    );

    gui.click(tr("view.layout_aligned"));
    assert_eq!(gui.app.cfg.text_layout, TextLayout::Aligned);
    assert_eq!(rows(&mut gui), (6, 6), "the moved bytes stand side by side");
    let v = binary(&mut gui);
    v.pane = Some(0);
    v.move_cursor(63);
    gui.frames(2);
    gui.key(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(
        binary(&mut gui).cursor,
        Some(64),
        "down from the last byte before blank cells"
    );
    gui.key(Modifiers::NONE, Key::ArrowUp);
    assert_eq!(binary(&mut gui).cursor, Some(63), "up over blank cells");

    gui.click(tr("view.layout_compact"));
    assert_eq!(gui.app.cfg.text_layout, TextLayout::Compact);
    assert_eq!(rows(&mut gui), (4, 6));
    gui.key(Modifiers::NONE, Key::ArrowDown);
    assert_eq!(binary(&mut gui).cursor, Some(79));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// Stepping through the files of a folder compare passes over every file that is missing
/// on a side, a picture or a text file. It is not opened, and it is not reported.
#[test]
fn stepping_files_passes_over_a_file_missing_on_one_side() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            (
                "left/a.txt",
                "one
left
",
            ),
            (
                "right/a.txt",
                "one
right
",
            ),
            ("left/b.png", "not here on the right"),
            ("left/b.txt", "only on the left\n"),
            ("right/b2.png", "not here on the left"),
            (
                "left/c.txt",
                "two
left
",
            ),
            (
                "right/c.txt",
                "two
right
",
            ),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("step_one_sided", compare_folders(&roots));
    gui.wait_until("compared", |g| !g.busy());
    gui.click("c.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.settle();
    let origin = |gui: &Gui| {
        gui.app.tabs[gui.app.active]
            .origin
            .as_ref()
            .map(|o| o.rel.clone())
    };
    assert_eq!(origin(&gui).as_deref(), Some("c.txt"));
    gui.key(ALT, Key::ArrowUp);
    gui.settle();
    assert_eq!(origin(&gui).as_deref(), Some("a.txt"));
    let errors: Vec<String> = gui
        .toasts()
        .into_iter()
        .filter(|(error, _)| *error)
        .map(|(_, text)| text)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// The Options dialog keeps its size from page to page, and while settings are searched, in a
/// window of the usual size and in the smallest one.
#[test]
fn the_options_dialog_keeps_its_size_on_every_page() {
    for screen in [SCREEN, egui::vec2(640.0, 400.0)] {
        options_keep_their_size(screen);
    }
}

fn options_keep_their_size(screen: egui::Vec2) {
    let mut gui = Gui::start("options_size", None);
    gui.screen = screen;
    gui.app.open_options(OptTab::General);
    gui.settle();
    // The dialog grows into place over a few frames when it opens.
    gui.frames(3);
    let corners = |gui: &Gui| {
        let find = |label: &str| {
            gui.widgets
                .iter()
                .find(|w| w.label == label)
                .map(|w| w.rect)
                .unwrap_or_else(|| panic!("no {label}"))
        };
        (find(tr("btn.ok")), find(tr("btn.defaults")))
    };
    let first = corners(&gui);
    for (t, _, key) in OptTab::ALL {
        gui.app.options_dlg.as_mut().unwrap().tab = t;
        gui.settle();
        assert_eq!(corners(&gui), first, "{screen:?} {key}");
    }
    gui.app.options_dlg.as_mut().unwrap().search = "theme".into();
    gui.settle();
    assert_eq!(corners(&gui), first, "{screen:?} while searching");
}

/// The theme editor closes only by its own buttons: a click on the backdrop, as when a color
/// picker is dismissed, or Escape keeps it open with its edits; and quitting keeps its colors.
#[test]
fn theme_editor_edits_survive_a_stray_click_and_quitting() {
    let mut gui = Gui::start("theme_editor_stray", None);
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.settle();
    gui.app
        .options_dlg
        .as_mut()
        .unwrap()
        .cfg
        .light_colors
        .ui
        .insert("accent".into(), "#123456".into());
    gui.settle();
    // A click in a corner of the window, on the backdrop.
    let corner = egui::pos2(4.0, gui.screen.y - 4.0);
    gui.click_at(corner);
    gui.settle();
    assert!(
        gui.shows_text(tr("theme.editor")),
        "a backdrop click keeps it open"
    );
    gui.app.take_theme_edits();
    assert!(gui.app.options_dlg.is_none());
    assert_eq!(
        gui.app
            .stored_cfg()
            .light_colors
            .ui
            .get("accent")
            .map(String::as_str),
        Some("#123456"),
        "quitting keeps the colors"
    );
}

/// Escape closes the theme editor like Cancel, unless a hex code is focused — then it leaves
/// the field first so an unread code is said rather than the whole edit dropped.
#[test]
fn theme_editor_escape_closes_like_cancel_after_leaving_a_hex_field() {
    let mut gui = Gui::start("theme_editor_escape", None);
    let original = gui.app.cfg.light_colors.ui.get("accent").cloned();
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.settle();
    gui.app
        .options_dlg
        .as_mut()
        .unwrap()
        .cfg
        .light_colors
        .ui
        .insert("accent".into(), "#123456".into());
    gui.settle();
    let hex = gui
        .widgets
        .iter()
        .find(|w| w.label.starts_with('#'))
        .map(|w| w.label.clone())
        .expect("a color field");
    gui.click(&hex);
    gui.settle();
    gui.key(CMD, Key::A);
    gui.type_text("#12");
    gui.settle();
    gui.key(Modifiers::NONE, Key::Escape);
    gui.settle();
    assert!(
        gui.shows_text(tr("theme.editor")),
        "Escape leaves the hex field first"
    );
    let bad = crate::ui::theme_file::ThemeError::BadColor {
        key: "ui.bar_background".into(),
        value: "#12".into(),
    };
    assert!(gui.shows_text(&bad.to_string()), "no message for #12");
    gui.key(Modifiers::NONE, Key::Escape);
    gui.settle();
    assert!(gui.app.options_dlg.is_none(), "Escape closes like Cancel");
    assert_eq!(
        gui.app.cfg.light_colors.ui.get("accent").cloned(),
        original,
        "Cancel puts the colors back"
    );
}

/// Options close with Escape but not with a click beside them, which would drop their draft and
/// the theme edits kept in it.
#[test]
fn options_keep_their_draft_after_a_click_beside_them() {
    let mut gui = Gui::start("options_backdrop", None);
    gui.app.open_options(OptTab::General);
    gui.app.options_dlg.as_mut().unwrap().cfg.tab_size = 8;
    gui.settle();
    gui.click_at(egui::pos2(4.0, gui.screen.y - 4.0));
    gui.settle();
    let d = gui.app.options_dlg.as_ref().expect("still open");
    assert_eq!(d.cfg.tab_size, 8);
    gui.key(Modifiers::NONE, Key::Escape);
    gui.settle();
    assert!(gui.app.options_dlg.is_none(), "Escape closes the options");
}

/// OK clicked while a hex code that can't be read is in its field keeps the editor open and says
/// so, rather than drop the code unsaid.
#[test]
fn theme_editor_ok_waits_for_an_unreadable_code() {
    let mut gui = Gui::start("theme_editor_ok_bad_code", None);
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.settle();
    let hex = gui
        .widgets
        .iter()
        .find(|w| w.label.starts_with('#'))
        .map(|w| w.label.clone())
        .expect("a color field");
    gui.click(&hex);
    gui.key(CMD, Key::A);
    gui.type_text("#12");
    gui.settle();
    gui.click(tr("btn.ok"));
    let bad = crate::ui::theme_file::ThemeError::BadColor {
        key: "ui.bar_background".into(),
        value: "#12".into(),
    };
    assert!(gui.shows_text(tr("theme.editor")), "the editor stays open");
    assert!(gui.shows_text(&bad.to_string()), "no message for #12");
    gui.click(tr("btn.ok"));
    assert!(gui.app.options_dlg.is_none(), "a second OK closes it");
}

/// A color's picker opens whole, inside the window, from a row high in the list and from the
/// lowest one shown: going down from the one, up from the other. (The picker cut off at the
/// bottom of the window, seen in the running program, did not happen here with egui's own
/// button: this checks where the picker opens, not that.)
#[test]
fn theme_color_pickers_open_whole_inside_the_window() {
    let mut gui = Gui::start("theme_color_pickers", None);
    gui.menu(&[tr("menu.view"), tr("view.theme"), tr("theme.edit")]);
    gui.settle();
    // The editor's preview opens animated, moving the centred dialog until it is done.
    gui.frames(3);
    // Closed, so that the list's first rows are high in the window.
    gui.click(tr("theme.preview"));
    gui.frames(20);
    let wells: Vec<Rect> = gui
        .widgets
        .iter()
        .filter(|w| w.role == accesskit::Role::ColorWell)
        .map(|w| w.rect)
        .collect();
    let top = *wells.first().expect("a color button");
    // A row high in the window, with room under it for the picker.
    assert!(top.bottom() + 450.0 < gui.screen.y, "{top:?}");
    let bottom = *wells
        .iter()
        .rfind(|r| r.bottom() < gui.screen.y - 80.0)
        .unwrap();
    let screen = Rect::from_min_size(Pos2::ZERO, gui.screen);
    let mut heights = Vec::new();
    for well in [top, bottom] {
        let before = popups(&gui);
        gui.click_at(well.center());
        gui.frames(3);
        let picker = *popups(&gui)
            .iter()
            .find(|r| !before.contains(r))
            .expect("the picker opens");
        assert!(screen.contains_rect(picker), "{picker:?} leaves the window");
        heights.push(picker.height());
        if well == bottom {
            assert!(
                picker.bottom() <= well.bottom() + 1.0,
                "{picker:?} goes up from {well:?}"
            );
        } else {
            assert!(
                picker.top() >= well.top() - 1.0,
                "{picker:?} goes down from {well:?}"
            );
        }
        gui.key(Modifiers::NONE, Key::Escape);
        gui.settle();
    }
    eprintln!("picker heights {heights:?}");
    assert!(
        heights[0] > 300.0 && (heights[0] - heights[1]).abs() < 1.0,
        "{heights:?}"
    );
}

/// Zoom In and Out change the code font by a point from the size in use, and Reset Zoom goes
/// back to the desktop's size rather than a fixed one.
#[test]
fn zoom_changes_the_code_font_and_reset_follows_the_desktop() {
    use crate::ui::system_fonts;
    let mut gui = Gui::start("zoom_code_font", None);
    let system = system_fonts::code().size;
    gui.app.run(Cmd::ZoomIn, &gui.ctx);
    assert_eq!(gui.app.cfg.code_font.size, system + 1.0);
    assert_eq!(gui.app.cfg.code_px(), system_fonts::pt_to_px(system + 1.0));
    gui.app.run(Cmd::ZoomOut, &gui.ctx);
    gui.app.run(Cmd::ZoomOut, &gui.ctx);
    assert_eq!(gui.app.cfg.code_font.size, system - 1.0);
    // The interface keeps its size.
    assert_eq!(gui.app.cfg.ui_font, crate::config::FontChoice::default());
    gui.app.run(Cmd::ZoomReset, &gui.ctx);
    assert_eq!(gui.app.cfg.code_font.size, 0.0);
    assert_eq!(gui.app.cfg.code_px(), system_fonts::pt_to_px(system));
    for _ in 0..100 {
        gui.app.run(Cmd::ZoomIn, &gui.ctx);
    }
    assert_eq!(
        gui.app.cfg.code_font.size,
        *crate::config::FontChoice::SIZES.end()
    );
    assert!(!gui.ctx.options(|o| o.zoom_with_keyboard));
}

/// A bigger interface font makes the text styles and controls bigger, keeping the proportions
/// of the type scale, while the code views keep their own size.
#[test]
fn the_interface_font_size_scales_text_and_controls() {
    use crate::ui::system_fonts;
    let mut gui = Gui::start("interface_font_size", None);
    gui.settle();
    let body = |gui: &Gui| gui.ctx.global_style().text_styles[&egui::TextStyle::Body].size;
    let control_height = |gui: &Gui| gui.ctx.global_style().spacing.interact_size.y;
    let (body_before, height_before) = (body(&gui), control_height(&gui));
    let code_before = gui.app.cfg.code_px();
    gui.app.cfg.ui_font.size = system_fonts::px_to_pt(21.0);
    gui.settle();
    assert!((body(&gui) - 21.0).abs() < 0.01, "{}", body(&gui));
    let heading = gui.ctx.global_style().text_styles[&egui::TextStyle::Heading].size;
    assert!((heading / body(&gui) - 20.0 / 14.0).abs() < 0.01);
    assert!(control_height(&gui) >= height_before + 21.0 - body_before);
    assert_eq!(gui.app.cfg.code_px(), code_before);
    // Back to the desktop's size, controls are as before.
    gui.app.cfg.ui_font.size = 0.0;
    gui.settle();
    assert_eq!(
        (body(&gui), control_height(&gui)),
        (body_before, height_before)
    );
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// A zoom while Options is open shows at once and is kept by OK, as Options' own settings are
/// those shown and saved.
#[test]
fn zoom_while_options_are_open_is_kept() {
    use crate::ui::system_fonts;
    let mut gui = Gui::start("zoom_with_options", None);
    gui.app.open_options(OptTab::General);
    gui.settle();
    let system = system_fonts::code().size;
    gui.app.run(Cmd::ZoomIn, &gui.ctx);
    let draft = |gui: &Gui| gui.app.options_dlg.as_ref().unwrap().cfg.code_font.size;
    assert_eq!(draft(&gui), system + 1.0);
    gui.click(tr("btn.ok"));
    assert!(gui.app.options_dlg.is_none());
    assert_eq!(gui.app.cfg.code_font.size, system + 1.0);
    // Reset Zoom too.
    gui.app.open_options(OptTab::General);
    gui.settle();
    gui.app.run(Cmd::ZoomReset, &gui.ctx);
    assert_eq!(draft(&gui), 0.0);
    gui.click(tr("btn.ok"));
    assert_eq!(gui.app.cfg.code_font.size, 0.0);
}

#[test]
fn code_font_size_is_previewed_and_cancelled_or_applied() {
    let mut gui = Gui::start("code_font_preview", None);
    let original = gui.app.cfg.code_font.clone();
    gui.app.open_options(OptTab::General);
    gui.app.options_dlg.as_mut().unwrap().cfg.code_font.size = 30.0;
    gui.settle();
    assert_eq!(gui.app.content_config().code_font.size, 30.0);
    assert_eq!(gui.app.cfg.code_font, original);
    gui.click(tr("btn.cancel"));
    assert_eq!(gui.app.content_config().code_font, original);

    gui.app.open_options(OptTab::General);
    gui.app.options_dlg.as_mut().unwrap().cfg.code_font.size = 30.0;
    gui.settle();
    gui.click(tr("btn.ok"));
    assert_eq!(gui.app.content_config().code_font.size, 30.0);
    assert_eq!(gui.app.cfg.code_font.size, 30.0);
}

/// The parts of a workspace are as high as the density in use says (section 12 of the design
/// system): toolbar buttons, tabs, folder and table rows and the status bar.
#[test]
fn each_density_sets_the_heights_of_toolbars_tabs_rows_and_the_status_bar() {
    // Compact, then comfortable: toolbar button, tab, folder, table and tree rows, status bar.
    for (compact, [button, tab, folder_row, table_row, tree_row, status]) in [
        (true, [26.0, 30.0, 24.0, 24.0, 22.0, 22.0]),
        (false, [32.0, 36.0, 30.0, 32.0, 28.0, 28.0]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        write(
            d,
            &[
                ("left/a.txt", "a\n"),
                ("left/b.txt", "b\n"),
                ("right/a.txt", "a\n"),
                ("right/b.txt", "x\n"),
                ("l.csv", "id,name\n1,a\n2,b\n3,c\n"),
                ("r.csv", "id,name\n1,a\n2,x\n3,c\n"),
                ("l.xml", "<root><alpha>1</alpha><beta>2</beta></root>"),
                ("r.xml", "<root><alpha>1</alpha><beta>9</beta></root>"),
            ],
        );
        let cfg = Config {
            compact_density: compact,
            language: "en".into(),
            ..Config::default()
        };
        let mut gui = Gui::with_config(
            "density_heights",
            cfg,
            compare_folders(&[d.join("left"), d.join("right")]),
        );
        gui.settle();
        let near = |what: &str, got: f32, want: f32| {
            assert!(
                (got - want).abs() < 0.6,
                "compact {compact}: {what} {got}, not {want}"
            );
        };
        let top = |gui: &Gui, label: &str| gui.widget(label).rect.top();
        near(
            "folder row",
            top(&gui, "b.txt") - top(&gui, "a.txt"),
            folder_row,
        );
        near("tab", gui.widget("left ↔ right").rect.height(), tab);
        near(
            "toolbar button",
            gui.widget("Refresh").rect.height(),
            button,
        );
        // The status bar's text sits in its middle, at the window's foot.
        let ready = gui.widget("English").rect.center().y;
        // Measured by its text, whose box is centered to within a point.
        let bar = 2.0 * (gui.screen.y - ready);
        assert!(
            (bar - status).abs() <= 1.0,
            "compact {compact}: status bar {bar}, not {status}"
        );
        gui.app
            .open(compare(&[d.join("l.csv"), d.join("r.csv")]).unwrap());
        gui.settle();
        gui.click(tr("view.mode_table"));
        gui.settle();
        // The record numbers of rows 2 and 3, in the table's first column.
        let at = |label: &str| {
            let first = gui.widget("1").rect.left();
            gui.widgets
                .iter()
                .find(|w| w.label == label && (w.rect.left() - first).abs() < 0.5)
                .map(|w| w.rect.top())
                .unwrap_or_else(|| panic!("no row {label}"))
        };
        let (two, three) = (at("2"), at("3"));
        near("table row", three - two, table_row);
        gui.app
            .open(compare(&[d.join("l.xml"), d.join("r.xml")]).unwrap());
        gui.settle();
        gui.click(tr("view.mode_tree"));
        gui.settle();
        let row = |label: &str| {
            gui.widgets
                .iter()
                .find(|w| w.role == accesskit::Role::ListItem && w.label.contains(label))
                .map(|w| w.rect.top())
                .unwrap_or_else(|| panic!("no tree row {label}: {}", gui.describe()))
        };
        near("tree row", row("<alpha>") - row("<root>"), tree_row);
        // In focus mode the status bar holds the way out, a toolbar button, whole.
        gui.app.toggle_focus_diff();
        gui.settle();
        let out = gui.widget(&widgets::with_key(
            tr("cmd.focus_diff_tip"),
            Cmd::FocusDiff.key(),
        ));
        near("focus mode's button", out.rect.height(), button);
        assert!(
            out.rect.bottom() <= gui.screen.y && out.rect.top() >= gui.screen.y - button - 8.0,
            "compact {compact}: {:?}",
            out.rect
        );
    }
}

/// A toolbar too narrow for its groups keeps one row: those that don't fit are in a menu behind
/// a More button at its end, whose tools work as on the row, and which Escape closes.
#[test]
fn a_narrow_toolbar_puts_the_groups_that_dont_fit_in_a_more_menu() {
    use crate::ui::commands::Cmd;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "one\ntwo\nthree\n"),
            ("b.txt", "one\nTWO\nthree\n"),
        ],
    );
    let mut cfg = config();
    cfg.language = "en".into();
    let mut gui = Gui::with_config(
        "toolbar_overflow",
        cfg,
        compare(&[d.join("a.txt"), d.join("b.txt")]),
    );
    gui.settle();
    let more = tr("toolbar.more");
    let undo = widgets::with_key(tr("cmd.undo"), Cmd::Undo.key());
    assert!(!gui.shows(more), "all fit at {:?}", gui.screen);
    let next = widgets::with_key(tr("cmd.next_diff"), Cmd::NextDiff.key());
    assert!((gui.widget(&undo).rect.center().y - gui.widget(&next).rect.center().y).abs() < 4.0);
    gui.screen = egui::vec2(640.0, 600.0);
    gui.frames(6);
    let button = gui.widget(more).rect;
    assert!(
        (button.center().y - gui.widget(&next).rect.center().y).abs() <= 0.5,
        "on the toolbar's row: {button:?}"
    );
    assert!(button.right() <= gui.screen.x, "{button:?}");
    assert!(!gui.shows(&undo), "in the closed menu: {}", gui.describe());
    gui.click(more);
    gui.frames(2);
    let item = gui.widget(&undo).rect;
    assert!(item.top() > button.bottom(), "below the button: {item:?}");
    let tip = Cmd::ToggleWrap.tip();
    let wrap = tip
        .rsplit_once("  (")
        .map_or(tip.as_str(), |(name, _)| name);
    assert_ne!(gui.widget(wrap).toggled, Some(accesskit::Toggled::True));
    gui.click(wrap);
    gui.frames(2);
    assert_eq!(
        gui.widget(wrap).toggled,
        Some(accesskit::Toggled::True),
        "clicked in the menu, which stays open: {}",
        gui.describe()
    );
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert!(!gui.shows(&undo), "Escape closes it");
    assert_eq!(gui.app.tabs.len(), 1, "and not the tab");
    // The status bar below has controls too.
    let status = gui.screen.y - 40.0;
    // The keyboard, in the menu when it closes, comes back to the button.
    gui.click(more);
    gui.frames(2);
    let focused = |gui: &Gui| {
        gui.ctx
            .memory(|m| m.focused())
            .and_then(|f| gui.ctx.read_response(f))
            .map(|r| r.rect)
    };
    let mut tabs = 0;
    while focused(&gui).is_none_or(|r| r.top() <= button.bottom() || r.top() > status) {
        tabs += 1;
        assert!(tabs < 60, "Tab never reached the menu");
        gui.key(Modifiers::NONE, Key::Tab);
        gui.frames(1);
    }
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(2);
    assert_eq!(
        focused(&gui),
        Some(gui.widget(more).rect),
        "the More button has the keyboard"
    );
    // A click outside, with the keyboard in the menu, leaves the keyboard to what was clicked.
    gui.click(more);
    gui.frames(2);
    while focused(&gui).is_none_or(|r| r.top() <= button.bottom() || r.top() > status) {
        gui.key(Modifiers::NONE, Key::Tab);
        gui.frames(1);
    }
    gui.click(&next);
    gui.frames(2);
    assert!(!gui.shows(&undo), "the click closes it");
    assert_ne!(
        focused(&gui),
        Some(gui.widget(more).rect),
        "the More button doesn't take the keyboard"
    );
}

/// The side panel of a folder compare is open, and as wide, in the next folder compare as it
/// was left in the one before: what is remembered belongs to the kind of view, not one tab.
#[test]
fn a_folder_compares_side_panel_opens_as_wide_as_it_was_left() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("l/a.txt", "one\n"), ("r/a.txt", "two\n")]);
    let mut cfg = config();
    cfg.language = "en".into();
    let mut gui = Gui::with_config(
        "remembered_panels",
        cfg,
        compare(&[d.join("l"), d.join("r")]),
    );
    gui.settle();
    let toggle = tr("drawer.toggle");
    let open = |gui: &Gui| gui.widget(toggle).toggled == Some(accesskit::Toggled::True);
    assert!(!open(&gui));
    gui.click(toggle);
    gui.settle();
    assert!(open(&gui));
    // The panel's tab picker, which moves with its left edge.
    let picker = |gui: &Gui| gui.widget(tr("workspace.title")).rect;
    let before = picker(&gui);
    // The panel's left edge, the picker's less the panel's margin.
    let edge = Pos2::new(
        before.left() - theme::space::LG as f32 + 1.0,
        before.bottom() + 60.0,
    );
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    gui.events.push(Event::PointerMoved(edge));
    gui.frame();
    gui.events.push(button(edge, true));
    gui.frame();
    for step in 1..=8 {
        gui.events.push(Event::PointerMoved(
            edge - egui::vec2(10.0 * step as f32, 0.0),
        ));
        gui.frame();
    }
    gui.events.push(button(edge - egui::vec2(80.0, 0.0), false));
    gui.settle();
    let wider = picker(&gui);
    assert!(
        (60.0..=100.0).contains(&(before.left() - wider.left())),
        "{before:?} → {wider:?}"
    );

    gui.app.open(compare(&[d.join("l"), d.join("r")]).unwrap());
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 2);
    assert!(open(&gui), "open in the next folder compare");
    assert!(
        (picker(&gui).left() - wider.left()).abs() < 1.0,
        "and as wide"
    );
}

/// The files being compared take most of the window: the bars above and below them, at the
/// default density, leave them at least these shares of its height, in a default window, a
/// smaller one and the smallest tested.
#[test]
fn the_comparison_takes_most_of_the_window() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.txt", "one\ntwo\n"),
            ("b.txt", "one\nTWO\n"),
            ("base.txt", "one\n2\n"),
        ],
    );
    std::fs::write(d.join("a.bin"), [0_u8; 64]).unwrap();
    std::fs::write(d.join("b.bin"), [1_u8; 64]).unwrap();
    let text = tr("help.text_compare");
    let views = [
        (
            "canvas_text",
            compare(&[d.join("a.txt"), d.join("b.txt")]),
            text,
        ),
        (
            "canvas_merge",
            compare(&[d.join("a.txt"), d.join("base.txt"), d.join("b.txt")]),
            text,
        ),
        (
            "canvas_binary",
            compare(&[d.join("a.bin"), d.join("b.bin")]),
            tr("help.binary_compare"),
        ),
    ];
    let sizes = [
        (egui::vec2(1280.0, 820.0), 0.65),
        (egui::vec2(960.0, 640.0), 0.55),
        (egui::vec2(800.0, 480.0), 0.42),
    ];
    let mut found = Vec::new();
    for (name, open, body) in views {
        let mut gui = Gui::start(name, open);
        gui.settle();
        for (size, least) in sizes {
            gui.screen = size;
            gui.frames(4);
            let share = gui.widget(body).rect.height() / size.y;
            if share < least {
                found.push(format!(
                    "{name} {size:?}: {share:.2} of the height, under {least}"
                ));
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// The cell details below a table fold away and back, and the next table opens as they were
/// left.
#[test]
fn a_tables_cell_details_fold_away_and_stay_folded() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.csv", "id,name\n1,one\n2,two\n"),
            ("b.csv", "id,name\n1,one\n2,TWO\n"),
        ],
    );
    let mut cfg = config();
    cfg.language = "en".into();
    let mut gui = Gui::with_config(
        "cell_details_fold",
        cfg,
        compare(&[d.join("a.csv"), d.join("b.csv")]),
    );
    gui.settle();
    gui.click(tr("view.mode_table"));
    gui.settle();
    let (hide, show) = (
        tr("analysis.tree_details_hide"),
        tr("analysis.tree_details_show"),
    );
    let table = |gui: &Gui| {
        gui.widgets
            .iter()
            .filter(|w| w.label == "2")
            .map(|w| w.rect.bottom())
            .fold(0.0_f32, f32::max)
    };
    let pane_top = gui.widget(hide).rect.top();
    gui.click(hide);
    gui.settle();
    assert!(gui.shows(show) && !gui.shows(hide), "{}", gui.describe());
    assert!(
        gui.widget(show).rect.top() > pane_top + 20.0,
        "folded to its heading"
    );
    assert!(table(&gui) > 0.0);

    gui.app
        .open(compare(&[d.join("a.csv"), d.join("b.csv")]).unwrap());
    gui.settle();
    gui.click(tr("view.mode_table"));
    gui.settle();
    assert!(
        gui.shows(show) && !gui.shows(hide),
        "the next table opens folded"
    );
    gui.click(show);
    gui.settle();
    assert!(gui.shows(hide), "and shows them again");
}

/// Every control on a comparison's toolbar is centered on the same line, whatever group it is
/// in and at either density: a wrapping row once let each group sit a little lower than the
/// one before it, and in compact density a control taller than the buttons did the same.
#[test]
fn toolbar_controls_share_one_center_line() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "one\ntwo\nthree\n"),
            ("right/a.txt", "one\n2\n3\n"),
            ("right/b.txt", "new\n"),
        ],
    );
    for (name, shade) in [("a.png", 10u8), ("b.png", 200)] {
        image::RgbaImage::from_pixel(4, 4, image::Rgba([shade, 0, 0, 255]))
            .save(d.join(name))
            .unwrap();
    }
    let views: [(&'static str, Vec<PathBuf>, &str); 3] = [
        (
            "toolbar_line_folders",
            vec![d.join("left"), d.join("right")],
            tr("cmd.refresh"),
        ),
        (
            "toolbar_line_images",
            vec![d.join("a.png"), d.join("b.png")],
            tr("img.side_by_side"),
        ),
        (
            "toolbar_line_text",
            vec![d.join("left/a.txt"), d.join("right/a.txt")],
            tr("btn.export_html"),
        ),
    ];
    use accesskit::Role;
    for compact in [false, true] {
        for (name, paths, anchor) in &views {
            let name: &'static str = if compact {
                Box::leak(format!("{name}_compact").into_boxed_str())
            } else {
                name
            };
            let mut cfg = config();
            cfg.compact_density = compact;
            let mut gui = Gui::with_config(name, cfg, compare(paths));
            gui.settle();
            let anchor = *anchor;
            let line = gui.widget(anchor).rect.center().y;
            let off: Vec<(String, f32)> = gui
                .widgets
                .iter()
                .filter(|w| matches!(w.role, Role::Button | Role::CheckBox | Role::RadioButton))
                .map(|w| (w.label.clone(), w.rect.center().y))
                .filter(|(_, y)| (y - line).abs() < 12.0 && (y - line).abs() > 0.5)
                .collect();
            let on = gui
                .widgets
                .iter()
                .filter(|w| matches!(w.role, Role::Button | Role::CheckBox | Role::RadioButton))
                .filter(|w| (w.rect.center().y - line).abs() <= 0.5)
                .count();
            assert!(on >= 5, "{name}: {}", gui.describe());
            assert!(off.is_empty(), "{name}: off the line {line}: {off:?}");
        }
    }
}

/// An image compare's comparison options open, from the toolbar's row and from its More menu
/// when the window is narrow, and stay open while used.
#[test]
fn image_comparison_options_open_from_the_row_and_the_more_menu() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    for (name, shade) in [("a.png", 10u8), ("b.png", 200)] {
        image::RgbaImage::from_pixel(4, 4, image::Rgba([shade, 0, 0, 255]))
            .save(d.join(name))
            .unwrap();
    }
    let mut cfg = config();
    cfg.language = "en".into();
    let mut gui = Gui::with_config(
        "image_options",
        cfg,
        compare(&[d.join("a.png"), d.join("b.png")]),
    );
    gui.settle();
    gui.click(tr("img.advanced"));
    gui.frames(3);
    assert!(gui.shows(tr("img.threshold")), "{}", gui.describe());
    gui.key(Modifiers::NONE, Key::Escape);
    gui.frames(3);
    assert!(!gui.shows(tr("img.threshold")));

    gui.screen = egui::vec2(600.0, 600.0);
    gui.frames(6);
    assert!(!gui.shows(tr("img.advanced")), "in the closed More menu");
    gui.click(tr("toolbar.more"));
    gui.frames(3);
    gui.click(tr("img.advanced"));
    gui.frames(3);
    let field = gui.widget(tr("img.threshold")).rect;
    gui.click_at(field.center());
    gui.frames(3);
    assert!(gui.shows(tr("img.threshold")), "{}", gui.describe());
}

/// The start page's buttons sit on the line of what is beside them: Compare and More options,
/// and the recent list's Clear and its heading.
#[test]
fn the_start_pages_buttons_line_up_with_what_is_beside_them() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let cfg = Config {
        recent_compares: vec![vec![
            d.join("a").display().to_string(),
            d.join("b").display().to_string(),
        ]],
        ..config()
    };
    let mut gui = Gui::with_config("start_lines", cfg, None);
    gui.settle();
    let center = |gui: &Gui, label: &str| gui.widget(label).rect.center().y;
    let compare = center(&gui, tr("btn.compare"));
    let more = center(&gui, tr("start.more_options"));
    assert!((compare - more).abs() <= 0.5, "{compare} {more}");
    let heading = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::Label && w.label == tr("label.recent"))
        .map(|w| w.rect.center().y)
        .expect("the recent list's heading");
    let clear = center(&gui, tr("menu.clear_recent"));
    assert!((heading - clear).abs() <= 1.0, "{heading} {clear}");
    // The toast saying so: its text, Undo and Close on one line.
    gui.click(tr("menu.clear_recent"));
    gui.frames(3);
    let said = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::Label && w.label == tr("msg.recent_cleared"))
        .map(|w| w.rect.center().y)
        .expect("the toast");
    for button in [tr("cmd.undo"), tr("btn.close")] {
        let y = gui
            .widgets
            .iter()
            .filter(|w| w.role == accesskit::Role::Button && w.label == button)
            .map(|w| w.rect.center().y)
            .min_by(|a, b| (a - said).abs().total_cmp(&(b - said).abs()))
            .unwrap();
        assert!((y - said).abs() <= 1.0, "{button}: {y} against {said}");
    }
}

/// Top of the docked preview strip, under the folder list.
///
/// Uses *Open in tab*: the path label may be truncated or nested (`config/deploy.yaml`), and
/// the difference counter is announced as “Difference n of m”, not the painted “n / m”.
fn dock_strip_top(gui: &Gui, _rel: &str) -> f32 {
    gui.widgets
        .iter()
        .filter(|w| named(w, tr("dock.open_tab")))
        .map(|w| w.rect.top())
        .fold(f32::MIN, f32::max)
}

/// Opens the folder comparison of `left/a.txt` and `right/a.txt` (and `extra`) with the file
/// compare docked below the list, and waits until `a.txt` shows in it.
fn docked_preview(
    name: &'static str,
    cfg: Config,
    extra: &[(&str, &str)],
) -> (Gui, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[("left/a.txt", "1\nx\n3\n"), ("right/a.txt", "1\nX\n3\n")],
    );
    write(d, extra);
    let cfg = Config {
        folder_file_pane: true,
        ..cfg
    };
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config(name, cfg, compare_folders(&roots));
    gui.settle();
    gui.click("a.txt");
    gui.wait_until(
        "the preview",
        |gui| matches!(&gui.app.tabs[0].content, Content::Folder(f) if f.docked().is_some()),
    );
    gui.frames(4);
    (gui, dir)
}

#[test]
fn the_docked_preview_says_it_is_read_only_and_offers_nothing_that_would_change_the_files() {
    let (mut gui, _dir) = docked_preview("docked_read_only", config(), &[]);
    let list_row = gui.widget("a.txt").rect.top();
    // The strip's path is the primary label (no separate "Preview" title).
    let header = gui
        .widgets
        .iter()
        .filter(|w| w.label == "a.txt")
        .map(|w| w.rect)
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("dock path");
    assert!(header.top() > list_row, "the strip is under the list");
    assert!(gui.shows(tr("dock.open_tab")));
    // Scan strip: path, difference counter (spoken as “Difference n of m”), previous / next.
    let counter = trf("msg.diff_of", &[("n", "1".into()), ("total", "1".into())]);
    assert!(gui.shows(&counter), "{}", gui.describe());
    assert!(gui.shows(tr(Cmd::PrevDiff.label())), "{}", gui.describe());
    assert!(gui.shows(tr(Cmd::NextDiff.label())), "{}", gui.describe());
    // Nothing is offered that a preview cannot do, not even disabled: no copying, merging or
    // editing, no lock to open, no line-ending choice, no difference toolbar under the strip.
    let below = |gui: &Gui, label: &str| {
        gui.widgets
            .iter()
            .any(|w| named(w, label) && w.rect.top() > header.top() + 2.0)
    };
    for label in [
        tr(Cmd::CopyRight.label()),
        tr(Cmd::Undo.label()),
        tr("tip.eol"),
    ] {
        assert!(
            !below(&gui, label),
            "{label:?} in the preview\n{}",
            gui.describe()
        );
    }
    assert!(
        !gui.widgets
            .iter()
            .any(|w| w.role == accesskit::Role::CheckBox
                && w.rect.top() > header.top()
                && w.label.contains(tr("label.read_only"))),
        "a lock in the preview"
    );
    // Its line ending is still said, only not as a choice.
    assert!(gui.shows("LF"), "{}", gui.describe());
    // Its lines' menu offers what reads them, nothing that would change them.
    let text = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::Document && w.rect.top() > header.top())
        .unwrap_or_else(|| panic!("no text\n{}", gui.describe()))
        .rect;
    let pos = egui::pos2(text.left() + 200.0, text.top() + 30.0);
    // The folder toolbar has copy buttons of its own; the menu must add none.
    let keys = [
        "cmd.copy_right",
        "cmd.copy_left",
        "cmd.edit_line",
        "cmd.delete_line",
    ];
    let count = |gui: &Gui, key: &'static str| {
        gui.widgets
            .iter()
            .filter(|w| w.label.contains(tr(key)))
            .count()
    };
    let before: Vec<usize> = keys.iter().map(|k| count(&gui, k)).collect();
    gui.events.push(Event::PointerMoved(pos));
    gui.frame();
    for pressed in [true, false] {
        gui.events.push(Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        gui.frame();
    }
    gui.settle();
    assert!(
        gui.shows(tr("cmd.copy_text")),
        "no menu\n{}",
        gui.describe()
    );
    for (key, before) in keys.iter().zip(before) {
        assert_eq!(count(&gui, key), before, "{key} in the preview's menu");
    }
}

#[test]
fn a_three_way_preview_still_steps_through_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "1\nL\n3\n"),
            ("base/a.txt", "1\nB\n3\n"),
            ("right/a.txt", "1\nR\n3\n"),
        ],
    );
    let cfg = Config {
        folder_file_pane: true,
        ..config()
    };
    let roots = [d.join("left"), d.join("base"), d.join("right")];
    let mut gui = Gui::with_config("docked_three_way", cfg, compare_folders(&roots));
    gui.settle();
    gui.click("a.txt");
    gui.wait_until(
        "the preview",
        |gui| matches!(&gui.app.tabs[0].content, Content::Folder(f) if f.docked().is_some()),
    );
    gui.frames(4);
    let header = gui
        .widgets
        .iter()
        .filter(|w| w.label == "a.txt")
        .map(|w| w.rect.top())
        .fold(f32::MIN, f32::max);
    let below = |label: &str| {
        gui.widgets
            .iter()
            .any(|w| named(w, label) && w.rect.top() > header + 2.0)
    };
    // The scan strip has previous / next differences; conflict keys still work from the
    // folder compare. Nothing under the strip resolves or saves a merge.
    assert!(gui.shows(tr("dock.open_tab")), "{}", gui.describe());
    assert!(gui.shows(tr(Cmd::PrevDiff.label())), "{}", gui.describe());
    assert!(gui.shows(tr(Cmd::NextDiff.label())), "{}", gui.describe());
    assert!(!below(tr(Cmd::CopyRight.label())));
    assert!(!below(tr(Cmd::NextConflict.label())));
    assert!(!below(tr("merge.next_conflict")));
    assert!(!below(tr("merge.save_draft")));
    assert!(!below(tr("merge.finalize")));
}

#[test]
fn arrow_keys_still_step_the_folder_list_when_a_binary_file_is_previewed() {
    // A binary preview used to consume Up/Down for its hex cursor, trapping the list on that
    // file. Text previews already leave those keys to the folder list.
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "a\n"),
            ("right/a.txt", "A\n"),
            ("left/z.txt", "z\n"),
            ("right/z.txt", "Z\n"),
        ],
    );
    std::fs::write(d.join("left/b.bin"), [0u8, 1, 2, 3]).unwrap();
    std::fs::write(d.join("right/b.bin"), [0u8, 1, 2, 9]).unwrap();
    let cfg = Config {
        folder_file_pane: true,
        tree_mode: false,
        ..config()
    };
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("docked_binary_arrows", cfg, compare_folders(&roots));
    gui.settle();
    let docked = |gui: &Gui| match &gui.app.tabs[0].content {
        Content::Folder(f) => f.docked().map(|(rel, _)| rel),
        _ => None,
    };
    let wait_for = |gui: &mut Gui, rel: &str| {
        gui.wait_until(rel, |gui| docked(gui).as_deref() == Some(rel));
        gui.frames(2);
    };
    gui.click("a.txt");
    wait_for(&mut gui, "a.txt");
    gui.key(Modifiers::NONE, Key::ArrowDown);
    wait_for(&mut gui, "b.bin");
    // Click the hex body so focus is there, as a user scanning would after looking at bytes.
    if let Some(body) = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::Document && w.rect.top() > 200.0)
    {
        gui.click_at(body.rect.center());
        gui.frames(2);
    }
    gui.key(Modifiers::NONE, Key::ArrowDown);
    wait_for(&mut gui, "z.txt");
    gui.key(Modifiers::NONE, Key::ArrowUp);
    wait_for(&mut gui, "b.bin");
    gui.key(Modifiers::NONE, Key::ArrowUp);
    wait_for(&mut gui, "a.txt");
}

#[test]
fn the_docked_preview_maximizes_restores_and_opens_in_a_tab() {
    let (mut gui, _dir) = docked_preview("docked_maximize", config(), &[]);
    let row = |gui: &Gui| {
        gui.widgets
            .iter()
            .filter(|w| w.label == "a.txt")
            .map(|w| w.rect.top())
            .fold(f32::MAX, f32::min)
    };
    let strip_path = |gui: &Gui| {
        gui.widgets
            .iter()
            .filter(|w| w.label == "a.txt")
            .map(|w| w.rect)
            .max_by(|a, b| a.top().total_cmp(&b.top()))
            .expect("dock path")
    };
    let list_row = row(&gui);
    let strip = strip_path(&gui).top();
    // Double-click the path to maximize; the scan strip has no separate maximize button.
    let path = strip_path(&gui).center();
    gui.time += 1.0; // So that the click that opened the preview is not one of the two.
    for pressed in [true, false, true, false] {
        gui.events.push(Event::PointerButton {
            pos: path,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        gui.frame();
    }
    gui.frames(4);
    // The list is gone: the strip is at the top of the view.
    let max_strip = strip_path(&gui).top();
    assert!(max_strip < strip - 100.0, "{max_strip} vs {strip}");
    assert!(row(&gui) >= max_strip - 4.0, "the list row still shows");
    gui.click(tr("dock.restore"));
    gui.frames(4);
    assert!((row(&gui) - list_row).abs() < 1.0);
    assert!((strip_path(&gui).top() - strip).abs() < 1.0);
    // Open in tab compares the file in a tab of its own, as Enter does.
    gui.click(tr("dock.open_tab"));
    gui.frames(4);
    assert_eq!(gui.app.tabs.len(), 2);
    assert!(matches!(
        gui.app.tabs[gui.app.active].content,
        Content::Text(_)
    ));
}

#[test]
fn the_docked_preview_keeps_its_share_of_the_view_when_the_window_changes() {
    let (mut gui, _dir) = docked_preview("docked_ratio", config(), &[]);
    let splitter = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::Splitter && w.rect.top() > 300.0)
        .unwrap_or_else(|| panic!("no splitter\n{}", gui.describe()))
        .rect;
    let bottom = gui.screen.y;
    let was = bottom - dock_strip_top(&gui, "a.txt");
    // Dragged up, it takes more of the view.
    let from = splitter.center();
    let to = from - egui::vec2(0.0, 120.0);
    gui.events.push(Event::PointerMoved(from));
    gui.frame();
    gui.events.push(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    gui.frame();
    for k in 1..=6 {
        gui.events
            .push(Event::PointerMoved(from + (to - from) * (k as f32 / 6.0)));
        gui.frame();
    }
    gui.events.push(Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    gui.frames(4);
    let dock = bottom - dock_strip_top(&gui, "a.txt");
    assert!(dock > was + 100.0, "{was} then {dock}");
    let before = dock_strip_top(&gui, "a.txt") / gui.screen.y;
    // A shorter window gives it the same share, not the same height.
    gui.screen = egui::vec2(SCREEN.x, 640.0);
    gui.frames(6);
    let after = dock_strip_top(&gui, "a.txt") / gui.screen.y;
    assert!((after - before).abs() < 0.06, "{before} then {after}");
    // A window too short for that share squeezes it, but does not make it the one kept.
    // The share is kept for the next run, as egui keeps what it persists.
    let rid = crate::ui::widgets::remembered("folder_file_pane").with("ratio");
    let kept = |gui: &Gui| gui.ctx.data_mut(|d| d.get_persisted::<f32>(rid));
    let share = kept(&gui).expect("the share is kept");
    gui.screen = egui::vec2(SCREEN.x, 380.0);
    gui.frames(6);
    gui.screen = SCREEN;
    gui.frames(6);
    assert_eq!(kept(&gui), Some(share));
    let back = dock_strip_top(&gui, "a.txt") / gui.screen.y;
    assert!((back - before).abs() < 0.01, "{before} then {back}");
}

#[test]
fn the_docked_strip_keeps_its_controls_when_the_path_is_long() {
    // A deep relative path must truncate; Prev / Next / Open in tab keep usable width.
    let deep = "vendor/third_party/packages/very_long_component_name/src/internal/handlers";
    let rel = format!("{deep}/config.yaml");
    let (mut gui, _dir) = docked_preview(
        "docked_long_path",
        config(),
        &[
            (&format!("left/{rel}"), "1\nx\n3\n"),
            (&format!("right/{rel}"), "1\nX\n3\n"),
        ],
    );
    gui.click("Expand vendor");
    gui.settle();
    // Expand each folder segment until the file row is selectable.
    for part in deep.split('/') {
        let expand = format!("Expand {part}");
        if gui.widgets.iter().any(|w| named(w, &expand)) {
            gui.click(&expand);
            gui.settle();
        }
    }
    gui.click("config.yaml");
    gui.wait_until("docked long path", |gui| {
        matches!(&gui.app.tabs[0].content, Content::Folder(f) if f.docked().is_some())
            && gui.shows(tr("dock.open_tab"))
    });
    gui.frames(4);
    let min_w = 18.0;
    for label in [
        tr("dock.open_tab"),
        tr(Cmd::PrevDiff.label()),
        tr(Cmd::NextDiff.label()),
    ] {
        let w = gui
            .widgets
            .iter()
            .filter(|w| named(w, label))
            .map(|w| w.rect.width())
            .fold(0.0_f32, f32::max);
        assert!(
            w >= min_w,
            "{label} clipped to {w:.1}px with a long dock path\n{}",
            gui.describe()
        );
    }
}

#[test]
fn folder_modified_badge_uses_room_without_crowding_the_narrow_layout() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[("left/a.txt", "left"), ("right/a.txt", "right")],
    );
    let roots = [dir.path().join("left"), dir.path().join("right")];
    for (root, secs) in roots.iter().zip([1_700_001_001, 1_701_001_001]) {
        std::fs::File::options()
            .write(true)
            .open(root.join("a.txt"))
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs)),
            )
            .unwrap();
    }
    let mut cfg = config();
    cfg.folder_columns.modified = true;
    let mut gui = Gui::with_config("folder_modified_badge", cfg, None);
    gui.screen.x = 950.0;
    gui.app.open(compare_folders(&roots).unwrap());
    gui.settle();
    let badge = trf("folder.newer", &[("side", side_name(1, 2).into())]);
    assert!(
        gui.shapes.iter().any(|shape| {
            let egui::Shape::Text(text) = &shape.shape else {
                return false;
            };
            text.galley.text() == badge
                && !text.galley.elided
                && shape
                    .clip_rect
                    .contains_rect(text.galley.rect.translate(text.pos.to_vec2()))
        }),
        "{badge} should fit in the Modified column"
    );
    gui.screen.x = 640.0;
    gui.settle();
    assert!(gui.widget(tr("col.ext")).rect.right() <= gui.screen.x);
}

#[test]
fn folder_change_statistics_show_measured_percent_and_hide_with_column() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("left/a.txt", "same\nold\n"),
            ("right/a.txt", "same\nnew\n"),
            ("left/b.txt", "same\n"),
            ("right/b.txt", "same\n"),
        ],
    );
    let roots = [dir.path().join("left"), dir.path().join("right")];
    let mut cfg = config();
    cfg.folder_file_pane = false;
    let mut gui = Gui::with_config("folder_change_statistics", cfg, compare_folders(&roots));
    gui.settle();
    assert!(gui.shows(tr("col.changes")));
    assert!(gui.shows("50%"), "{}", gui.describe());
    gui.app.cfg.folder_columns.changes = false;
    gui.frames(4);
    assert!(!gui.shows(tr("col.changes")));
    assert!(!gui.shows("50%"));
}

#[test]
fn folder_statistics_numeric_filter_calculates_hidden_unknown_rows() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("left/half.txt", "same\nold\n"),
            ("right/half.txt", "same\nnew\n"),
            ("left/full.txt", "old\n"),
            ("right/full.txt", "new\n"),
        ],
    );
    let roots = [dir.path().join("left"), dir.path().join("right")];
    let mut cfg = config();
    cfg.folder_file_pane = false;
    cfg.folder_columns.change_filter = crate::config::ChangeFilter::Range { min: 40, max: 60 };
    let mut gui = Gui::with_config("folder_stats_numeric_filter", cfg, compare_folders(&roots));
    gui.wait_until("50% match", |gui| gui.shows("50%"));
    assert!(gui.shows("half.txt"));
    assert!(!gui.shows("full.txt"));
}

#[test]
fn folder_statistics_folder_percentage_uses_total_changed_lines() {
    let dir = tempfile::tempdir().unwrap();
    let left = format!("old\n{}", "same\n".repeat(7));
    let right = format!("new\n{}", "same\n".repeat(7));
    let unchanged = "identical\n".repeat(11);
    write(
        dir.path(),
        &[
            ("left/sub/large.txt", &left),
            ("right/sub/large.txt", &right),
            ("left/sub/small.txt", "old\n"),
            ("right/sub/small.txt", "new\n"),
            ("left/sub/equal.txt", &unchanged),
            ("right/sub/equal.txt", &unchanged),
        ],
    );
    let roots = [dir.path().join("left"), dir.path().join("right")];
    let mut cfg = config();
    cfg.folder_file_pane = false;
    cfg.show_identical = false;
    cfg.tree_mode = true;
    let mut gui = Gui::with_config(
        "folder_statistics_total_lines",
        cfg,
        compare_folders(&roots),
    );
    gui.wait_until("folder 2/20 changed lines (10%)", |gui| gui.shows("10%"));
}

#[test]
fn folder_statistics_three_way_folder_shows_both_aggregate_percentages() {
    let dir = tempfile::tempdir().unwrap();
    for (file, left, right) in [("a.txt", 2, 6), ("b.txt", 4, 8)] {
        for (side, changed) in [("base", 0), ("left", left), ("right", right)] {
            let path = dir.path().join(side).join("sub").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let text: String = (0..10)
                .map(|i| format!("{}{i}\n", if i < changed { side } else { "same" }))
                .collect();
            std::fs::write(path, text).unwrap();
        }
    }
    let roots = [
        dir.path().join("left"),
        dir.path().join("base"),
        dir.path().join("right"),
    ];
    let mut cfg = config();
    cfg.folder_file_pane = false;
    cfg.tree_mode = true;
    let mut gui = Gui::with_config(
        "folder_statistics_three_way_totals",
        cfg,
        compare_folders(&roots),
    );
    // Each file's left and right edits overlap in one conflict: the folder sums them.
    gui.wait_until("folder 6/20 and 14/20 changed lines, 2 conflicts", |gui| {
        gui.shows("30% / 70% · !2")
    });
    assert!(gui.shows("sub"));
}

#[test]
fn folder_statistics_manual_policy_calculates_from_row_context_menu() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("left/a.txt", "same\nold\n"),
            ("right/a.txt", "same\nnew\n"),
        ],
    );
    let roots = [dir.path().join("left"), dir.path().join("right")];
    let mut cfg = config();
    cfg.folder_file_pane = false;
    cfg.folder_columns.statistics_policy = crate::config::StatisticsPolicy::Manual;
    let mut gui = Gui::with_config("folder_statistics_manual", cfg, compare_folders(&roots));
    gui.settle();
    assert!(!gui.shows("50%"), "{}", gui.describe());
    let right_click = |gui: &mut Gui, label: &str| {
        let pos = gui.widget(label).rect.center();
        gui.events.push(Event::PointerMoved(pos));
        gui.frame();
        for pressed in [true, false] {
            gui.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            gui.frame();
        }
        gui.settle();
    };
    right_click(&mut gui, "a.txt");
    gui.click(tr("folder.stats_calculate"));
    gui.settle();
    assert!(gui.shows("50%"), "{}", gui.describe());
    right_click(&mut gui, "a.txt");
    assert!(gui.shows(tr("folder.stats_recalculate")));
}

#[test]
fn folder_statistics_manual_requests_cover_folders_and_the_whole_list() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[
            ("left/sub/a.txt", "same\nold\n"),
            ("right/sub/a.txt", "same\nnew\n"),
            ("left/sub/b.txt", "same\nold\n"),
            ("right/sub/b.txt", "same\nnew\n"),
            ("left/top.txt", "old\n"),
            ("right/top.txt", "new\n"),
        ],
    );
    let roots = [dir.path().join("left"), dir.path().join("right")];
    let mut cfg = config();
    cfg.folder_file_pane = false;
    cfg.tree_mode = true;
    cfg.folder_columns.statistics_policy = crate::config::StatisticsPolicy::Manual;
    let mut gui = Gui::with_config("folder_statistics_requests", cfg, compare_folders(&roots));
    gui.settle();
    let right_click = |gui: &mut Gui, label: &str| {
        let pos = gui.widget(label).rect.center();
        gui.events.push(Event::PointerMoved(pos));
        gui.frame();
        for pressed in [true, false] {
            gui.events.push(Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            gui.frame();
        }
        gui.settle();
    };
    let percent = |gui: &Gui, label: &str| gui.widgets.iter().filter(|w| w.label == label).count();
    assert_eq!(percent(&gui, "50%"), 0, "{}", gui.describe());
    // A folder's Calculate measures every changed file under it.
    right_click(&mut gui, "sub");
    gui.click(&trf("folder.stats_calculate_n", &[("n", "2".into())]));
    // Collapsed, the folder shows the total of both: 2 of 4 aligned lines.
    gui.wait_until("both files in sub measured", |gui| {
        percent(gui, "50%") == 1 && percent(gui, "2/4") == 1
    });
    assert_eq!(percent(&gui, "100%"), 0, "top.txt is not under sub");
    // The heading measures the rest of the list.
    right_click(&mut gui, tr("col.changes"));
    gui.click(tr("folder.stats_calculate_all"));
    gui.wait_until("top.txt measured", |gui| percent(gui, "100%") >= 1);
}

#[test]
fn folder_statistics_visible_policy_populates_larger_changed_file_rows() {
    let dir = tempfile::tempdir().unwrap();
    let same = "a".repeat(1024);
    let left = (0..300)
        .map(|i| format!("{i} {same}\n"))
        .collect::<String>();
    let right = left.replacen("150 ", "changed ", 1);
    write(
        dir.path(),
        &[("left/big.txt", &left), ("right/big.txt", &right)],
    );
    let roots = [dir.path().join("left"), dir.path().join("right")];
    let mut cfg = config();
    cfg.folder_file_pane = false;
    cfg.show_identical = false;
    let mut gui = Gui::with_config(
        "folder_statistics_visible_large",
        cfg,
        compare_folders(&roots),
    );
    gui.settle();
    assert!(gui.shows("<1%"), "{}", gui.describe());
}

#[test]
fn the_folder_lists_columns_follow_the_view_settings() {
    let mut cfg = config();
    cfg.folder_file_pane = false;
    let (mut gui, _dir) = {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        let big = "x".repeat(5000);
        write(d, &[("left/a.txt", big.as_str()), ("right/a.txt", "small")]);
        let roots = [d.join("left"), d.join("right")];
        let gui = Gui::with_config("folder_columns", cfg, compare_folders(&roots));
        (gui, dir)
    };
    gui.settle();
    let heading = |s: usize, key: &'static str| trf(key, &[("side", side_name(s, 2).to_string())]);
    for label in [
        tr("col.name"),
        tr("col.result"),
        tr("col.changes"),
        &heading(0, "col.side_size"),
        &heading(1, "col.side_size"),
        tr("col.ext"),
    ] {
        assert!(
            gui.widgets
                .iter()
                .any(|w| w.label == label || w.label.starts_with(&format!("{label}, sorted"))),
            "missing default column {label}"
        );
    }
    assert!(!gui.shows(tr("col.modified")));
    assert!(!gui.shows(&heading(0, "col.side_date")));
    assert!(gui.shows("5,000"));
    // Each side's time in a column of its own, sizes written short, no extension.
    gui.app.cfg.folder_columns.side_modified = true;
    gui.app.cfg.folder_columns.compact_sizes = true;
    gui.app.cfg.folder_columns.ext = false;
    gui.frames(4);
    assert!(gui.shows(&heading(0, "col.side_date")));
    assert!(gui.shows(&heading(1, "col.side_date")));
    assert!(!gui.shows(tr("col.ext")));
    assert!(gui.shows("4.9 KB"), "{}", gui.describe());
    assert!(gui.shows("5 B"));
    // The headings' menu picks them too.
    let pos = gui
        .widgets
        .iter()
        .find(|w| w.label.starts_with(tr("col.name")))
        .unwrap_or_else(|| panic!("no Name heading\n{}", gui.describe()))
        .rect
        .center();
    gui.events.push(Event::PointerMoved(pos));
    gui.frame();
    for pressed in [true, false] {
        gui.events.push(Event::PointerButton {
            pos,
            button: PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        gui.frame();
    }
    gui.settle();
    gui.click(tr("view.col_sizes"));
    assert!(!gui.app.cfg.folder_columns.sizes);
    gui.frames(4);
    assert!(!gui.shows("4.9 KB"));
    assert!(!gui.shows(&heading(0, "col.side_size")));
}

/// A button at the right end of the headings opens the same menu of columns, for those who
/// would not think to right-click a heading; the last heading stops short of it.
#[test]
fn a_button_at_the_end_of_the_headings_picks_the_folder_lists_columns() {
    let mut cfg = config();
    cfg.folder_file_pane = false;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("left/a.txt", "one"), ("right/a.txt", "two")]);
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("folder_columns_button", cfg, compare_folders(&roots));
    gui.settle();
    for width in [1400.0, 640.0] {
        gui.screen.x = width;
        gui.settle();
        let name = gui
            .widgets
            .iter()
            .find(|w| w.label.starts_with(tr("col.name")))
            .unwrap_or_else(|| panic!("no Name heading\n{}", gui.describe()))
            .rect;
        let button = gui.widget(tr("view.columns")).rect;
        let ext = gui.widget(tr("col.ext")).rect;
        assert!(
            name.y_range().contains(button.center().y),
            "{button:?} not by {name:?}"
        );
        assert!(
            button.right() <= width,
            "{button:?} past the window at {width}"
        );
        assert!(
            ext.right() <= button.left(),
            "{ext:?} under {button:?} at {width}"
        );
    }
    gui.click(tr("view.columns"));
    gui.settle();
    gui.click(tr("col.ext"));
    assert!(!gui.app.cfg.folder_columns.ext);
    gui.frames(4);
    assert!(!gui.shows(tr("col.ext")));
    // Without the extension, an empty column takes the rest, and the button stays at its end.
    let button = gui.widget(tr("view.columns")).rect;
    assert!(button.right() <= gui.screen.x && button.right() > gui.screen.x - 60.0);
    gui.click(tr("view.columns"));
    gui.settle();
    gui.click(tr("view.col_sizes"));
    assert!(!gui.app.cfg.folder_columns.sizes);
}

#[test]
fn the_folder_filter_chips_wear_their_kinds_color_whether_on_or_off() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "1"),
            ("right/a.txt", "2"),
            ("left/b.txt", "b"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("folder_chip_colors", config(), compare_folders(&roots));
    gui.settle();
    let chip = trf("stats.only_in", &[("side", side_name(0, 2).into())]);
    let color_of = |gui: &mut Gui| {
        let rect = gui.widget(&chip).rect;
        gui.shapes_in(rect)
            .into_iter()
            .find_map(|s| match s {
                egui::Shape::Circle(c) => Some(c.fill),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no dot on {chip:?}"))
    };
    let on = color_of(&mut gui);
    let left = crate::ui::theme::palette(gui.ctx.global_style().visuals.dark_mode).sides[0];
    assert_eq!(on, left);
    gui.click(&chip);
    gui.frames(2);
    assert_eq!(
        color_of(&mut gui),
        left,
        "the dot does not say whether it is on"
    );
}

#[test]
fn open_all_in_tabs_opens_each_listed_difference_once() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "1"),
            ("right/a.txt", "2"),
            ("left/b.txt", "1"),
            ("right/b.txt", "2"),
            ("left/sub/c.txt", "1"),
            ("right/sub/c.txt", "2"),
            ("left/same.txt", "s"),
            ("right/same.txt", "s"),
            ("left/only.txt", "o"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::with_config("open_all_in_tabs", config(), compare_folders(&roots));
    gui.settle();
    // One of them is open already, from the list.
    gui.double_click("b.txt");
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 2);
    gui.app.activate_tab(0);
    gui.settle();
    gui.click(tr("folder.open_diff_tabs"));
    gui.settle();
    // The two others open, the folder compare stays in front, and nothing identical or on one
    // side only opens.
    assert_eq!(gui.app.tabs.len(), 4, "{}", gui.describe());
    assert_eq!(gui.app.active, 0);
    let mut rels: Vec<String> = gui
        .app
        .tabs
        .iter()
        .filter_map(|t| t.origin.as_ref().map(|o| o.rel.clone()))
        .collect();
    rels.sort();
    assert_eq!(rels, ["a.txt", "b.txt", "sub/c.txt"]);
    // Clicked again, it opens nothing more.
    gui.click(tr("folder.open_diff_tabs"));
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 4);
}

/// After the limit leaves files unopened, closing some tabs and clicking again opens the rest.
#[test]
fn open_all_in_tabs_opens_the_rest_after_some_tabs_are_closed() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "1"),
            ("right/a.txt", "2"),
            ("left/b.txt", "1"),
            ("right/b.txt", "2"),
            ("left/c.txt", "1"),
            ("right/c.txt", "2"),
            ("left/d.txt", "1"),
            ("right/d.txt", "2"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut cfg = config();
    cfg.open_diff_tabs_limit = 2;
    let mut gui = Gui::with_config("open_all_rest", cfg, compare_folders(&roots));
    gui.settle();
    let hover_tip = |gui: &mut Gui| {
        let at = gui.widget(tr("folder.open_diff_tabs")).rect.center();
        gui.events.push(Event::PointerMoved(at));
        gui.frame();
        gui.time += 0.5;
        gui.frames(4);
    };
    hover_tip(&mut gui);
    let limit_tip = trf("folder.open_diff_tabs_tip_limit", &[("n", "2".into())]);
    assert!(
        gui.shows_text(&limit_tip) || gui.shows_text("Options → Folder"),
        "the tip should name the limit of 2 and Options → Folder: {}",
        gui.describe()
    );
    gui.events.push(Event::PointerMoved(Pos2::new(5.0, 5.0)));
    gui.frames(3);
    gui.click(tr("folder.open_diff_tabs"));
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 3, "{}", gui.describe());
    let opened = trf("folder.tabs_opened", &[("n", "2".into())]);
    let more = trf("folder.tabs_more_limit", &[("n", "2".into())]);
    assert!(
        gui.toasts()
            .iter()
            .any(|(_, t)| t.contains(&opened) && t.contains(&more)),
        "the message should say 2 opened, 2 left, and where to change the limit: {:?}\n{}",
        gui.toasts(),
        gui.describe()
    );
    // Close both opened file tabs, then ask for the rest.
    while gui.app.tabs.len() > 1 {
        gui.app.close_tab(gui.app.tabs.len() - 1, true);
        gui.settle();
    }
    gui.click(tr("folder.open_diff_tabs"));
    gui.settle();
    let mut rels: Vec<String> = gui
        .app
        .tabs
        .iter()
        .filter_map(|t| t.origin.as_ref().map(|o| o.rel.clone()))
        .collect();
    rels.sort();
    assert_eq!(
        rels,
        ["c.txt", "d.txt"],
        "the second click should open the files the limit left out: {rels:?}"
    );
    assert!(
        gui.toasts().iter().any(|(_, t)| t.contains(&opened)),
        "the second click should say 2 opened: {:?}\n{}",
        gui.toasts(),
        gui.describe()
    );
}

/// After every listed file has been opened and those tabs closed, Open all in tabs opens again.
#[test]
fn open_all_in_tabs_opens_again_after_every_file_tab_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "1"),
            ("right/a.txt", "2"),
            ("left/b.txt", "1"),
            ("right/b.txt", "2"),
            ("left/c.txt", "1"),
            ("right/c.txt", "2"),
            ("left/d.txt", "1"),
            ("right/d.txt", "2"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut cfg = config();
    cfg.open_diff_tabs_limit = 2;
    let mut gui = Gui::with_config("open_all_again", cfg, compare_folders(&roots));
    gui.settle();
    gui.click(tr("folder.open_diff_tabs"));
    gui.settle();
    gui.click(tr("folder.open_diff_tabs"));
    gui.settle();
    let mut opened: Vec<String> = gui
        .app
        .tabs
        .iter()
        .filter_map(|t| t.origin.as_ref().map(|o| o.rel.clone()))
        .collect();
    opened.sort();
    assert_eq!(opened, ["a.txt", "b.txt", "c.txt", "d.txt"]);
    gui.app.activate_tab(0);
    gui.settle();
    while gui.app.tabs.len() > 1 {
        gui.app.close_tab(gui.app.tabs.len() - 1, true);
        gui.settle();
    }
    gui.click(tr("folder.open_diff_tabs"));
    gui.settle();
    let mut again: Vec<String> = gui
        .app
        .tabs
        .iter()
        .filter_map(|t| t.origin.as_ref().map(|o| o.rel.clone()))
        .collect();
    again.sort();
    assert_eq!(
        again,
        ["a.txt", "b.txt"],
        "after every file tab is closed, Open all in tabs should open again: {again:?}\n{}",
        gui.describe()
    );
}

/// With the limit at 0, Open all in tabs opens every listed different file and says so.
#[test]
fn open_all_in_tabs_with_no_limit_opens_every_listed_file() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "1"),
            ("right/a.txt", "2"),
            ("left/b.txt", "1"),
            ("right/b.txt", "2"),
            ("left/c.txt", "1"),
            ("right/c.txt", "2"),
            ("left/d.txt", "1"),
            ("right/d.txt", "2"),
            ("left/same.txt", "s"),
            ("right/same.txt", "s"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut cfg = config();
    cfg.open_diff_tabs_limit = 0;
    let mut gui = Gui::with_config("open_all_unlimited", cfg, compare_folders(&roots));
    gui.settle();
    let at = gui.widget(tr("folder.open_diff_tabs")).rect.center();
    gui.events.push(Event::PointerMoved(at));
    gui.frame();
    gui.time += 0.5;
    gui.frames(4);
    assert!(
        gui.shows_text(tr("folder.open_diff_tabs_tip")) || gui.shows_text("Options → Folder"),
        "limit 0 should say every listed file opens and where to change the limit: {}",
        gui.describe()
    );
    gui.events.push(Event::PointerMoved(Pos2::new(5.0, 5.0)));
    gui.frames(3);
    gui.click(tr("folder.open_diff_tabs"));
    gui.settle();
    let mut rels: Vec<String> = gui
        .app
        .tabs
        .iter()
        .filter_map(|t| t.origin.as_ref().map(|o| o.rel.clone()))
        .collect();
    rels.sort();
    assert_eq!(rels, ["a.txt", "b.txt", "c.txt", "d.txt"]);
    let opened = trf("folder.tabs_opened", &[("n", "4".into())]);
    assert!(
        gui.toasts().iter().any(|(_, t)| t.contains(&opened)),
        "the message should say 4 opened: {:?}\n{}",
        gui.toasts(),
        gui.describe()
    );
    assert!(
        gui.toasts()
            .iter()
            .all(|(_, t)| !t.contains("more not opened")),
        "limit 0 should leave none unopened: {:?}",
        gui.toasts()
    );
}

/// Cancelling an archive password leaves that file unopened, so Open all in tabs asks again.
#[test]
fn open_all_in_tabs_retries_a_file_whose_password_was_cancelled() {
    use zip::{write::SimpleFileOptions, AesMode};
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let make_zip = |path: &Path, content: &str, o: SimpleFileOptions| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zw = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        zw.start_file("a.txt", o).unwrap();
        std::io::Write::write_all(&mut zw, content.as_bytes()).unwrap();
        zw.finish().unwrap();
    };
    make_zip(
        &d.join("left/secret.zip"),
        "left\n",
        SimpleFileOptions::default(),
    );
    make_zip(
        &d.join("right/secret.zip"),
        "right\n",
        SimpleFileOptions::default().with_aes_encryption(AesMode::Aes256, "sesame"),
    );
    write(d, &[("left/plain.txt", "1"), ("right/plain.txt", "2")]);
    let roots = [d.join("left"), d.join("right")];
    let mut cfg = config();
    cfg.open_diff_tabs_limit = 0;
    let mut gui = Gui::with_config("open_all_password", cfg, compare_folders(&roots));
    gui.settle();
    gui.click(tr("folder.open_diff_tabs"));
    gui.wait_until("the archive password", |g| {
        g.shows(tr("label.archive_password_title"))
    });
    gui.click(tr("btn.cancel"));
    gui.settle();
    assert!(!gui.shows(tr("label.archive_password_title")));
    gui.click(tr("folder.open_diff_tabs"));
    gui.wait_until("the archive password again", |g| {
        g.shows(tr("label.archive_password_title"))
    });
}

#[test]
fn a_spreadsheet_in_a_short_preview_keeps_its_table_above_the_details_and_sheet_tabs() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let roots = [root.join("left/docs"), root.join("right/docs")];
    let cfg = Config {
        folder_file_pane: true,
        tree_mode: false,
        ..config()
    };
    let mut gui = Gui::with_config("xlsx_short_preview", cfg, compare_folders(&roots));
    // At the usual window size the preview leaves the table less than egui's usual 200 pt.
    gui.settle();
    gui.click("budget.xlsx");
    gui.wait_until(
        "the preview",
        |gui| matches!(&gui.app.tabs[0].content, Content::Folder(f) if f.docked().is_some()),
    );
    gui.frames(6);
    // Rows show, above whatever panel is below the table: the sheet tabs, and the cell
    // details when there is room for them as well.
    let check = |gui: &Gui| {
        let tabs = gui
            .widgets
            .iter()
            .find(|w| w.label.starts_with("Summary"))
            .unwrap_or_else(|| panic!("no sheet tabs\n{}", gui.describe()))
            .rect
            .top()
            - 3.0;
        let details = gui
            .widgets
            .iter()
            .find(|w| named(w, tr("analysis.tree_details_hide")))
            .map(|d| {
                gui.widgets
                    .iter()
                    .filter(|w| {
                        w.role == accesskit::Role::Splitter && w.rect.bottom() <= d.rect.top()
                    })
                    .map(|w| w.rect.top())
                    .fold(f32::MIN, f32::max)
            });
        let edge = details.unwrap_or(tabs);
        let mut cells = 0;
        for c in &gui.shapes {
            if let egui::Shape::Text(t) = &c.shape {
                let text = t.galley.text();
                if text == "Finance, internal" || text == "Report date" {
                    let at = t.pos.y;
                    if at < edge && c.clip_rect.top() < edge && at > edge - 300.0 {
                        cells += 1;
                    }
                    assert!(
                        c.clip_rect.bottom() <= edge + 1.0 || at < edge - 300.0 || at > edge,
                        "a cell clipped to {} under the edge at {edge}",
                        c.clip_rect.bottom()
                    );
                }
            }
        }
        assert!(cells > 0, "no rows show above {edge}\n{}", gui.describe());
        details.is_some()
    };
    assert!(!check(&gui), "the details leave the rows no room");
    // Maximized, there is room for both. Double-click the path (no separate maximize button).
    let path = gui
        .widgets
        .iter()
        .filter(|w| w.label == "budget.xlsx")
        .map(|w| w.rect)
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("dock path")
        .center();
    gui.time += 1.0; // So that no click before counts as one of the two.
    for pressed in [true, false, true, false] {
        gui.events.push(Event::PointerButton {
            pos: path,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        gui.frame();
    }
    gui.frames(6);
    assert!(check(&gui), "the details show where there is room");
    // Asked to edit a cell, it says where the file can be edited: it has no lock to open.
    let cell = gui
        .widgets
        .iter()
        .find(|w| w.label == "Finance, internal")
        .unwrap_or_else(|| panic!("no cell\n{}", gui.describe()))
        .rect
        .center();
    gui.time += 1.0;
    gui.events.push(Event::PointerMoved(cell));
    gui.frame();
    for _ in 0..2 {
        for pressed in [true, false] {
            gui.events.push(Event::PointerButton {
                pos: cell,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            gui.frame();
        }
    }
    gui.frames(3);
    assert!(
        gui.toasts()
            .iter()
            .any(|(_, t)| t.contains(tr("msg.preview_read_only")))
            || gui.shows_text(tr("msg.preview_read_only")),
        "{:?}\n{}",
        gui.toasts(),
        gui.describe()
    );
}

#[test]
fn open_all_in_tabs_finds_tabs_that_opened_in_the_background() {
    // The samples have archives, which are unpacked on another thread before their tab opens.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let roots = [root.join("left"), root.join("right")];
    for side in &roots {
        crate::core::archive::give_password(
            &side.join("formats/locked.zip"),
            "sample".to_string().into(),
        );
    }
    let cfg = Config {
        open_diff_tabs_limit: 0,
        ..config()
    };
    let mut gui = Gui::with_config("open_all_background", cfg, compare_folders(&roots));
    gui.settle();
    let click = |gui: &mut Gui| {
        let at = gui.widget(tr("folder.open_diff_tabs")).rect.center();
        gui.events.push(Event::PointerMoved(at));
        gui.frame();
        for pressed in [true, false] {
            gui.events.push(Event::PointerButton {
                pos: at,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            });
            gui.frame();
        }
    };
    // Clicked twice at once: what is still opening counts as open.
    click(&mut gui);
    click(&mut gui);
    gui.wait_until("every tab", |gui| gui.app.opening.is_empty());
    gui.frames(3);
    let opened = gui.app.tabs.len();
    assert_eq!(
        opened, 64,
        "a tab for each of the 63 files, and the folders"
    );
    // The folder compare stays in front, also when an archive opens later: a click meant for its
    // toolbar would go to the archive's own.
    assert_eq!(gui.app.active, 0, "a tab opened behind came to the front");
    // Once they are open, it opens nothing more.
    click(&mut gui);
    gui.wait_until("every tab", |gui| gui.app.opening.is_empty());
    gui.frames(3);
    let names: Vec<String> = gui.app.tabs.iter().map(|t| t.title()).collect();
    assert_eq!(gui.app.tabs.len(), opened, "{names:#?}");
}

#[test]
fn tabs_opened_behind_stay_there_unless_one_is_asked_for_by_itself() {
    let samples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let dir = tempfile::tempdir().unwrap();
    let roots = ["left", "right"].map(|side| {
        let root = dir.path().join(side);
        std::fs::create_dir(&root).unwrap();
        for name in ["bundle.tar", "bundle.tar.gz"] {
            std::fs::copy(
                samples.join(side).join("formats").join(name),
                root.join(name),
            )
            .unwrap();
        }
        root
    });
    let mut gui = Gui::with_config("opened_behind", config(), compare_folders(&roots));
    gui.settle();
    let folder = gui.app.tabs[0].id;
    let open = |gui: &mut Gui, name: &str, behind: bool| {
        let file = FolderAction::OpenFiles {
            paths: roots.iter().map(|root| root.join(name)).collect(),
            missing: vec![false; 2],
            read_only: vec![false; 2],
            descriptions: vec![None; 2],
            kind: None,
            rel: name.into(),
            rules: String::new(),
            snapshot_options: None,
        };
        gui.app.open_folder_file(Some(folder), None, file, behind);
    };
    let front = |gui: &Gui| gui.app.tabs[gui.app.active].folder_item.clone();
    open(&mut gui, "bundle.tar", true);
    open(&mut gui, "bundle.tar.gz", true);
    assert_eq!(gui.app.opening.len(), 2, "unpacked on other threads");
    gui.settle();
    assert_eq!((gui.app.tabs.len(), front(&gui)), (3, None));
    // The same again, one of them opened by itself while it is still unpacked.
    gui.app.tabs.truncate(1);
    open(&mut gui, "bundle.tar", true);
    open(&mut gui, "bundle.tar.gz", true);
    open(&mut gui, "bundle.tar", false);
    assert_eq!(gui.app.opening.len(), 2, "not unpacked twice");
    gui.settle();
    assert_eq!(gui.app.tabs.len(), 3);
    assert_eq!(front(&gui), Some((folder, "bundle.tar".into())));
}

#[test]
fn the_docked_preview_keeps_its_size_from_file_to_file() {
    // The samples have files of every kind, some converted on loading, as a .docx is.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let roots = [root.join("left"), root.join("right")];
    let cfg = Config {
        folder_file_pane: true,
        tree_mode: false,
        ..config()
    };
    let mut gui = Gui::with_config("docked_size_files", cfg, compare_folders(&roots));
    gui.settle();
    let wait = |gui: &mut Gui| {
        for _ in 0..60 {
            gui.frame();
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    gui.click_at(gui.widget("app.json").rect.center());
    wait(&mut gui);
    // Made taller by hand,
    let splitter = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::Splitter && w.rect.top() > 300.0)
        .unwrap()
        .rect;
    let from = splitter.center();
    let to = from - egui::vec2(0.0, 150.0);
    gui.events.push(Event::PointerMoved(from));
    gui.frame();
    gui.events.push(Event::PointerButton {
        pos: from,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    gui.frame();
    for k in 1..=6 {
        gui.events
            .push(Event::PointerMoved(from + (to - from) * (k as f32 / 6.0)));
        gui.frame();
    }
    gui.events.push(Event::PointerButton {
        pos: to,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    gui.frames(4);
    let sized = dock_strip_top(&gui, "a.txt");
    assert!(sized < splitter.top() - 100.0);
    // it stays so for the files shown after, the documents among them.
    for _ in 0..12 {
        gui.key(Modifiers::NONE, Key::ArrowDown);
        wait(&mut gui);
        let shown = match &gui.app.tabs[0].content {
            Content::Folder(f) => f.docked().map(|(rel, _)| rel),
            _ => None,
        };
        let rel = shown.as_deref().unwrap_or("a.txt");
        let top = dock_strip_top(&gui, rel);
        assert!((top - sized).abs() < 1.0, "{shown:?}: {sized} then {top}");
    }
}

/// With 1, 5, 20 and 50 tabs, on the strip or in the list, in a wide and a narrow window: no
/// tab is stretched past the widest a tab gets, none lies over another or the strip's
/// controls, and the current one is in view.
#[test]
fn one_to_fifty_tabs_keep_their_widths_and_fit() {
    use crate::ui::tabs::TAB_MAX;
    let dir = tempfile::tempdir().unwrap();
    let mut pairs = Vec::new();
    for i in 0..50 {
        let a = dir.path().join(format!("left_{i}.txt"));
        let b = dir.path().join(format!("right_{i}.txt"));
        std::fs::write(&a, "left\n").unwrap();
        std::fs::write(&b, "right\n").unwrap();
        pairs.push([a, b]);
    }
    let mut found = Vec::new();
    for layout in [TabLayoutMode::Horizontal, TabLayoutMode::Vertical] {
        let cfg = Config {
            tab_layout: layout,
            ..config()
        };
        let mut gui = Gui::with_config("tabs_1_to_50", cfg, compare(&pairs[0]));
        gui.settle();
        let mut open = 1;
        for n in [1, 5, 20, 50] {
            for pair in &pairs[open..n] {
                gui.drop_files(pair);
            }
            open = n;
            assert_eq!(gui.app.tabs.len(), n);
            for size in [egui::vec2(1280.0, 820.0), egui::vec2(640.0, 400.0)] {
                gui.screen = size;
                gui.frames(24);
                gui.settle();
                let view = format!("{layout:?} {n} tabs {}x{}", size.x, size.y);
                // The strip scrolls: what is in view lies between its arrows, when it has them;
                // the rest is cut off at them.
                let arrow = |key: &'static str| {
                    gui.widgets
                        .iter()
                        .find(|w| w.role != accesskit::Role::TextRun && w.label == tr(key))
                        .map(|w| w.rect)
                };
                let strip = match (arrow("tab.scroll_left"), arrow("tab.scroll_right")) {
                    (Some(l), Some(r)) if layout == TabLayoutMode::Horizontal => {
                        Some((l.right(), r.left(), l.top() - 6.0..=l.bottom() + 6.0))
                    }
                    _ => None,
                };
                // The list of tabs, in the column at the left, scrolls between its search
                // field, or the arrow above it, and the arrow below it.
                let search = arrow("tab.search");
                let list = search.map(|s| {
                    let top = arrow("tab.page_above").map_or(s.bottom(), |a| a.bottom());
                    let bottom = arrow("tab.page_below").map_or(f32::INFINITY, |a| a.top());
                    (s.left()..=s.right(), top, bottom)
                });
                let in_view = |w: &Widget| {
                    let on_strip = strip.as_ref().is_none_or(|(l, r, row)| {
                        !row.contains(&w.rect.center().y)
                            || (w.rect.left() >= l - 1.0 && w.rect.right() <= r + 1.0)
                            || w.label == tr("tab.scroll_left")
                            || w.label == tr("tab.scroll_right")
                            || w.rect.left() >= *r
                    });
                    let in_list = list.as_ref().is_none_or(|(x, top, bottom)| {
                        // A tab, or its close button.
                        let of_list = x.contains(&w.rect.center().x) && w.label.contains(" ↔ ");
                        !of_list || (w.rect.top() >= top - 1.0 && w.rect.bottom() <= bottom + 1.0)
                    });
                    on_strip && in_list
                };
                let tabs: Vec<&Widget> = gui
                    .widgets
                    .iter()
                    .filter(|w| {
                        w.label.contains(" ↔ ")
                            && !matches!(w.role, accesskit::Role::TextRun | accesskit::Role::Label)
                            && w.rect.width() > 0.0
                            && in_view(w)
                    })
                    .collect();
                if layout == TabLayoutMode::Horizontal {
                    for t in &tabs {
                        if t.rect.width() > TAB_MAX + 1.0 {
                            found.push(format!("{view}: {:?} is {} wide", t.label, t.rect.width()));
                        }
                    }
                }
                let active = gui.app.tabs[gui.app.active].title();
                // A narrow window folds the list into a rail, leaving the comparison its room.
                let rail = layout == TabLayoutMode::Vertical
                    && crate::ui::tabs::sidebar_frame(
                        gui.app.cfg.vertical_tab_width,
                        false,
                        gui.screen.x,
                    )
                    .show_rail;
                if !rail && !tabs.iter().any(|t| t.label.contains(&active)) {
                    found.push(format!("{view}: the current tab {active:?} is not in view"));
                }
                crowded_among(
                    gui.controls.iter().filter(|w| in_view(w)),
                    gui.screen.x,
                    &view,
                    &mut found,
                );
            }
        }
    }
    assert!(found.is_empty(), "{found:#?}");
}

/// Keyboard alone: in each view, Tab reaches every enabled control of the toolbars above the
/// files, and whatever has the focus shows it, outlined in the focus color.
#[test]
fn tab_reaches_every_toolbar_control_and_shows_where_the_focus_is() {
    use accesskit::Role;
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "one\ntwo\nthree\n"),
            ("base.txt", "one\n2\nthree\n"),
            ("right/a.txt", "one\n2\n3\n"),
            ("a.csv", "id,name\n1,one\n2,two\n"),
            ("b.csv", "id,name\n1,one\n2,TWO\n"),
            ("a.xml", "<r><a>1</a></r>\n"),
            ("b.xml", "<r><a>2</a></r>\n"),
        ],
    );
    std::fs::write(d.join("a.bin"), [0_u8; 64]).unwrap();
    std::fs::write(d.join("b.bin"), [1_u8; 64]).unwrap();
    let views: [(&'static str, Option<OpenRequest>); 7] = [
        ("keys_start", None),
        (
            "keys_text",
            compare(&[d.join("left/a.txt"), d.join("right/a.txt")]),
        ),
        (
            "keys_merge",
            compare(&[
                d.join("left/a.txt"),
                d.join("base.txt"),
                d.join("right/a.txt"),
            ]),
        ),
        ("keys_folders", compare(&[d.join("left"), d.join("right")])),
        ("keys_binary", compare(&[d.join("a.bin"), d.join("b.bin")])),
        ("keys_table", compare(&[d.join("a.csv"), d.join("b.csv")])),
        ("keys_xml", compare(&[d.join("a.xml"), d.join("b.xml")])),
    ];
    let mut found = Vec::new();
    for (name, open) in views {
        let mut gui = Gui::start(name, open);
        gui.settle();
        let focus_color = theme::palette(gui.app.cfg.dark_mode).focus;
        // The toolbars: the controls between the tab strip and the panes, or the start page's.
        let toolbar = |w: &Widget| {
            matches!(w.role, Role::Button | Role::CheckBox | Role::ComboBox)
                && w.enabled
                && w.rect.top() > 80.0
                && w.rect.bottom() < 200.0
                && w.rect.width() > 0.0
        };
        let wanted: Vec<String> = gui
            .widgets
            .iter()
            .filter(|w| toolbar(w))
            .map(|w| w.label.clone())
            .collect();
        let mut reached = std::collections::HashSet::new();
        let mut first = None;
        for _ in 0..250 {
            gui.tab(false);
            let Some(f) = gui.focus.clone() else { continue };
            let step = (f.label.clone(), f.rect.min.x as i32, f.rect.min.y as i32);
            if first.as_ref() == Some(&step) {
                break;
            }
            first.get_or_insert(step);
            reached.insert(f.label.clone());
            if f.rect.width() > 0.0 && f.rect.height() > 0.0 && f.role != Role::TextInput {
                // An outline around it, or around what it is part of, as a tab's goes round
                // its close button too.
                let ringed = gui.shapes_in(f.rect.expand(40.0)).iter().any(|s| match s {
                    egui::Shape::Rect(r) => {
                        r.stroke.color == focus_color
                            && r.stroke.width >= 1.0
                            && r.rect.expand(2.0).contains_rect(f.rect)
                    }
                    _ => false,
                });
                if !ringed {
                    found.push(format!(
                        "{name}: {:?} {:?} has the focus without showing it",
                        f.role, f.label
                    ));
                }
            }
        }
        for label in wanted {
            if !reached.contains(&label) {
                found.push(format!("{name}: Tab never reaches {label:?}"));
            }
        }
    }
    found.dedup();
    assert!(found.is_empty(), "{found:#?}");
}

/// The steps of a documentation picture run in the window as a hand would run them: a file
/// selected, then a click found by its name in the accessibility tree, then words typed into
/// the field the click went to.
#[test]
fn screenshot_steps_select_click_and_type_before_the_picture() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/sub/c.txt", "a\n"),
            ("right/sub/c.txt", "b\n"),
            ("left/d.txt", "same\n"),
            ("right/d.txt", "same\n"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("screenshot_steps", compare_folders(&roots));
    gui.settle();
    gui.app.cfg.show_identical = false;
    gui.settle();
    let hidden = crate::ui::screenshot_steps::Step::Select("d.txt".into());
    assert!(!gui.app.screenshot_step(&hidden, &gui.ctx));
    let steps = "select:sub/c.txt;click:drawer.toggle;click:baseline.title;\
                 click:baseline.important;type:config";
    let parked = gui.widget(tr("drawer.toggle")).rect.center();
    gui.app.screenshot = Some(Screenshot {
        path: d.join("shot.png"),
        width: None,
        steps: crate::ui::screenshot_steps::parse(steps).unwrap(),
        stepped_at: 0.0,
        started: std::time::Instant::now(),
        frames: 0,
        tried: 0,
        trying_since: 0.0,
        taken: None,
    });
    let mut n = 0;
    while gui
        .app
        .screenshot
        .as_ref()
        .is_some_and(|s| !s.steps.is_empty())
    {
        n += 1;
        assert!(
            n < 3000,
            "steps left: {:?}",
            gui.app.screenshot.as_ref().map(|s| &s.steps)
        );
        gui.events.push(Event::PointerMoved(parked));
        gui.frame();
    }
    // The picture waits for what the last step set going to come to rest.
    gui.frames(10);
    assert!(gui
        .app
        .screenshot
        .as_ref()
        .is_some_and(|s| s.taken.is_none()));
    gui.frames(40);
    gui.events.push(Event::PointerMoved(parked));
    gui.frame();
    assert!(gui.ctx.input(|input| input.pointer.hover_pos().is_none()));
    let Content::Folder(v) = gui.app.tabs[0].content.view() else {
        panic!("not a folder compare");
    };
    assert_eq!(
        v.cursor_position().map(|c| c.0).as_deref(),
        Some("sub/c.txt")
    );
    assert!(v.drawer_open && v.drawer_tab == crate::ui::folder_view::FolderPanel::Baselines);
    assert_eq!(v.baseline_panel.important, "config");
    // The picture is asked for once the steps are done.
    assert!(gui
        .app
        .screenshot
        .as_ref()
        .is_some_and(|s| s.taken.is_some()));
}

/// `hover:` rests the pointer on a value of the Changes column until its tooltip shows, and
/// keeps it there for the picture, whatever the real mouse does and however fast frames come.
#[test]
fn screenshot_hover_holds_the_pointer_on_a_value_for_its_tooltip() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/sub/c.txt", "a\nsame\n"),
            ("right/sub/c.txt", "b\nsame\n"),
            ("left/sub/e.txt", "x\nx\nx\nx\n"),
            ("right/sub/e.txt", "x\nx\nx\nx\n"),
        ],
    );
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("screenshot_hover", compare_folders(&roots));
    gui.settle();
    assert!(gui.app.cfg.folder_columns.changes);
    let steps = "select:sub/c.txt;hover:50%";
    // c.txt is measured once its row is drawn: half its lines changed.
    gui.app.screenshot = Some(Screenshot {
        path: d.join("shot.png"),
        width: None,
        steps: crate::ui::screenshot_steps::parse("select:sub/c.txt").unwrap(),
        stepped_at: 0.0,
        started: std::time::Instant::now(),
        frames: 0,
        tried: 0,
        trying_since: 0.0,
        taken: None,
    });
    gui.wait_until("c.txt measured", |gui| {
        let Content::Folder(v) = gui.app.tabs[0].content.view() else {
            return false;
        };
        v.items
            .iter()
            .any(|it| it.name == "c.txt" && it.change_stats.is_some())
    });
    let parked = gui.widget(tr("drawer.toggle")).rect.center();
    if let Some(shot) = &mut gui.app.screenshot {
        shot.steps = crate::ui::screenshot_steps::parse(steps).unwrap();
        shot.frames = 0;
    }
    let mut n = 0;
    while gui
        .app
        .screenshot
        .as_ref()
        .is_some_and(|s| !s.steps.is_empty())
    {
        n += 1;
        assert!(
            n < 3000,
            "steps left: {:?}",
            gui.app.screenshot.as_ref().map(|s| &s.steps)
        );
        gui.events.push(Event::PointerMoved(parked));
        gui.frame();
        // A millisecond a frame, as a window without vsync may draw: the rest for the tooltip
        // spans hundreds of frames, more than a stuck step is allowed.
        gui.time -= 1.0 / 60.0 - 0.001;
    }
    assert!(n > 500, "{n} frames");
    let value = gui.widget("50%").rect.center();
    let tooltip = |gui: &Gui| {
        gui.shapes.iter().any(|s| {
            matches!(&s.shape, egui::Shape::Text(t)
                if t.galley.text().starts_with("c.txt — ")
                    && t.galley.text().contains(tr("folder.stats_origin_calculation")))
        })
    };
    // Through to the picture, the pointer stays on the value and its tooltip stays open.
    for _ in 0..50 {
        gui.events.push(Event::PointerMoved(parked));
        gui.frame();
        assert_eq!(gui.ctx.input(|i| i.pointer.hover_pos()), Some(value));
        assert!(tooltip(&gui), "no tooltip");
    }
    assert!(gui
        .app
        .screenshot
        .as_ref()
        .is_some_and(|s| s.taken.is_some()));
}

/// `right-click:` opens the Changes heading's menu, and a `hover:` on its options opens their
/// submenu, which stays open for the picture.
#[test]
fn screenshot_right_click_and_hover_open_a_headings_submenu() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("left/a.txt", "a\n"), ("right/a.txt", "b\n")]);
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("screenshot_right_click", compare_folders(&roots));
    gui.settle();
    let totals = tr("folder.stats_folder_totals");
    assert!(!gui.shows(totals));
    gui.app.screenshot = Some(Screenshot {
        path: d.join("shot.png"),
        width: None,
        steps: crate::ui::screenshot_steps::parse(
            "right-click:col.changes;hover:folder.stats_options",
        )
        .unwrap(),
        stepped_at: 0.0,
        started: std::time::Instant::now(),
        frames: 0,
        tried: 0,
        trying_since: 0.0,
        taken: None,
    });
    let mut n = 0;
    while gui
        .app
        .screenshot
        .as_ref()
        .is_some_and(|s| !s.steps.is_empty())
    {
        n += 1;
        assert!(
            n < 3000,
            "steps left: {:?}",
            gui.app.screenshot.as_ref().map(|s| &s.steps)
        );
        gui.frame();
    }
    // The heading's menu is open, with the column's options beside it, through to the picture.
    for _ in 0..50 {
        gui.frame();
        assert!(gui.shows(tr("folder.stats_sort_count")));
        assert!(gui.shows(totals), "the options submenu closed");
    }
    assert!(gui
        .app
        .screenshot
        .as_ref()
        .is_some_and(|s| s.taken.is_some()));
}

/// A click needs several frames to finish. Time spent settling or waiting for a load is
/// counted in `frames`, not in the per-step timeout: otherwise the first click after a long
/// wait would fail before it was ever tried.
#[test]
fn screenshot_click_still_runs_after_a_long_settle() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, &[("left/a.txt", "a\n"), ("right/a.txt", "b\n")]);
    let roots = [d.join("left"), d.join("right")];
    let mut gui = Gui::start("screenshot_click_after_settle", compare_folders(&roots));
    gui.settle();
    assert!(gui.shows(tr("drawer.toggle")));
    gui.app.screenshot = Some(Screenshot {
        path: d.join("shot.png"),
        width: None,
        steps: crate::ui::screenshot_steps::parse("click:drawer.toggle").unwrap(),
        stepped_at: 0.0,
        started: std::time::Instant::now(),
        // Past the old `frames > 120` timeout, as after a slow first compare or dock load.
        frames: 500,
        tried: 0,
        trying_since: 0.0,
        taken: None,
    });
    let mut n = 0;
    while gui
        .app
        .screenshot
        .as_ref()
        .is_some_and(|s| !s.steps.is_empty())
    {
        n += 1;
        assert!(
            n < 200,
            "click never finished; steps left: {:?}",
            gui.app.screenshot.as_ref().map(|s| &s.steps)
        );
        gui.frame();
        assert!(
            !crate::ui::app::screenshot_failed(),
            "click timed out using settle frames instead of try frames"
        );
    }
    assert!(!crate::ui::app::screenshot_failed());
    let Content::Folder(v) = gui.app.tabs[0].content.view() else {
        panic!("not a folder compare");
    };
    assert!(v.drawer_open);
}

/// The command palette finds a translated command by its English name: "import" lists
/// 匯入設定 first.
#[test]
fn palette_finds_translated_commands_by_their_english_names() {
    let mut gui = Gui::start("palette_english_alias", None);
    gui.app.cfg.language = "zh-TW".into();
    crate::i18n::set_language("zh-TW");
    let import = plain(tr(Cmd::ImportSettings.label()));
    let entries = gui.app.palette_entries();
    let entry = entries.iter().find(|e| e.label == import).unwrap();
    assert_eq!(entry.alias, "Import Settings");
    gui.app.run(Cmd::Palette, &gui.ctx);
    gui.settle();
    gui.type_text("import");
    gui.settle();
    // The palette's rows: buttons of one height, the first of them on top.
    let first = gui
        .widgets
        .iter()
        .filter(|w| w.role == accesskit::Role::Button && (w.rect.height() - 32.0).abs() < 0.5)
        .min_by(|a, b| a.rect.top().total_cmp(&b.rect.top()))
        .unwrap_or_else(|| panic!("no palette rows\n{}", gui.describe()));
    assert_eq!(first.label, import, "{}", gui.describe());
}

/// The command palette does not open over Options: an import run from it would replace the
/// settings under the Options draft, which OK would then write back over them.
#[test]
fn the_palette_does_not_open_over_options() {
    let mut gui = Gui::start("palette_over_options", None);
    gui.app.open_options(OptTab::General);
    gui.settle();
    gui.key(Modifiers::COMMAND, Key::K);
    gui.settle();
    assert!(gui.app.palette.is_none(), "{}", gui.describe());
}

/// A scroll the view's edges stop altogether leaves a fitted image fitted: it still follows
/// the window as it changes size.
#[test]
fn a_scroll_that_cannot_move_a_fitted_image_keeps_it_fitted() {
    let dir = tempfile::tempdir().unwrap();
    // Taller than wide: fitted, it fills the height, so scrolling up and down has nowhere to go.
    let paths: Vec<_> = (0..2u8)
        .map(|i| {
            let path = dir.path().join(format!("{i}.png"));
            image::RgbaImage::from_pixel(40, 1500, image::Rgba([i * 200, 0, 0, 255]))
                .save(&path)
                .unwrap();
            path
        })
        .collect();
    let mut gui = Gui::start(
        "fitted_image_scroll",
        Some(OpenRequest {
            paths,
            ..Default::default()
        }),
    );
    gui.settle();
    let zoom = |gui: &Gui| {
        let Content::Image(v) = &gui.app.tabs[0].content else {
            panic!("image view");
        };
        v.status_line()
    };
    let before = zoom(&gui);
    let middle = (gui.screen / 2.0).to_pos2();
    gui.wheel(middle, -120.0);
    gui.settle();
    assert_eq!(zoom(&gui), before, "the scroll moved nothing");
    gui.screen.y += 200.0;
    gui.settle();
    assert_ne!(zoom(&gui), before, "the image follows the taller window");
}

/// The title bar's search box looks like a field: typing into it while it has the keyboard opens
/// the palette with what was typed, and the typing goes on there.
#[test]
fn typing_into_the_title_search_box_opens_the_palette_with_the_text() {
    let mut gui = Gui::start("title_search_typing", None);
    gui.settle();
    let tip = Cmd::Palette.tip();
    gui.tab_to("the search box", |w| {
        w.role == accesskit::Role::Button && w.label == tip && w.rect.width() > 100.0
    });
    assert!(gui.app.palette.is_none());
    gui.type_text("ima");
    gui.settle();
    let query = |gui: &Gui| {
        gui.app
            .palette
            .as_ref()
            .map(|(p, _)| p.query().to_string())
            .unwrap_or_else(|| panic!("no palette\n{}", gui.describe()))
    };
    assert_eq!(query(&gui), "ima");
    // The palette's field has the keyboard, its caret after what was typed.
    gui.type_text("ge");
    gui.settle();
    assert_eq!(query(&gui), "image");
}

/// The title bar's search box as the tests find it: its button, wide or an icon.
fn title_search(gui: &Gui) -> Widget {
    let tip = Cmd::Palette.tip();
    gui.widgets
        .iter()
        .find(|w| w.role == accesskit::Role::Button && w.label == tip)
        .cloned()
        .unwrap_or_else(|| panic!("no search box\n{}", gui.describe()))
}

/// With the pointer on the search box and no field or text pane taking the keyboard, typing
/// opens the palette with what was typed.
#[test]
fn typing_with_the_pointer_on_the_search_box_opens_the_palette() {
    let mut gui = Gui::start("title_search_hover", None);
    gui.settle();
    let search = title_search(&gui);
    gui.events.push(Event::PointerMoved(search.rect.center()));
    gui.frames(2);
    gui.type_text("ima");
    gui.settle();
    let query = gui.app.palette.as_ref().map(|(p, _)| p.query().to_string());
    assert_eq!(query.as_deref(), Some("ima"), "{}", gui.describe());
}

/// A text pane with a caret keeps its typing, wherever the pointer is.
#[test]
fn the_search_box_leaves_typing_to_a_text_pane_with_a_caret() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("a.txt", "one\n"), ("b.txt", "two\n")]);
    let mut gui = Gui::start(
        "title_search_caret",
        compare(&[dir.path().join("a.txt"), dir.path().join("b.txt")]),
    );
    gui.settle();
    text_view_mut(&mut gui).place_caret(1, (0, 0), false);
    gui.frames(2);
    let search = title_search(&gui);
    gui.events.push(Event::PointerMoved(search.rect.center()));
    gui.frames(2);
    gui.type_text("x");
    gui.settle();
    assert!(gui.app.palette.is_none(), "{}", gui.describe());
    assert_eq!(gui.text_view().panes[1].doc.lines[0], "xtwo");
}

/// A narrow window shows a search icon where the search box was, before the other buttons,
/// and keeps it while they are left out for want of room.
#[test]
fn a_narrow_window_shows_a_search_icon_in_place_of_the_box() {
    let mut gui = Gui::start("title_search_narrow", None);
    gui.screen = egui::vec2(760.0, 600.0);
    gui.settle();
    let search = title_search(&gui);
    assert!(search.rect.width() < 60.0, "{:?}", search.rect);
    let options = tr("menu.options").trim_end_matches(['.', '…']);
    let options = gui
        .widgets
        .iter()
        .find(|w| w.role == accesskit::Role::Button && w.label == options)
        .unwrap_or_else(|| panic!("no Options button\n{}", gui.describe()));
    assert!(
        search.rect.right() <= options.rect.left(),
        "{:?} {:?}",
        search.rect,
        options.rect
    );
}

/// The narrowest window keeps the search icon in every language, however long its menu titles.
#[test]
fn the_narrowest_window_keeps_the_search_icon_in_every_language() {
    let codes: Vec<String> = crate::i18n::languages()
        .iter()
        .map(|l| l.code.clone())
        .collect();
    assert!(codes.len() > 10, "{codes:?}");
    for code in codes {
        let cfg = Config {
            language: code.clone(),
            ..Config::default()
        };
        let mut gui = Gui::with_config("title_search_narrowest", cfg, None);
        gui.screen = egui::vec2(640.0, 400.0);
        gui.settle();
        let search = title_search(&gui);
        assert!(search.rect.right() <= 640.0, "{code}: {:?}", search.rect);
        let help = tr("menu.help");
        let last = gui
            .widgets
            .iter()
            .find(|w| w.role == accesskit::Role::Button && w.label == help)
            .unwrap_or_else(|| panic!("{code}: no {help} menu\n{}", gui.describe()));
        assert!(
            last.rect.right() <= search.rect.left(),
            "{code}: {:?} {:?}",
            last.rect,
            search.rect
        );
    }
}

/// A status line longer than the window ends before the language, whole for a screen reader.
#[test]
fn a_long_status_line_leaves_the_language_in_view() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("left/a.txt", "one\ntwo\nthree\n"),
            ("right/a.txt", "one\n2\nthree\nfour\n"),
        ],
    );
    let cfg = Config {
        language: "en".into(),
        ..Config::default()
    };
    let mut gui = Gui::with_config(
        "status_narrow",
        cfg,
        Some(OpenRequest {
            paths: vec![d.join("left"), d.join("right")],
            ..Default::default()
        }),
    );
    gui.screen = egui::vec2(640.0, 400.0);
    gui.settle();
    let cfg = gui.app.cfg.clone();
    match gui.app.tabs[0].content.view_mut() {
        Content::Folder(f) => assert!(f.select_rel("a.txt", &cfg)),
        _ => panic!("not a folder compare"),
    }
    gui.settle();
    // Drawn from the left: the texts of the status bar, the language last.
    let bottom = gui.screen.y - 30.0;
    let texts: Vec<(String, Rect, Rect)> = gui
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.pos.y > bottom => Some((
                t.galley.text().to_string(),
                t.visual_bounding_rect(),
                s.clip_rect,
            )),
            _ => None,
        })
        .collect();
    let language = texts
        .iter()
        .find(|(text, ..)| text == "English")
        .unwrap_or_else(|| panic!("no language in {texts:?}"));
    assert!(language.1.right() <= 640.0, "{language:?}");
    let long: Vec<_> = texts
        .iter()
        .filter(|(text, ..)| text != "English")
        .collect();
    assert!(
        long.iter().any(|(text, ..)| text.contains("Unchanged")),
        "the line is no longer long: {texts:?}"
    );
    for (text, rect, clip) in long {
        assert!(
            rect.intersect(*clip).right() <= language.1.left(),
            "{text:?} runs over the language: {rect:?} {language:?}"
        );
    }
}

/// The path fields of the start page start at one edge however wide the sides' names are.
#[test]
fn the_start_pages_path_fields_line_up_with_a_large_font() {
    let cfg = Config {
        language: "de".into(),
        ui_font: crate::config::FontChoice {
            size: 19.5,
            ..Default::default()
        },
        ..Config::default()
    };
    let mut gui = Gui::with_config("start_large_font", cfg, None);
    gui.settle();
    let fields: Vec<Rect> = gui
        .widgets
        .iter()
        .filter(|w| w.role == accesskit::Role::TextInput)
        .map(|w| w.rect)
        .collect();
    assert_eq!(fields.len(), 2, "{}", gui.describe());
    assert_eq!(fields[0].left(), fields[1].left(), "{fields:?}");
}

/// `?` typed into the search box searches for it: Help, which `?` opens elsewhere, stays shut.
#[test]
fn a_question_mark_typed_into_the_search_box_does_not_open_help() {
    let mut gui = Gui::start("title_search_question", None);
    gui.settle();
    let search = title_search(&gui);
    gui.events.push(Event::PointerMoved(search.rect.center()));
    gui.frames(2);
    for pressed in [true, false] {
        gui.events.push(Event::Key {
            key: Key::Questionmark,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        if pressed {
            gui.events.push(Event::Text("?".into()));
        }
        gui.frame();
    }
    gui.settle();
    assert!(!gui.app.help, "{}", gui.describe());
    let query = gui.app.palette.as_ref().map(|(p, _)| p.query().to_string());
    assert_eq!(query.as_deref(), Some("?"));
}

/// Hex digits typed into a binary compare's chosen side stay there, wherever the pointer is.
#[test]
fn the_search_box_leaves_hex_typing_to_a_binary_compare() {
    let dir = tempfile::tempdir().unwrap();
    let (a, b) = (dir.path().join("a.bin"), dir.path().join("b.bin"));
    std::fs::write(&a, [0u8, 1, 2, 3]).unwrap();
    std::fs::write(&b, [0u8, 1, 9, 3]).unwrap();
    let mut gui = Gui::start(
        "title_search_binary",
        Some(OpenRequest {
            paths: vec![a, b],
            kind: Some(FileKind::Binary),
            ..Default::default()
        }),
    );
    gui.settle();
    let Content::Binary(v) = &mut gui.app.tabs[0].content else {
        panic!("binary view");
    };
    v.pane = Some(1);
    gui.frames(2);
    let search = title_search(&gui);
    gui.events.push(Event::PointerMoved(search.rect.center()));
    gui.frames(2);
    gui.type_text("4");
    gui.settle();
    assert!(gui.app.palette.is_none(), "{}", gui.describe());
}

/// A two-way and a three-way folder for the Changes column: values from 20% to every line
/// changed, a conflict in each changed three-way file. Returns the two-way and three-way roots.
fn change_statistics_fixture(d: &Path) -> ([PathBuf; 2], [PathBuf; 3]) {
    let lines = |n: usize, side: &str| -> String {
        (0..10)
            .map(|i| format!("{}{i}\n", if i < n { side } else { "same" }))
            .collect()
    };
    for (name, left, right) in [
        ("sub/a.txt", 2, 6),
        ("sub/b.txt", 4, 8),
        ("all/c.txt", 10, 10),
    ] {
        for (side, n) in [("base", 0), ("left", left), ("right", right)] {
            write(d, &[(&format!("{side}/{name}"), &lines(n, side))]);
        }
    }
    write(
        d,
        &[
            ("two/l/x.txt", &lines(5, "l")),
            ("two/r/x.txt", &lines(0, "r")),
            ("two/l/y.txt", &lines(10, "l")),
            ("two/r/y.txt", &lines(0, "r")),
        ],
    );
    (
        [d.join("two/l"), d.join("two/r")],
        [d.join("left"), d.join("base"), d.join("right")],
    )
}

/// Opens the fixture's folders in two tabs and checks the Changes column of each: every value
/// drawn whole and inside its cell, the title too unless `title_may_shorten`, the widest
/// value among them, and the Extension column inside the window.
fn assert_change_statistics_fit(gui: &mut Gui, case: &str, tree: bool, title_may_shorten: bool) {
    // A value of the column: a percentage, alone or as the three-way pair.
    let value = |text: &str| text.contains('%') && !text.contains(':') && text.len() < 24;
    let title = tr("col.changes");
    // The three-way label may narrow, never below its first value: the folder's total in
    // the tree; a.txt's 2 and 6 of 10 lines in the flat list.
    let three_way = if tree { "30%" } else { "20%" };
    for (tab, expected) in [(1, three_way), (0, "50%")] {
        gui.app.active = tab;
        gui.wait_until(&format!("{case}: {expected}"), |gui| {
            gui.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Text(t)
                    if t.galley.text().starts_with(expected))
            })
        });
        let mut seen = Vec::new();
        for shape in &gui.shapes {
            let egui::Shape::Text(t) = &shape.shape else {
                continue;
            };
            let text = t.galley.text();
            if !(value(text) || text == title) {
                continue;
            }
            let rect = t.galley.rect.translate(t.pos.to_vec2());
            assert!(
                !t.galley.elided || text == title && title_may_shorten,
                "{case}: {text:?} is cut"
            );
            assert!(
                shape.clip_rect.expand(0.5).contains_rect(rect),
                "{case}: {text:?} at {rect:?} overruns {:?}",
                shape.clip_rect
            );
            seen.push(text.to_owned());
        }
        assert!(seen.iter().any(|t| t == title), "{case}: {seen:?}");
        assert!(
            seen.iter().any(|t| t.starts_with(expected)),
            "{case}: {expected} not in {seen:?}"
        );
        assert!(
            seen.iter().any(|t| t.starts_with("100%")),
            "{case}: 100% not in {seen:?}"
        );
        // The columns after it still fit in the window.
        let ext = gui.widget(tr("col.ext")).rect;
        assert!(ext.right() <= gui.screen.x, "{case}: Extension at {ext:?}");
    }
}

/// The Changes column in every built-in language, light, dark and high contrast, the smallest
/// and largest interface fonts, horizontal and vertical tabs, tree and flat lists, with and
/// without the preview, in a wide and a narrow window, across two tabs and a three-way
/// folder: every value is drawn whole, inside the column. So is the title, unless the window
/// is too narrow for every heading, which all shorten alike.
#[test]
fn folder_change_statistics_fit_across_languages_themes_scales_and_tabs() {
    let dir = tempfile::tempdir().unwrap();
    let (two, three) = change_statistics_fixture(dir.path());
    let largest = *crate::config::FontChoice::UI_SIZES.end();
    use crate::config::TabLayoutMode::{Horizontal, Vertical};
    let looks = [
        (
            ThemeMode::Light,
            false,
            Horizontal,
            true,
            false,
            1280.0,
            10.0,
        ),
        (ThemeMode::Dark, true, Vertical, true, true, 1280.0, largest),
        (
            ThemeMode::Light,
            false,
            Vertical,
            false,
            false,
            900.0,
            largest,
        ),
        (ThemeMode::Dark, false, Horizontal, false, true, 900.0, 10.0),
    ];
    for lang in i18n::languages().iter().map(|l| l.code.clone()) {
        for (theme, high_contrast, tabs, tree, preview, width, size) in looks {
            let mut cfg = config();
            cfg.language = lang.clone();
            cfg.theme = theme;
            cfg.high_contrast = high_contrast;
            cfg.tab_layout = tabs;
            cfg.ui_font.size = size;
            cfg.folder_file_pane = preview;
            cfg.tree_mode = tree;
            let mut gui = Gui::with_config("folder_statistics_matrix", cfg, None);
            gui.screen.x = width;
            gui.app.open(compare_folders(&two).unwrap());
            gui.app.open(compare_folders(&three).unwrap());
            let case = format!(
                "{lang} {theme:?} contrast {high_contrast} {tabs:?} tree {tree} \
                 preview {preview} {width}px {size}pt"
            );
            assert_change_statistics_fit(&mut gui, &case, tree, width < 1280.0);
        }
    }
}

/// Across window widths, at the largest font with the tabs down the side and the preview
/// shown, a heading of the Changes or Size columns is cut only when the last column,
/// Extension, has no room left to give it. The fit narrows the columns in steps of an eighth,
/// and the room a step leaves over goes to the headings first: Linux's font once cut the
/// German Changes heading at 1280 pixels while Extension held more than 200 to spare, and the
/// Mac's cut the French one.
#[test]
fn headings_take_the_room_the_last_column_would_have() {
    let dir = tempfile::tempdir().unwrap();
    let (_, three) = change_statistics_fixture(dir.path());
    for lang in ["fr", "de", "it"] {
        let mut cfg = config();
        cfg.language = lang.into();
        cfg.tab_layout = crate::config::TabLayoutMode::Vertical;
        cfg.ui_font.size = *crate::config::FontChoice::UI_SIZES.end();
        cfg.folder_file_pane = true;
        cfg.tree_mode = true;
        let mut gui = Gui::with_config("headings_take_the_room", cfg, None);
        gui.screen.x = 1600.0;
        gui.app.open(compare_folders(&three).unwrap());
        gui.wait_until("30%", |gui| {
            gui.shapes.iter().any(
                |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().starts_with("30%")),
            )
        });
        let mut cut = Vec::new();
        let mut width = 1600.0;
        while width >= 900.0 {
            gui.screen.x = width;
            gui.settle();
            // The last column keeps 40 points; what it holds beyond them was there to give.
            let ext = gui.widget(tr("col.ext")).rect;
            let spare = gui.screen.x - ext.left() - 40.0;
            // The headings from Changes up to Extension: Changes and the three sizes.
            let row = gui.widget(tr("col.changes")).rect;
            for shape in &gui.shapes {
                let egui::Shape::Text(t) = &shape.shape else {
                    continue;
                };
                let at = t.galley.rect.translate(t.pos.to_vec2()).center();
                if !t.galley.elided
                    || !row.y_range().contains(at.y)
                    || !(row.left()..ext.left()).contains(&at.x)
                {
                    continue;
                }
                // A cut heading lacks at most its whole width with its padding and sort mark,
                // which the room left over would have covered.
                let heading = t.galley.text().to_owned();
                let whole = gui
                    .ctx
                    .fonts_mut(|f| {
                        f.layout_no_wrap(
                            heading.clone(),
                            theme::semibold(theme::size::small()),
                            egui::Color32::PLACEHOLDER,
                        )
                    })
                    .size()
                    .x
                    + 2.0 * gui.ctx.global_style().spacing.button_padding.x
                    + theme::icon_px(14.0)
                    + 12.0;
                if spare >= whole {
                    cut.push(format!(
                        "{lang} {width}px: {heading:?}, {spare:.0} to spare"
                    ));
                }
            }
            width -= 20.0;
        }
        assert!(cut.is_empty(), "headings cut with room left: {cut:#?}");
    }
}

/// The folder list's last column, which takes what the others leave, fits the window on the
/// very frame the list narrows. egui_extras keeps a resizable column's width until the frame
/// ends, so it once ran out of the window for that frame, its heading uncut: with the tabs'
/// sidebar settling, the Extension heading overran a 900-pixel window on Linux.
#[test]
fn the_folder_lists_last_column_fits_on_the_frame_the_list_narrows() {
    let dir = tempfile::tempdir().unwrap();
    let (two, _) = change_statistics_fixture(dir.path());
    let mut gui = Gui::start("last_column_narrows", compare_folders(&two));
    gui.settle();
    // A striped row paints each cell's background half a gap wider than the cell: the last
    // one ends where the last column does.
    let rows = |gui: &Gui| {
        let top = gui.widget("x.txt").rect.top();
        let bottom = gui.widget("y.txt").rect.bottom();
        gui.shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.rect.top() < bottom && r.rect.bottom() > top => {
                    Some(r.rect.right())
                }
                _ => None,
            })
            .fold(0.0, f32::max)
    };
    assert!(rows(&gui) > 0.0, "no row backgrounds");
    for _ in 0..8 {
        gui.screen.x -= 16.0;
        gui.frame();
        let right = rows(&gui);
        assert!(
            right <= gui.screen.x + 0.5,
            "{} wide: a row runs to {right}",
            gui.screen.x
        );
    }
}

/// The smallest window, displays scaled to 125, 150 and 200%, and both color-blind themes in
/// light and dark: the Changes column keeps its values whole and inside the list.
#[test]
fn folder_change_statistics_fit_the_smallest_window_scaled_displays_and_color_blind_themes() {
    let dir = tempfile::tempdir().unwrap();
    let (two, three) = change_statistics_fixture(dir.path());
    let presets = [
        include_str!("../../assets/themes/colorblind-blue-orange.json"),
        include_str!("../../assets/themes/colorblind-teal-rose.json"),
    ];
    // (window in pixels, display scale, color-blind preset, dark)
    let mut cases = vec![(crate::ui::theme::MIN_WINDOW, 1.0, None, false)];
    for scale in [1.25, 1.5, 2.0] {
        cases.push((SCREEN, scale, None, false));
    }
    for preset in 0..presets.len() {
        for dark in [false, true] {
            cases.push((SCREEN, 1.0, Some(preset), dark));
        }
    }
    for (pixels, scale, preset, dark) in cases {
        let mut cfg = config();
        cfg.theme = if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        if let Some(preset) = preset {
            let theme = crate::ui::theme_file::import(presets[preset]).unwrap();
            cfg.light_colors = theme.light.unwrap();
            cfg.dark_colors = theme.dark.unwrap();
        }
        cfg.folder_file_pane = false;
        cfg.tree_mode = true;
        let mut gui = Gui::with_config("folder_statistics_scaled", cfg, None);
        gui.scale = scale;
        // The window keeps its size in pixels: a scaled display has fewer points.
        gui.screen = pixels / scale;
        gui.app.open(compare_folders(&two).unwrap());
        gui.app.open(compare_folders(&three).unwrap());
        let case = format!("{pixels:?} px at {scale}x, preset {preset:?}, dark {dark}");
        let narrow = gui.screen.x < 1280.0;
        assert_change_statistics_fit(&mut gui, &case, true, narrow);
        assert_eq!(gui.ctx.pixels_per_point(), scale, "{case}");
    }
}

#[path = "guide_workflow_tests.rs"]
mod guide_workflows;

#[path = "format_tests.rs"]
mod formats;

/// Runs a command as the menus do.
fn command(gui: &mut Gui, cmd: Cmd) {
    let ctx = gui.ctx.clone();
    gui.app.run(cmd, &ctx);
    gui.settle();
}

fn large_view(gui: &mut Gui, tab: usize) -> &mut LargeView {
    match &mut gui.app.tabs[tab].content {
        Content::Large(v) => v,
        _ => panic!("not a tab of large files"),
    }
}

fn in_parts() -> Config {
    Config {
        large_files: large_file::Mode::Always,
        ..config()
    }
}

/// Large text files open read-only and compared in parts, are walked and searched through, and
/// give a part, or all, of themselves to an ordinary comparison.
#[test]
fn large_text_files_are_compared_in_parts_without_being_held() {
    let dir = tempfile::tempdir().unwrap();
    let mut lines: Vec<String> = (0..5000).map(|i| format!("line {i}\n")).collect();
    let left = lines.concat();
    lines[4000] = "line 4000 changed\n".into();
    lines.remove(2000);
    lines.insert(10, "inserted\n".into());
    write(dir.path(), &[("a.log", &left), ("b.log", &lines.concat())]);
    let paths = [dir.path().join("a.log"), dir.path().join("b.log")];
    let mut gui = Gui::with_config("large_text", in_parts(), compare(&paths));
    gui.wait_until(
        "the comparison",
        |gui| matches!(&gui.app.tabs[0].content, Content::Large(v) if v.is_ready()),
    );
    assert!(gui.shows("– / 3") && gui.shows_text("5000 lines"));
    let skipped = tr(OPT_MOVED);
    assert!(gui.shows_text(&trf("large.skipped", &[("options", skipped.into())])));
    command(&mut gui, Cmd::NextDiff);
    command(&mut gui, Cmd::NextDiff);
    assert!(gui.shows("2 / 3"));
    assert!(gui.app.tabs[0].status_line().contains("Line 2001"));
    command(&mut gui, Cmd::LastDiff);
    assert!(gui.app.tabs[0].status_line().contains("Line 4001"));

    command(&mut gui, Cmd::Find);
    gui.type_text("LINE 123$");
    gui.click(tr("label.regex"));
    gui.key(Modifiers::NONE, Key::F3);
    gui.wait_until("the line", |gui| {
        gui.app.tabs[0].status_line().contains("Line 124")
    });
    gui.key(Modifiers::NONE, Key::Escape);
    assert_eq!(gui.app.tabs.len(), 1, "Escape closes the search only");
    command(&mut gui, Cmd::GotoLine);
    gui.type_text("3000");
    gui.key(Modifiers::NONE, Key::Enter);
    assert!(gui.app.tabs[0].status_line().contains("Line 3000"));

    let patch = dir.path().join("p.patch");
    large_view(&mut gui, 0).write_patch(patch.clone());
    gui.wait_until("the patch", |_| patch.exists());
    let patch = std::fs::read_to_string(&patch).unwrap();
    assert!(patch.contains("\n+inserted\n") && patch.contains("\n-line 2000\n"));

    // A part of them is an ordinary comparison, which has the options that were left out.
    command(&mut gui, Cmd::FirstDiff);
    gui.click(tr("large.open_part"));
    gui.wait_until("the part", |gui| gui.app.tabs.len() == 2);
    let part = gui.text_view();
    assert_eq!(part.panes[1].doc.lines[10], "inserted");
    assert!(part
        .panes
        .iter()
        .all(|p| p.doc.read_only && p.doc.lines.len() < 200));
    gui.app.active = 0;
    gui.settle();
    gui.click(tr("large.open_whole"));
    gui.wait_until("the files", |gui| gui.app.tabs.len() == 3);
    assert_eq!(gui.text_view().panes[0].doc.lines.len(), 5000);
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// The window stays open while a patch is written, and shows the tab that can cancel it.
#[test]
fn quitting_waits_for_a_patch_of_large_files() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("a.log", "one\n"), ("b.log", "two\n")]);
    let paths = [dir.path().join("a.log"), dir.path().join("b.log")];
    let mut gui = Gui::with_config("large_quit", in_parts(), compare(&paths));
    gui.wait_until(
        "the comparison",
        |gui| matches!(&gui.app.tabs[0].content, Content::Large(v) if v.is_ready()),
    );
    let patch = dir.path().join("p.patch");
    let _go = large_view(&mut gui, 0).write_slowly(patch.clone());
    gui.app.showing_start = true;
    gui.close_asked = true;
    gui.frames(2);
    let told = trf(
        "large.still_writing",
        &[("file", patch.display().to_string())],
    );
    assert!(!gui.closed && gui.shows_text(&told));
    assert!(!gui.app.showing_start && gui.app.prompt.is_none());

    large_view(&mut gui, 0).cancel();
    gui.close_asked = true;
    gui.frames(2);
    assert!(gui.closed);
}

/// Nor is a patch stopped by going on to the next file of the folders.
#[test]
fn the_next_file_waits_for_a_patch_of_large_files() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    for (side, text) in [("l", "one\n"), ("r", "two\n")] {
        let files = [
            (&*format!("{side}/a.log"), text),
            (&*format!("{side}/b.log"), text),
        ];
        write(d, &files);
    }
    let roots = [d.join("l"), d.join("r")];
    let mut gui = Gui::with_config("large_next", in_parts(), compare_folders(&roots));
    gui.click("a.log");
    gui.key(Modifiers::NONE, Key::Enter);
    let ready = |gui: &Gui, name: &str| {
        let Some(tab) = gui.app.tabs.get(1) else {
            return false;
        };
        let named = tab.origin.as_ref().is_some_and(|o| o.rel == name);
        named && matches!(&tab.content, Content::Large(v) if v.is_ready())
    };
    gui.wait_until("the comparison", |gui| ready(gui, "a.log"));
    let patch = d.join("p.patch");
    let _go = large_view(&mut gui, 1).write_slowly(patch.clone());
    gui.key(ALT, Key::ArrowDown);
    gui.key(ALT, Key::ArrowDown);
    gui.frames(2);
    let told = trf(
        "large.still_writing",
        &[("file", patch.display().to_string())],
    );
    assert!(gui.shows_text(&told));
    assert!(ready(&gui, "a.log") && large_view(&mut gui, 1).still_writing().is_some());

    large_view(&mut gui, 1).cancel();
    gui.key(ALT, Key::ArrowDown);
    gui.wait_until("the next file", |gui| ready(gui, "b.log"));
}

/// A comparison opened as another kind is of the same files, to be edited and saved like them:
/// a web page as its text, and the merge of a file of folders into its base.
#[test]
fn files_compared_as_another_kind_can_be_edited_and_saved_where_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    let page = |word: &str| format!("<html><body><p>{word}</p></body></html>\n");
    write(d, &[("a.html", &page("one")), ("b.html", &page("two"))]);
    let paths = [d.join("a.html"), d.join("b.html")];
    let mut request = compare(&paths);
    request.as_mut().unwrap().read_only = vec![false, true];
    let mut gui = Gui::start("page_as_text", request);
    command(&mut gui, Cmd::CompareAs(FileKind::Text));
    gui.wait_until("the text", |gui| gui.app.tabs.len() == 2);
    let locked: Vec<bool> = gui
        .text_view()
        .panes
        .iter()
        .map(|p| p.doc.read_only)
        .collect();
    assert_eq!(locked, [false, true]);

    for (side, text) in [("l", "new\n"), ("b", "old\n"), ("r", "old\n")] {
        write(d, &[(&format!("{side}/a.txt"), text)]);
    }
    let roots = ["l", "b", "r"].map(|side| d.join(side));
    let mut gui = Gui::with_config("merge_as_text", config(), compare_folders(&roots));
    gui.click("a.txt");
    gui.key(Modifiers::NONE, Key::Enter);
    gui.wait_until("the file", |gui| gui.app.tabs.len() == 2);
    command(&mut gui, Cmd::CompareAs(FileKind::Text));
    gui.wait_until("the file again", |gui| gui.app.tabs.len() == 3);
    active_text_view_mut(&mut gui).auto_merge();
    gui.frames(2);
    gui.app.run(Cmd::Save, &gui.ctx);
    gui.settle();
    gui.click(tr("merge.overwrite_input"));
    gui.settle();
    assert_eq!(read(&d.join("b/a.txt")), "new\n");
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

/// SVG files open as text, with a button that compares what they look like; there, another one
/// leads back. Other files have neither.
#[test]
fn svg_files_are_compared_as_images_and_back_with_a_button() {
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("samples");
    let files = |name: &str| ["left", "right"].map(|s| samples.join(s).join(name));
    let mut gui = Gui::start("svg_as_image", compare(&files("formats/gauge.svg")));
    let as_kind = |kind| format!("{}: {}", tr("cmd.compare_as"), tr(kind));
    let (as_image, as_text) = (as_kind("kind.image"), as_kind("kind.text"));
    assert!(!gui.text_view().diff.blocks.is_empty());
    gui.click(&as_image);
    gui.wait_until("the drawings", |gui| gui.app.tabs.len() == 2);
    gui.frames(2);
    {
        let Content::Image(v) = &gui.app.tabs[1].content else {
            panic!("the drawings are not compared as images");
        };
        // A bar grew and a lamp changed its color.
        assert_eq!(v.diff_position(), (None, 2));
        assert!(!v.is_modified());
    }
    assert!(gui.shows_text("96×64 → 2112×1408"));
    gui.click(&as_text);
    gui.wait_until("the text", |gui| gui.app.tabs.len() == 3);
    gui.frames(2);
    assert!(matches!(gui.app.tabs[2].content, Content::Text(_)));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());

    for other in ["formats/gauge.bmp", "config/deploy.yaml"] {
        let gui = Gui::start("no_svg", compare(&files(other)));
        assert!(!gui.shows_text(&as_image) && !gui.shows_text(&as_text));
    }
}

/// A project keeps what is special to a comparison in parts: its rules, and the sides that are
/// not to be edited once the files are opened as a whole.
#[test]
fn a_project_of_large_files_keeps_their_rules_and_locks() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("a.log", "one\n"), ("b.log", "two\n")]);
    let paths = [dir.path().join("a.log"), dir.path().join("b.log")];
    let mut request = compare(&paths);
    let asked = request.as_mut().unwrap();
    asked.read_only = vec![true, false];
    asked.rules = Some(String::new());
    let gui = Gui::with_config("large_project", in_parts(), request);
    assert!(matches!(gui.app.tabs[0].content, Content::Large(_)));
    let project = gui.app.tabs[0].project().unwrap();
    assert_eq!(project.read_only, [true, false]);
    assert_eq!(project.rules.as_deref(), Some(""));
}

/// Large files opened as a whole are the same files: a copy of a file on a server is written
/// back there and lives on without the first tab, and revisions stay as they are.
#[test]
fn large_files_opened_whole_stay_what_they_are() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), &[("b.txt", "one\n2\n")]);
    remote::fake::install(remote::fake::Server::new().file("/srv/a.txt", "one\ntwo\n"));
    let whole = |gui: &mut Gui| {
        gui.settle();
        gui.click(tr("large.open_whole"));
        gui.wait_until("the files", |gui| gui.app.tabs.len() == 2);
        gui.app.close_tab(0, false);
        gui.frames(2);
        assert_eq!(gui.app.tabs.len(), 1);
    };
    for background in [false, true] {
        let mut gui = Gui::with_config("large_remote", in_parts(), None);
        if background {
            gui.app.background_open_bytes = 1;
        }
        fetch_to_start_page(&mut gui, 0, "/srv/a.txt");
        gui.app.start_paths[2] = dir.path().join("b.txt").display().to_string();
        gui.frame();
        gui.click(tr("btn.compare"));
        gui.wait_until("the comparison", |gui| gui.app.tabs.len() == 1);
        assert!(matches!(gui.app.tabs[0].content, Content::Large(_)));
        whole(&mut gui);
        active_text_view_mut(&mut gui).place_caret(0, (0, 3), false);
        gui.events.push(Event::Text("!".into()));
        gui.frames(2);
        gui.key(CMD, Key::S);
        gui.frames(3);
        assert!(gui.errors().is_empty(), "{:?}", gui.errors());
        let marks = if background { "!!" } else { "!" };
        assert_eq!(
            remote::fake::entry("/srv/a.txt"),
            Some(Some(format!("one{marks}\ntwo\n").into_bytes()))
        );
    }
    remote::fake::uninstall();

    let git = |args: &[&str]| {
        let mut run = std::process::Command::new("git");
        let done = run.args(args).current_dir(dir.path()).output().unwrap();
        assert!(done.status.success(), "{done:?}");
    };
    git(&["init", "-q"]);
    for text in ["one\n", "two\n"] {
        write(dir.path(), &[("b.txt", text)]);
        git(&["add", "b.txt"]);
        let me = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        git(&[&me[..], &["commit", "-qm", "c"]].concat());
    }
    let mut gui = Gui::with_config("large_revisions", in_parts(), None);
    let request = crate::core::revisions::Request {
        path: dir.path().join("b.txt"),
        left: "HEAD^".into(),
        right: "HEAD".into(),
        ..Default::default()
    };
    let stop = std::sync::atomic::AtomicBool::new(false);
    let capture = crate::core::revisions::capture(&request, &stop).unwrap();
    gui.app.show_revisions(capture).unwrap();
    whole(&mut gui);
    let tab = &gui.app.tabs[0];
    assert!(tab.recent.is_some() && tab.pins.iter().all(Option::is_some));
    let panes = &gui.text_view().panes;
    assert!(panes.iter().all(|p| p.doc.read_only));
    assert!(panes[0].doc.path.as_ref().unwrap().is_file());
    assert!(panes[0].doc.description.is_some());
}

const OPT_MOVED: &str = "opt.detect_moved";

/// Large files opened with the rules of a folder comparison are still compared in parts, by
/// those rules, and are again when the session is reopened.
#[test]
fn large_files_keep_the_rules_they_were_opened_with() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(
        d,
        &[
            ("a.log", "one\n# built 1\nthree\n"),
            ("b.log", "one\n# built 2\nthree\n"),
            ("built.oxrules", "{ \"ignore_lines\": [\"^# built\"] }"),
        ],
    );
    let rules = d.join("built.oxrules").display().to_string();
    let mut gui = Gui::with_config("large_rules", in_parts(), None);
    gui.app.open(OpenRequest {
        rules: Some(rules.clone()),
        ..compare(&[d.join("a.log"), d.join("b.log")]).unwrap()
    });
    let compared = |gui: &Gui, n: usize| match &gui.app.tabs[n].content {
        Content::Large(v) if v.is_ready() => v.outcome(),
        _ => None,
    };
    gui.wait_until("the comparison", |gui| compared(gui, 0).is_some());
    assert_eq!(compared(&gui, 0), Some(Outcome::Identical));
    let saved = gui.app.session_tabs();
    assert_eq!(saved[0].rules.as_ref(), Some(&rules));

    gui.app.use_rules(0, String::new());
    gui.frames(2);
    gui.wait_until("the comparison without rules", |gui| {
        compared(gui, 0) == Some(Outcome::Different)
    });
    let (_, failed) = gui.app.open_saved_tabs(&saved, 0);
    assert_eq!((failed, gui.app.tabs.len()), (0, 2));
    gui.wait_until("the reopened comparison", |gui| compared(gui, 1).is_some());
    assert_eq!(compared(&gui, 1), Some(Outcome::Identical));
}

/// A file that changes is not said to be the same or different any more, nothing is written of
/// it, and it can be compared again.
#[test]
fn large_files_that_change_are_no_longer_called_compared() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        &[("a.log", "one\ntwo\n"), ("b.log", "one\ntwo\n")],
    );
    let paths = [dir.path().join("a.log"), dir.path().join("b.log")];
    let mut gui = Gui::with_config("large_changed", in_parts(), compare(&paths));
    gui.wait_until("the comparison", |gui| gui.shows_text(tr("msg.identical")));
    std::fs::write(&paths[1], "one\n2\nthree\n").unwrap();
    gui.time += 2.0;
    gui.settle();
    assert!(gui.shows_text(tr("large.changed")), "{}", gui.describe());
    assert_eq!(gui.app.tabs[0].content.outcome(), None);
    large_view(&mut gui, 0).export_report();
    assert_eq!(large_view(&mut gui, 0).status, tr("large.not_complete"));
    gui.click(tr("large.again"));
    gui.wait_until("the comparison", |gui| gui.shows("– / 1"));

    large_view(&mut gui, 0).refresh();
    large_view(&mut gui, 0).cancel();
    gui.settle();
    assert!(gui.shows_text(tr("large.stopped")));
    assert_eq!(gui.app.tabs[0].content.outcome(), None);
}

/// A part of a UTF-16 file has the mark that tells what it is, wherever in the file it begins.
#[test]
fn a_part_of_a_large_utf16_file_is_read_as_the_file_is() {
    let dir = tempfile::tempdir().unwrap();
    let text = |last: &str| -> String {
        let lines: String = (0..2000).map(|i| format!("Zeile {i} ü\n")).collect();
        format!("\u{feff}{lines}{last}\n")
    };
    let paths = [("a.log", "alt"), ("b.log", "neu")].map(|(name, last)| {
        let path = dir.path().join(name);
        let text = text(last);
        let bytes = text.encode_utf16().flat_map(u16::to_le_bytes);
        std::fs::write(&path, bytes.collect::<Vec<u8>>()).unwrap();
        path
    });
    let mut gui = Gui::with_config("large_utf16", in_parts(), compare(&paths));
    gui.wait_until("the comparison", |gui| gui.shows("– / 1"));
    command(&mut gui, Cmd::NextDiff);
    large_view(&mut gui, 0).open_as_part();
    gui.wait_until("the part", |gui| gui.app.tabs.len() == 2);
    gui.settle();
    let Content::Text(part) = &gui.app.tabs[1].content else {
        panic!("not opened as text")
    };
    let doc = &part.panes[1].doc;
    assert!(doc.lines.len() < 2000 && doc.bom, "{}", doc.lines.len());
    assert_eq!(doc.lines.last().unwrap(), "neu");
    assert_eq!(part.diff.blocks.len(), 1);
}

/// A byte that differs behind 4 GiB is found, shown and exported at its place.
#[test]
#[ignore = "reads two files of 5 GiB; needs a file system with sparse files"]
fn large_binary_files_are_shown_beyond_four_gibibytes() {
    use std::io::{Seek, SeekFrom, Write};
    let dir = tempfile::tempdir().unwrap();
    let paths = [dir.path().join("a.bin"), dir.path().join("b.bin")];
    let at = (4u64 << 30) + 0x1_2345;
    for (path, byte) in paths.iter().zip([1u8, 2]) {
        let mut file = std::fs::File::create(path).unwrap();
        file.set_len(5 << 30).unwrap();
        file.seek(SeekFrom::Start(at)).unwrap();
        file.write_all(&[byte]).unwrap();
    }
    let config = Config {
        binary_moved_blocks: false,
        ..config()
    };
    let mut gui = Gui::with_config("large_offsets", config, compare(&paths));
    for _ in 0..600 {
        if large_view(&mut gui, 0).is_ready() && !large_view(&mut gui, 0).is_running() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        gui.settle();
    }
    assert!(gui.shows("– / 1"), "{}", gui.describe());
    command(&mut gui, Cmd::NextDiff);
    let status = gui.app.tabs[0].status_line();
    assert!(status.contains(&format!("0x{at:08X}")), "{status}");
    let to = dir.path().join("range.bin");
    large_view(&mut gui, 0).write_range(1, at - 1..at + 2, to.clone());
    let note = dir.path().join("range.bin.json");
    gui.wait_until("the range", |_| note.exists());
    assert_eq!(std::fs::read(&to).unwrap(), [0, 2, 0]);
    let note = std::fs::read_to_string(&note).unwrap();
    assert!(note.contains(&(at - 1).to_string()), "{note}");
}

/// Large binary files show their bytes, find masked bytes, and put a moved block side by side.
#[test]
fn large_binary_files_show_moved_blocks_side_by_side_and_give_ranges() {
    let dir = tempfile::tempdir().unwrap();
    let mut seed = 9u64;
    let mut left: Vec<u8> = (0..60_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 32) as u8
        })
        .collect();
    left[0] = 0;
    let mut right = left.clone();
    right.splice(1000..1000, [7u8; 100]);
    right[50_103] = left[50_003] ^ 1;
    let paths = [dir.path().join("a.bin"), dir.path().join("b.bin")];
    std::fs::write(&paths[0], &left).unwrap();
    std::fs::write(&paths[1], &right).unwrap();
    let mut gui = Gui::with_config("large_binary", in_parts(), compare(&paths));
    gui.wait_until("the moved blocks", |gui| {
        matches!(&gui.app.tabs[0].content, Content::Large(v) if v.is_ready() && !v.is_running())
    });
    command(&mut gui, Cmd::GotoLine);
    gui.type_text("0x4000");
    gui.key(Modifiers::NONE, Key::Enter);
    let at = trf(
        "binary.moved_at",
        &[("side", "Right".into()), ("offset", "00004064".into())],
    );
    assert!(gui.shows_text(&at), "{}", gui.describe());
    gui.click(tr("binary.moved_partner"));
    assert!(gui.app.tabs[0].status_line().contains("0x00004064"));
    // Side by side, no byte of the block differs from the one beside it.
    let view = large_view(&mut gui, 0);
    assert_eq!(view.side_by_side(0x4000), Some(0x4064));
    gui.click(tr("large.same_offsets"));
    assert_eq!(large_view(&mut gui, 0).side_by_side(0x4000), Some(0x4000));

    let query = format!(
        "{:02X} ?? {:02X} {:02X}",
        right[50_103], right[50_105], right[50_106]
    );
    command(&mut gui, Cmd::Find);
    gui.type_text(&query);
    gui.key(Modifiers::NONE, Key::Enter);
    gui.wait_until("the bytes", |gui| {
        gui.app.tabs[0].status_line().contains("(50103)")
    });
    gui.key(Modifiers::NONE, Key::Escape);
    let to = dir.path().join("range.bin");
    large_view(&mut gui, 0).write_range(1, 50_100..50_110, to.clone());
    let note = dir.path().join("range.bin.json");
    gui.wait_until("the range", |_| note.exists());
    assert_eq!(std::fs::read(&to).unwrap(), &right[50_100..50_110]);
    let report = dir.path().join("r.json");
    large_view(&mut gui, 0).write_report(&report);
    let report = std::fs::read_to_string(&report).unwrap();
    assert!(report.contains("\"moved\"") && report.contains("\"differing_bytes\""));

    // Of a file that changed, nothing is shown that was read before.
    std::fs::write(&paths[1], &left[..30_000]).unwrap();
    gui.time += 2.0;
    gui.settle();
    assert!(gui.shows_text(tr("large.changed")), "{}", gui.describe());
    assert!(gui.shows(tr("large.again")) && !gui.shows_text("00004000"));
    assert!(gui.errors().is_empty(), "{:?}", gui.errors());
}

#[path = "gui_tests/outline.rs"]
mod outline;
