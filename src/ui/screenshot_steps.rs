//! The steps `OXIDEMERGE_SCREENSHOT_COMMAND` runs before a documentation picture is taken:
//! commands of the command palette, clicks and right-clicks on widgets found by their names, a
//! pointer resting on one for its tooltip or submenu, and files selected in a folder compare.
//! They let a picture show a panel, a dialog, a menu or a tooltip no single command opens.

use super::commands::{Cmd, PALETTE};
use egui::{accesskit, Event, Pos2, Rect};
use std::collections::VecDeque;

/// One step before the picture.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    /// A command of the command palette, named by its label key, such as `cmd.sync_folders`.
    Run(Cmd),
    /// `click:<name>`: a click on the topmost widget with that name. The name is a label key,
    /// shown in the window's language, or the words themselves.
    Click(String),
    /// `right-click:<name>`: a click with the secondary button on the topmost widget with that
    /// name, as `click:` names it: what opens a context menu.
    RightClick(String),
    /// `select:<path>`: the file or folder at that path, relative to the compared folders, made
    /// the folder compare's current item, its folders opened.
    Select(String),
    /// `type:<text>`: the text typed into the field that has the keyboard, such as one a click
    /// went into.
    Type(String),
    /// `key:<name>`: a key pressed and let go, named as egui names keys: `Escape`, `Enter`,
    /// `Tab`, `ArrowDown`.
    Key(egui::Key),
    /// `hover:<name>`: the pointer moved onto the topmost widget with that name, clickable or
    /// not, and left there until the picture is taken, so that its tooltip shows, or the
    /// submenu of a menu's item opens. Named as for `click:`. A later click moves it.
    Hover(String),
}

/// The steps of `spec`, separated by `;`, or what is wrong with one of them.
pub fn parse(spec: &str) -> Result<VecDeque<Step>, String> {
    spec.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| {
            // A label key reads in the window's language; anything else stays as written.
            let widget = |name: &str, what: &str| {
                let name = name.trim();
                if name.is_empty() {
                    return Err(format!("{s}: no name to {what}"));
                }
                Ok(crate::i18n::translation(name).unwrap_or(name).to_string())
            };
            if let Some(name) = s.strip_prefix("click:") {
                widget(name, "click").map(Step::Click)
            } else if let Some(name) = s.strip_prefix("right-click:") {
                widget(name, "right-click").map(Step::RightClick)
            } else if let Some(name) = s.strip_prefix("hover:") {
                widget(name, "hover over").map(Step::Hover)
            } else if let Some(name) = s.strip_prefix("key:") {
                egui::Key::from_name(name.trim())
                    .map(Step::Key)
                    .ok_or_else(|| format!("{s}: no such key"))
            } else if let Some(text) = s.strip_prefix("type:") {
                Ok(Step::Type(text.to_string()))
            } else if let Some(path) = s.strip_prefix("select:") {
                let path = path.trim().trim_matches('/').replace('\\', "/");
                if path.is_empty() {
                    return Err(format!("{s}: no path to select"));
                }
                Ok(Step::Select(path))
            } else {
                PALETTE
                    .iter()
                    .find(|c| c.label() == s)
                    .map(|c| Step::Run(*c))
                    .ok_or_else(|| format!("{s}: no such command"))
            }
        })
        .collect()
}

/// How a `hover:` step stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hovering {
    /// No widget of that name is drawn yet, or a click is still being given to the window.
    Waiting,
    /// The pointer is on the widget, for its tooltip to show.
    Resting,
    /// The pointer has rested long enough: the step is done, and the pointer stays.
    Done,
}

/// A widget of the last frame: its name, where it is, and whether it takes clicks.
#[derive(Clone, Debug)]
struct Named {
    id: accesskit::NodeId,
    name: String,
    rect: Rect,
    clickable: bool,
}

/// Reads the widgets of each frame from its accessibility tree, and feeds the window the
/// pointer events of a click, a frame apart, as a hand on the mouse would.
#[derive(Default)]
pub struct StepPlugin {
    widgets: Vec<Named>,
    events: VecDeque<Event>,
    click_target: Option<accesskit::NodeId>,
    click_delivered: bool,
    /// When the `hover:` step under way moved the pointer, in the window's time.
    hover_since: Option<f64>,
    /// Whether a `hover:` step left the pointer where it is, for the picture.
    holding: bool,
}

impl StepPlugin {
    /// The topmost widget that takes clicks named `name`, with or without the key that runs it ("Open  (⌘O)");
    /// failing that, the topmost whose name starts with it, as a button that names what it
    /// shows after its words, or holds it, as a row of a tree named by its state first.
    fn find(&self, name: &str) -> Option<&Named> {
        self.find_where(name, |w| w.clickable)
    }

    /// As [`Self::find`], among the widgets `fits` allows.
    fn find_where(&self, name: &str, fits: impl Fn(&Named) -> bool) -> Option<&Named> {
        let topmost = || self.widgets.iter().rev().filter(|w| fits(w));
        topmost()
            .find(|w| named(&w.name, name))
            .or_else(|| topmost().find(|w| w.name.starts_with(name)))
            .or_else(|| topmost().find(|w| w.name.contains(name)))
    }

    /// The names of the widgets shown, each once, to say what a click could have been on.
    pub fn names(&self) -> Vec<&str> {
        let mut seen = std::collections::HashSet::new();
        self.widgets
            .iter()
            .map(|w| w.name.as_str())
            .filter(|n| !n.trim().is_empty() && seen.insert(*n))
            .collect()
    }

    /// Presses `key` and lets it go.
    pub fn press(&mut self, key: egui::Key) {
        let event = |pressed| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        self.events.push_back(event(true));
        self.events.push_back(event(false));
    }

    /// Types `text` into the field that has the keyboard.
    pub fn type_text(&mut self, text: &str) {
        self.events.push_back(Event::Text(text.to_string()));
    }

    /// Starts or polls a click with `button`. The step succeeds after egui delivers it to the
    /// named widget.
    pub fn click_named(&mut self, name: &str, button: egui::PointerButton) -> bool {
        if self.clicking() {
            return false;
        }
        if std::mem::take(&mut self.click_delivered) {
            return true;
        }
        if let Some(widget) = self.find(name) {
            let pos = widget.rect.center();
            self.click_target = Some(widget.id);
            self.click(pos, button);
        }
        false
    }

    /// Starts or polls a hover at `now`, the window's time. The step is done once the pointer
    /// has rested on the named widget for `rest` seconds: long enough for its tooltip to show.
    /// The next hover starts afresh, on its own widget.
    pub fn hover_named(&mut self, name: &str, now: f64, rest: f64) -> Hovering {
        if let Some(since) = self.hover_since {
            if now - since < rest {
                return Hovering::Resting;
            }
            self.hover_since = None;
            return Hovering::Done;
        }
        if self.clicking() {
            return Hovering::Waiting;
        }
        let Some(widget) = self.find_where(name, |_| true) else {
            return Hovering::Waiting;
        };
        self.events
            .push_back(Event::PointerMoved(widget.rect.center()));
        self.hover_since = Some(now);
        self.holding = true;
        Hovering::Resting
    }

    /// Whether a `hover:` step holds the pointer where it left it: the window must not clear
    /// it, as it does in every other frame of a picture.
    pub fn hovering(&self) -> bool {
        self.holding
    }

    /// Clicks at `at`: the pointer moves there, presses, lets go and leaves the window, so that
    /// nothing is drawn as hovered in the picture.
    fn click(&mut self, at: Pos2, button: egui::PointerButton) {
        // A click moves the pointer away from where a hover left it.
        self.hover_since = None;
        self.holding = false;
        let press = |pressed| Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.events.push_back(Event::PointerMoved(at));
        self.events.push_back(press(true));
        self.events.push_back(press(false));
        self.events.push_back(Event::PointerGone);
    }

    /// Whether events of a click are still to be given to the window.
    pub fn clicking(&self) -> bool {
        !self.events.is_empty()
    }
}

/// Whether a widget's `label` is `name`, perhaps followed by its key in parentheses.
fn named(label: &str, name: &str) -> bool {
    label
        .strip_prefix(name)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with("  ("))
}

impl egui::Plugin for StepPlugin {
    fn debug_name(&self) -> &'static str {
        "screenshot steps"
    }

    fn input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if let Some(event) = self.events.pop_front() {
            input.events.push(event);
        }
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        if let Some(tree) = &output.platform_output.accesskit_update {
            self.widgets = widgets_of(tree);
        }
        if let Some(target) = self.click_target {
            match self.events.front() {
                Some(Event::PointerButton { pressed: true, .. }) => {
                    // The move has landed. Skip the press if another widget covers this point.
                    let hovered = ctx.interaction_snapshot(|i| {
                        i.hovered.iter().any(|id| id.accesskit_id() == target)
                    });
                    if !hovered {
                        self.click_target = None;
                        self.events.clear();
                        self.events.push_back(Event::PointerGone);
                    }
                }
                Some(Event::PointerGone) => {
                    // The release has landed. A moved or covered target must be retried.
                    self.click_delivered = ctx.interaction_snapshot(|i| {
                        i.clicked.is_some_and(|id| id.accesskit_id() == target)
                    });
                    self.click_target = None;
                }
                _ => {}
            }
        }
    }
}

/// The named widgets of `tree`, drawn first first.
fn widgets_of(tree: &accesskit::TreeUpdate) -> Vec<Named> {
    let nodes: std::collections::HashMap<accesskit::NodeId, &accesskit::Node> =
        tree.nodes.iter().map(|(id, n)| (*id, n)).collect();
    let mut stack = vec![tree.tree.as_ref().map_or(tree.focus, |t| t.root)];
    let mut out = Vec::new();
    while let Some(id) = stack.pop() {
        let Some(n) = nodes.get(&id) else { continue };
        stack.extend(n.children().iter().rev());
        // A combo box is named by the caption it is labelled by; plain text by its words.
        let caption = n
            .labelled_by()
            .iter()
            .find_map(|id| nodes.get(id).and_then(|c| c.label().or(c.value())));
        let (Some(name), Some(b)) = (n.label().or(caption).or(n.value()), n.bounds()) else {
            continue;
        };
        out.push(Named {
            id,
            name: name.to_string(),
            rect: Rect::from_min_max(
                Pos2::new(b.x0 as f32, b.y0 as f32),
                Pos2::new(b.x1 as f32, b.y1 as f32),
            ),
            clickable: !n.is_disabled()
                && n.role() != accesskit::Role::Label
                && n.supports_action(accesskit::Action::Click),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_commands_clicks_and_selections() {
        let steps = parse(
            " cmd.next_diff ; click:Edit;select:/src/main.rs;type:config;key:Escape;hover: 50% ;\
             right-click:col.changes",
        )
        .unwrap();
        assert_eq!(
            Vec::from(steps),
            vec![
                Step::Run(Cmd::NextDiff),
                Step::Click("Edit".into()),
                Step::Select("src/main.rs".into()),
                Step::Type("config".into()),
                Step::Key(egui::Key::Escape),
                Step::Hover("50%".into()),
                Step::RightClick(crate::i18n::tr("col.changes").into()),
            ]
        );
        assert!(parse("right-click:")
            .unwrap_err()
            .contains("no name to right-click"));
        assert_eq!(
            Vec::from(parse("hover:col.changes").unwrap()),
            vec![Step::Hover(crate::i18n::tr("col.changes").into())]
        );
        assert!(parse("hover:")
            .unwrap_err()
            .contains("no name to hover over"));
        // A label key is clicked by its words.
        let key = "cmd.inline_view";
        assert_eq!(
            Vec::from(parse(&format!("click:{key}")).unwrap()),
            vec![Step::Click(crate::i18n::tr(key).into())]
        );
        assert!(parse("cmd.nothing")
            .unwrap_err()
            .contains("no such command"));
        assert!(parse("click: ").is_err());
        assert!(parse("select:/").is_err());
        assert!(parse("key:Nope").unwrap_err().contains("no such key"));
        assert!(parse("").unwrap().is_empty());
    }

    #[test]
    fn a_click_moves_presses_lets_go_and_leaves() {
        let mut p = StepPlugin::default();
        p.click(Pos2::new(10.0, 20.0), egui::PointerButton::Primary);
        let mut raw = egui::RawInput::default();
        let ctx = egui::Context::default();
        let mut seen = Vec::new();
        while p.clicking() {
            raw.events.clear();
            egui::Plugin::input_hook(&mut p, &ctx, &mut raw);
            seen.extend(raw.events.clone());
        }
        assert!(matches!(seen[0], Event::PointerMoved(_)));
        assert!(matches!(
            seen[1],
            Event::PointerButton { pressed: true, .. }
        ));
        assert!(matches!(
            seen[2],
            Event::PointerButton { pressed: false, .. }
        ));
        assert!(matches!(seen[3], Event::PointerGone));
        assert!(named("Open  (⌘O)", "Open") && named("Open", "Open") && !named("Opened", "Open"));
    }

    #[test]
    fn a_name_is_found_whole_first_then_by_its_start() {
        let w = |name: &str, x: f32| Named {
            id: accesskit::NodeId(1),
            name: name.into(),
            rect: Rect::from_min_size(Pos2::new(x, 0.0), egui::vec2(10.0, 10.0)),
            clickable: true,
        };
        let p = StepPlugin {
            widgets: vec![
                w("Edit", 0.0),
                w("View as collection <c:book> (4)", 50.0),
                w("Edit", 100.0),
                w(
                    "Contains changes · 4 changes: <cat:catalog> | <c:catalog>",
                    150.0,
                ),
            ],
            ..Default::default()
        };
        // The topmost of two, drawn last.
        assert_eq!(p.find("Edit").unwrap().rect.left(), 100.0);
        assert_eq!(p.find("View as collection").unwrap().rect.left(), 50.0);
        assert_eq!(p.find("<cat:catalog>").unwrap().rect.left(), 150.0);
        assert!(p.find("Nothing").is_none());
        // One that takes no clicks is passed over.
        let mut p = p;
        p.widgets[2].clickable = false;
        assert_eq!(p.find("Edit").unwrap().rect.left(), 0.0);
        assert_eq!(
            p.names(),
            vec![
                "Edit",
                "View as collection <c:book> (4)",
                "Contains changes · 4 changes: <cat:catalog> | <c:catalog>"
            ]
        );
    }

    #[test]
    fn a_hover_rests_on_a_label_until_its_tooltip_shows_and_a_click_ends_it() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.plugin_or_default::<StepPlugin>();
        let tip = "What the value means";
        let mut time = 0.0;
        let frame = |ctx: &egui::Context, time: f64| {
            let input = egui::RawInput {
                time: Some(time),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                ui.add(egui::Label::new("Caption").selectable(false));
                ui.add(egui::Label::new("50%").selectable(false))
                    .on_hover_text(tip);
            });
            output.textures_delta.clear();
            fn has(shape: &egui::Shape, text: &str) -> bool {
                match shape {
                    egui::Shape::Text(t) => t.galley.text() == text,
                    egui::Shape::Vec(shapes) => shapes.iter().any(|s| has(s, text)),
                    _ => false,
                }
            }
            output.shapes.iter().any(|s| has(&s.shape, tip))
        };
        frame(&ctx, time);
        let rest = f64::from(ctx.global_style().interaction.tooltip_delay) + 0.25;
        let center = |ctx: &egui::Context, name: &str| {
            ctx.with_plugin(|p: &mut StepPlugin| {
                p.find_where(name, |_| true).unwrap().rect.center()
            })
            .unwrap()
        };
        let hover = |ctx: &egui::Context, time: &mut f64, name: &str| {
            let start = *time;
            let mut shown = false;
            for _ in 0..120 {
                *time += 1.0 / 60.0;
                let state = ctx
                    .with_plugin(|p: &mut StepPlugin| p.hover_named(name, *time, rest))
                    .unwrap();
                if state == Hovering::Done {
                    // Done once the pointer has rested long enough; by then the tooltip shows.
                    assert!(*time - start >= rest);
                    return shown;
                }
                assert_eq!(state, Hovering::Resting, "{name}");
                shown = frame(ctx, *time);
                assert!(ctx.with_plugin(|p: &mut StepPlugin| p.hovering()).unwrap());
            }
            panic!("{name}: never done");
        };
        assert!(hover(&ctx, &mut time, "50%"), "no tooltip");
        assert_eq!(
            ctx.input(|i| i.pointer.hover_pos()),
            Some(center(&ctx, "50%"))
        );
        // A label takes no clicks, yet a hover finds it.
        assert!(ctx
            .with_plugin(|p: &mut StepPlugin| p.find("50%").is_none())
            .unwrap());
        // The next hover moves the pointer to its own widget, and the pointer stays there.
        assert!(!hover(&ctx, &mut time, "Caption"));
        assert_eq!(
            ctx.input(|i| i.pointer.hover_pos()),
            Some(center(&ctx, "Caption"))
        );
        assert!(ctx.with_plugin(|p: &mut StepPlugin| p.hovering()).unwrap());
        ctx.with_plugin(|p: &mut StepPlugin| {
            p.click(Pos2::ZERO, egui::PointerButton::Primary);
            assert!(!p.hovering());
            // Nothing of that name: the step waits, and counts toward its timeout.
            p.events.clear();
            assert_eq!(p.hover_named("Nothing", time, rest), Hovering::Waiting);
        })
        .unwrap();
    }

    #[test]
    fn static_and_selectable_labels_are_skipped_as_click_targets() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        ctx.plugin_or_default::<StepPlugin>();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.add(egui::Label::new("Caption").selectable(false));
            ui.add(egui::Label::new("Selectable caption").selectable(true));
            let _ = ui.button("Button");
        });
        output.textures_delta.clear();
        ctx.with_plugin(|p: &mut StepPlugin| {
            assert!(p.names().contains(&"Caption"));
            assert!(p.names().contains(&"Selectable caption"));
            assert!(p.find("Caption").is_none());
            assert!(p.find("Selectable caption").is_none());
            assert!(p.find("Button").is_some());
        })
        .unwrap();
    }
}
