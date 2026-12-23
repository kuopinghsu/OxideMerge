//! How far apart the numbers of a table matched by key are: the figures of each column, where
//! in the table they differ, the rules they are judged by, and the formulas and formats of a
//! workbook apart from its values.
use super::*;
use crate::core::decimal::Decimal;
use crate::core::extract::workbook::address;
use crate::core::table_match;
use crate::core::table_report::{self, FormulaKind, Presence, TableProfile, Uncertain};
use crate::core::table_rules::{ColumnRule, Compiled, Judged, Kind, Verdict};
use crate::core::table_stats::{self, Stretch, Survey};

/// What the panel shows, and the work it waits for.
#[derive(Default)]
pub(super) struct Measure {
    pub open: bool,
    survey: Option<Survey>,
    job: Option<super::super::analysis::Task<Survey>>,
    /// The rows with the largest difference in a pair of columns first.
    pub sort: Option<Sorted>,
    /// The rule being typed for a column of the left side, by its name.
    editing: Option<RuleEdit>,
    /// What loading or saving a profile did.
    note: String,
    workbook: Option<WorkbookView>,
}

pub(super) struct Sorted {
    pair: usize,
    rows: Vec<usize>,
}

struct RuleEdit {
    rule: ColumnRule,
    absolute: String,
    /// In percent, as the tolerance of the whole table is typed.
    relative: String,
    error: String,
}

struct WorkbookView {
    /// Closed, the report is kept for the next time.
    open: bool,
    job: Option<super::super::analysis::Task<table_report::Report>>,
    found: Option<Result<table_report::Report, String>>,
}

impl Measure {
    /// The rows are others: what was found of them does not hold any more.
    pub fn reset(&mut self) {
        self.survey = None;
        self.job = None;
        self.sort = None;
        self.workbook = None;
    }

    pub fn shows(&self) -> bool {
        self.open || self.workbook.as_ref().is_some_and(|w| w.open)
    }

    pub fn outside(&self) -> usize {
        self.survey.as_ref().map_or(0, |s| s.outside.len())
    }

    pub fn is_outside(&self, row: usize) -> bool {
        let survey = self.survey.as_ref();
        survey.is_some_and(|s| s.outside.binary_search(&row).is_ok())
    }

    /// `rows`, of which each is in the table once, in the order asked for.
    pub fn sorted(&self, rows: Vec<usize>) -> Vec<usize> {
        let Some(sort) = &self.sort else {
            return rows;
        };
        let listed: HashSet<usize> = rows.into_iter().collect();
        let order = sort.rows.iter().copied();
        order.filter(|row| listed.contains(row)).collect()
    }
}

fn verdict_text(verdict: Verdict) -> &'static str {
    tr(match verdict {
        Verdict::Equal => "table.verdict_equal",
        Verdict::Within => "table.verdict_within",
        Verdict::Outside => "table.verdict_outside",
        Verdict::Different => "table.state_modified",
        Verdict::Missing => "table.verdict_missing",
        Verdict::Invalid => "table.verdict_invalid",
        Verdict::Ignored => "table.verdict_ignored",
    })
}

fn signed(value: &Decimal) -> String {
    let sign = if value.is_negative() || value.is_zero() {
        ""
    } else {
        "+"
    };
    format!("{sign}{value}")
}

/// A number for reading, not longer than a cell of the panel has room for.
fn short(value: &Decimal) -> String {
    let text = value.to_string();
    if text.len() <= 12 {
        return text;
    }
    let near = value.to_f64();
    match near.abs() {
        size if (1e-4..1e9).contains(&size) => format!("{near:.6}"),
        _ => format!("{near:.4e}"),
    }
}

impl TextView {
    /// The two cells of the selected row in the column pair of `column` on side `p`, judged.
    fn judged(&self, row: usize, p: usize, column: usize) -> Option<(usize, Judged)> {
        let diff = self.keyed()?;
        let pair = diff.columns.iter().position(|c| c[p] == Some(column))?;
        let tables = self.pair_of_tables()?;
        let records = diff.rows.get(row).filter(|r| !r.header)?.records;
        let cells = table_match::CellText::new(&self.opts);
        let eq = |a: &str, b: &str| cells.same(a, b);
        let judged = diff.judge([&tables[0], &tables[1]], records, pair, &eq)?;
        Some((pair, judged))
    }

    fn pair_of_tables(&self) -> Option<[Arc<table::Table>; 2]> {
        match (self.table.docs.first(), self.table.docs.get(1)) {
            (Some(Ok(a)), Some(Ok(b))) => Some([a.clone(), b.clone()]),
            _ => None,
        }
    }

    /// What is told of two numbers of a table matched by key: the difference, in percent too,
    /// what was allowed and whether that was enough. Nothing for other cells.
    pub(super) fn measured_texts(&self, row: usize, p: usize, column: usize) -> Vec<String> {
        self.measured(row, p, column).unwrap_or_default()
    }

    fn measured(&self, row: usize, p: usize, column: usize) -> Option<Vec<String>> {
        let (pair, judged) = self.judged(row, p, column)?;
        let rule = &self.keyed()?.rules[pair];
        let Some(delta) = &judged.delta else {
            let told = matches!(
                judged.verdict,
                Verdict::Missing | Verdict::Invalid | Verdict::Ignored
            );
            return told.then(|| vec![verdict_text(judged.verdict).to_owned()]);
        };
        let unit = match rule.unit.as_str() {
            "" => String::new(),
            unit => format!(" {unit}"),
        };
        if delta.is_zero() && judged.verdict == Verdict::Equal {
            return None;
        }
        let change = format!("{}{unit}", signed(delta));
        let mut parts = vec![trf("table.difference", &[("value", change)])];
        parts.extend(judged.percent().map(|p| format!("{p:+.3}%")));
        let limits = limits(rule);
        if !limits.is_empty() {
            parts.push(trf("table.tolerance_is", &[("value", limits)]));
        }
        parts.push(verdict_text(judged.verdict).to_owned());
        Some(parts)
    }

    /// The figures of each column with a rule of its own, in words for a report.
    pub(super) fn column_report_lines(&self, diff: &TableDiff) -> Vec<String> {
        let Some(tables) = self
            .pair_of_tables()
            .filter(|_| !self.table_match.rules.is_empty())
        else {
            return Vec::new();
        };
        let cells = table_match::CellText::new(&self.opts);
        let eq = |a: &str, b: &str| cells.same(a, b);
        let tables = [&*tables[0], &*tables[1]];
        let columns = table_stats::columns(tables, diff, &eq, &|| false).unwrap_or_default();
        let ruled = columns
            .iter()
            .filter(|c| self.rule_name(c.pair).is_some() && c.measured + c.missing + c.invalid > 0);
        let told = |key: &'static str, value: String| format!("{}: {value}", tr(key));
        ruled
            .map(|c| {
                let mut parts = Vec::new();
                let limits = limits(&diff.rules[c.pair]);
                if !limits.is_empty() {
                    parts.push(trf("table.tolerance_is", &[("value", limits)]));
                }
                for (key, count) in [
                    ("table.measure_pairs", c.measured),
                    ("table.verdict_equal", c.equal),
                    ("table.verdict_within", c.within),
                    ("table.verdict_outside", c.outside),
                    ("table.verdict_missing", c.missing),
                    ("table.verdict_invalid", c.invalid),
                ] {
                    parts.push(told(key, count.to_string()));
                }
                if let Some(spread) = &c.absolute {
                    parts.push(told("table.measure_median", short(&spread.median)));
                    parts.push(told("table.measure_mean", format!("{:.6}", spread.mean)));
                    parts.push(told("table.measure_max", short(&spread.max)));
                }
                format!("{}: {}", self.pair_title(c.pair), parts.join(" · "))
            })
            .collect()
    }

    /// Measures the rows when something needs it: at once, or for large tables apart from the
    /// window.
    pub(super) fn update_measure(&mut self, ctx: &egui::Context) {
        if let Some(job) = &mut self.table.measure.job {
            match job.poll() {
                Some(result) => {
                    self.table.measure.survey = Some(result.unwrap_or_default());
                    self.table.measure.job = None;
                }
                None => ctx.request_repaint_after(std::time::Duration::from_millis(60)),
            }
            return;
        }
        let measure = &self.table.measure;
        let needed = measure.open || self.table.filter == RowFilter::Outside;
        if !needed || measure.survey.is_some() {
            return;
        }
        let (Some(diff), Some(tables)) = (self.keyed().cloned(), self.pair_of_tables()) else {
            return;
        };
        let records: usize = tables.iter().map(|t| t.records.len()).sum();
        let cells = table_match::CellText::new(&self.opts);
        let survey = move |stop: &dyn Fn() -> bool| {
            let eq = |a: &str, b: &str| cells.same(a, b);
            table_stats::survey([&tables[0], &tables[1]], &diff, &eq, stop).unwrap_or_default()
        };
        if records <= self.table.background_at.unwrap_or(BACKGROUND_RECORDS) {
            self.table.measure.survey = Some(survey(&|| false));
            return;
        }
        self.table.measure.job = Some(super::super::analysis::Task::start(move |cancel, _| {
            Ok(survey(&|| {
                cancel.load(std::sync::atomic::Ordering::Relaxed)
            }))
        }));
    }

    fn sort_by_difference(&mut self, pair: usize) {
        if self
            .table
            .measure
            .sort
            .take()
            .is_some_and(|s| s.pair == pair)
        {
            return;
        }
        let (Some(diff), Some(tables)) = (self.keyed(), self.pair_of_tables()) else {
            return;
        };
        let cells = table_match::CellText::new(&self.opts);
        let eq = |a: &str, b: &str| cells.same(a, b);
        let tables = [&*tables[0], &*tables[1]];
        let rows = table_stats::largest_first(tables, diff, pair, &eq, &|| false);
        self.table.measure.sort = rows.map(|rows| Sorted { pair, rows });
        self.table.restore_scroll = true;
        self.table.scroll = 0.0;
    }

    /// The panel with the figures of each column.
    pub(super) fn measure_window(&mut self, ui: &Ui, c: &Colors) {
        if !self.table.measure.open {
            return;
        }
        let mut close = ui.input(|i| i.key_pressed(Key::Escape)) && self.table.edit.is_none();
        let mut act = None;
        let title = tr("table.measure_title");
        widgets::fixed_dialog_window(ui.ctx(), title, widgets::dialog_size::PANEL)
            .id(self.id.with("measure"))
            .show(ui.ctx(), |ui| {
                close |= widgets::dialog_title(ui, title);
                if let Some(job) = &self.table.measure.job {
                    job.status(ui);
                    return;
                }
                act = self.measure_body(ui, c);
            });
        match act {
            Some(Act::Go(row, pair)) => {
                let columns = self.keyed().map(|d| d.columns[pair]);
                if let Some([Some(left), _]) = columns {
                    self.reveal_table_row(row);
                    self.select_table_row(row, 0, left);
                    self.table.scroll_to_row = Some(row);
                    // It lies over the row.
                    close = true;
                }
            }
            Some(Act::Sort(pair)) => self.sort_by_difference(pair),
            Some(Act::Edit(pair)) => self.edit_rule(pair),
            Some(Act::Apply) => self.apply_rule(),
            Some(Act::Drop) => {
                if let Some(edit) = self.table.measure.editing.take() {
                    let mut m = self.table_match.clone();
                    m.rules
                        .retain(|r| r.column.trim() != edit.rule.column.trim());
                    self.set_table_match(m);
                }
            }
            Some(Act::Load) => self.ask_profile(),
            Some(Act::Save) => self.save_profile(),
            None => {}
        }
        if close {
            self.table.measure.open = false;
            self.table.measure.editing = None;
        }
    }

    fn measure_body(&mut self, ui: &mut Ui, c: &Colors) -> Option<Act> {
        let mut act = self.measure_columns(ui, c);
        ui.separator();
        if let Some(edit) = &mut self.table.measure.editing {
            if let Some(done) = rule_ui(ui, edit, c) {
                act = Some(done);
            }
            ui.separator();
        }
        ui.horizontal_wrapped(|ui| {
            if widgets::bar_secondary_button(ui, tr("table.profile_load")).clicked() {
                act = Some(Act::Load);
            }
            if widgets::bar_secondary_button(ui, tr("table.profile_save")).clicked() {
                act = Some(Act::Save);
            }
            if !self.table.measure.note.is_empty() {
                ui.label(&self.table.measure.note);
            }
        });
        act
    }

    fn measure_columns(&self, ui: &mut Ui, c: &Colors) -> Option<Act> {
        let mut act = None;
        let Some(diff) = self.keyed() else {
            ui.label(tr("table.measure_need_key"));
            return None;
        };
        let survey = self.table.measure.survey.as_ref()?;
        let left_out = table_stats::excluded(diff);
        ui.label(trf(
            "table.measure_excluded",
            &[
                ("added", left_out.added.to_string()),
                ("removed", left_out.removed.to_string()),
                ("ambiguous", left_out.ambiguous.to_string()),
            ],
        ));
        ui.add_space(f32::from(theme::space::SM));
        let sort = self.table.measure.sort.as_ref().map(|s| s.pair);
        let height = (ui.ctx().content_rect().height() - 320.0).max(140.0);
        let heads = [
            "table.column",
            "table.measure_where",
            "table.measure_pairs",
            "table.verdict_equal",
            "table.verdict_within",
            "table.verdict_outside",
            "table.measure_left_out",
            "table.measure_median",
            "table.measure_mean",
            "table.measure_max",
        ];
        egui::ScrollArea::both()
            .id_salt(self.id.with("measure_scroll"))
            // A dialog as high as its content leaves only a line without this.
            .min_scrolled_height(height)
            .max_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                egui::Grid::new(self.id.with("measure_grid"))
                    .striped(true)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        for head in heads {
                            ui.strong(tr(head));
                        }
                        ui.end_row();
                        for (stats, stretches) in survey.columns.iter().zip(&survey.stretches) {
                            let pair = stats.pair;
                            let name = self.pair_title(pair);
                            let edit = widgets::bar_secondary_button(ui, &name)
                                .on_hover_text(tr("tip.table_rule"));
                            if edit.clicked() {
                                act = Some(Act::Edit(pair));
                            }
                            match &stats.absolute {
                                Some(spread) => {
                                    let row = strip(ui, &name, stretches, &spread.max, c);
                                    if let Some(row) = row {
                                        act = Some(Act::Go(row, pair));
                                    }
                                }
                                None => {
                                    ui.weak("—");
                                }
                            }
                            for count in [stats.measured, stats.equal, stats.within] {
                                ui.monospace(count.to_string());
                            }
                            // Told by a sign as well as by its colour.
                            match stats.outside {
                                0 => ui.monospace("0"),
                                n => ui.colored_label(c.ui.warning, format!("⚠ {n}")),
                            };
                            let left_out = [
                                ("table.verdict_missing", stats.missing),
                                ("table.verdict_invalid", stats.invalid),
                                ("table.measure_text", stats.text),
                            ];
                            let total: usize = left_out.iter().map(|(_, n)| n).sum();
                            let why = left_out.iter().filter(|(_, n)| *n > 0);
                            let why: Vec<_> =
                                why.map(|(key, n)| format!("{}: {n}", tr(key))).collect();
                            let label = ui.monospace(total.to_string());
                            if !why.is_empty() {
                                label.on_hover_text(why.join("\n"));
                            }
                            let Some(spread) = &stats.absolute else {
                                for _ in 0..3 {
                                    ui.weak("—");
                                }
                                ui.end_row();
                                continue;
                            };
                            ui.monospace(short(&spread.median));
                            ui.monospace(format!("{:.6}", spread.mean));
                            let sorted = sort == Some(pair);
                            let mark = if sorted { "▼ " } else { "" };
                            let largest = format!("{mark}{}", short(&spread.max));
                            let button = widgets::bar_secondary_button(ui, &largest);
                            if button.on_hover_text(tr("tip.table_sort_delta")).clicked() {
                                act = Some(Act::Sort(pair));
                            }
                            ui.end_row();
                        }
                    });
            });
        act
    }

    fn pair_title(&self, pair: usize) -> String {
        let Some(columns) = self.keyed().map(|d| d.columns[pair]) else {
            return String::new();
        };
        let title = |side: usize| Some(self.column_title(side, columns[side]?));
        let name = title(0).or_else(|| title(1)).unwrap_or_default();
        match self.keyed().map(|d| d.rules[pair].unit.as_str()) {
            Some("") | None => name,
            Some(unit) => format!("{name} [{unit}]"),
        }
    }

    /// The name a rule for column pair `pair` has: the column's own, or its place when it has
    /// none or shares it.
    fn rule_name(&self, pair: usize) -> Option<String> {
        let column = self.keyed()?.columns[pair][0]?;
        let names = self.first_row(0);
        let name = names.get(column).filter(|_| self.table_match.header);
        let once = name.filter(|n| !n.is_empty() && names.iter().filter(|x| x == n).count() == 1);
        Some(once.cloned().unwrap_or_else(|| format!("#{}", column + 1)))
    }

    fn edit_rule(&mut self, pair: usize) {
        let Some(column) = self.rule_name(pair) else {
            return;
        };
        let m = &self.table_match;
        let place = self.keyed().and_then(|d| d.columns[pair][0]);
        let header = if m.header {
            self.first_row(0)
        } else {
            Vec::new()
        };
        let name = place.and_then(|c| header.get(c)).map(|name| name.trim());
        // What the column is compared by now is what is changed: its own rule, or that of all
        // columns, or the tolerance of the table, of which it gets one of its own.
        let limit = |value: f64| {
            (value > 0.0)
                .then(|| value.to_string().parse().ok())
                .flatten()
        };
        let rule = match table_match::rule_of(&m.rules, name.unwrap_or_default(), place) {
            Some(i) if m.rules[i].column.trim() != "*" => m.rules[i].clone(),
            Some(i) => ColumnRule {
                column,
                ..m.rules[i].clone()
            },
            None => ColumnRule {
                column,
                absolute: limit(m.abs_tolerance),
                relative: limit(m.rel_tolerance),
                ..ColumnRule::default()
            },
        };
        let text = |n: &Option<serde_json::Number>| n.as_ref().map(ToString::to_string);
        let relative = text(&rule.relative).and_then(|r| Decimal::parse(&r));
        self.table.measure.editing = Some(RuleEdit {
            absolute: text(&rule.absolute).unwrap_or_default(),
            relative: relative.as_ref().map(percent_of).unwrap_or_default(),
            rule,
            error: String::new(),
        });
    }

    fn apply_rule(&mut self) {
        let Some(edit) = &mut self.table.measure.editing else {
            return;
        };
        let limit = |text: &str, factor: &str| -> Result<Option<serde_json::Number>, String> {
            if text.trim().is_empty() {
                return Ok(None);
            }
            let number = Decimal::parse(text.trim());
            let number = number.and_then(|n| n.times(&Decimal::parse(factor)?));
            let number = number.and_then(|n| serde_json::from_str(&n.to_string()).ok());
            let refused = || {
                trf(
                    "table.rule_number_bad",
                    &[("value", text.trim().to_owned())],
                )
            };
            number.map(Some).ok_or_else(refused)
        };
        let read = || -> Result<ColumnRule, String> {
            let numeric = !matches!(edit.rule.kind, Kind::Text | Kind::Ignore);
            let limits = [limit(&edit.absolute, "1")?, limit(&edit.relative, "0.01")?];
            let [absolute, relative] = if numeric { limits } else { [None, None] };
            let rule = ColumnRule {
                absolute,
                relative,
                ..edit.rule.clone()
            };
            rule.compile().map_err(|e| format!("{e:#}"))?;
            Ok(rule)
        };
        match read() {
            Ok(rule) => {
                let mut m = self.table_match.clone();
                match m
                    .rules
                    .iter_mut()
                    .find(|r| r.column.trim() == rule.column.trim())
                {
                    Some(old) => *old = rule,
                    None => m.rules.push(rule),
                }
                self.table.measure.editing = None;
                self.set_table_match(m);
            }
            Err(error) => edit.error = error,
        }
    }

    fn ask_profile(&mut self) {
        let dialog = rfd::FileDialog::new().add_filter("JSON", &["json"]);
        if let Some(path) = dialog.ask_file() {
            self.load_profile(&path);
        }
    }

    /// Takes the settings of the profile at `path`: those of the sheet shown, or of the table.
    pub(crate) fn load_profile(&mut self, path: &std::path::Path) {
        match TableProfile::load(path) {
            Ok(profile) => {
                let mut m = profile.for_sheet(&self.table_sheet).clone();
                if !m.by_key() {
                    // It says how the columns are compared, but not by which to match.
                    m.keys.clone_from(&self.table_match.keys);
                    m.header |= self.table_match.header && m.by_key();
                }
                self.table_profile = Some(Box::new(profile));
                self.table.measure.workbook = None;
                let file = path.display().to_string();
                self.table.measure.note = trf("table.profile_loaded", &[("file", file)]);
                self.table.measure.editing = None;
                self.set_table_match(m);
            }
            Err(e) => self.table.measure.note = format!("{e:#}"),
        }
    }

    fn save_profile(&mut self) {
        let dialog = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .set_file_name("table-profile.json");
        if let Some(path) = dialog.ask_save() {
            self.save_profile_to(&path);
        }
    }

    /// Writes the settings in use to `path`. The other sheets of a profile that was loaded, or
    /// that is there already, keep theirs.
    pub(crate) fn save_profile_to(&mut self, path: &std::path::Path) {
        let there = path
            .exists()
            .then(|| TableProfile::load(path).ok())
            .flatten();
        let mut profile = there
            .or_else(|| self.table_profile.as_deref().cloned())
            .unwrap_or_else(|| TableProfile::new(TableMatch::default()));
        self.keep_settings(&mut profile);
        let write = || -> anyhow::Result<()> {
            let text = serde_json::to_string_pretty(&profile)? + "\n";
            crate::core::fsutil::write_atomic(path, text.as_bytes())?;
            Ok(())
        };
        let file = path.display().to_string();
        self.table.measure.note = match write() {
            Ok(()) => trf("table.profile_saved", &[("file", file)]),
            Err(e) => format!("{file}: {e:#}"),
        };
        self.table_profile = Some(Box::new(profile));
    }

    /// Puts the settings in use into `profile`, for the sheet shown or for the table.
    fn keep_settings(&self, profile: &mut TableProfile) {
        let settings = self.table_match.clone();
        if self.table_sheet.is_empty() {
            profile.table = settings;
        } else {
            profile.sheets.insert(self.table_sheet.clone(), settings);
        }
    }

    /// Compares the formulas, merged ranges and number formats of the two workbooks, apart from
    /// the window, with the records matched as they are in the view.
    pub(super) fn open_workbook_differences(&mut self) {
        if let Some(view) = &mut self.table.measure.workbook {
            view.open = true;
            return;
        }
        let paths: Vec<_> = self.spreadsheets().into_iter().flatten().collect();
        let Ok([left, right]) = <[std::path::PathBuf; 2]>::try_from(paths) else {
            return;
        };
        let mut profile = self
            .table_profile
            .as_deref()
            .cloned()
            .unwrap_or_else(|| TableProfile::new(TableMatch::default()));
        self.keep_settings(&mut profile);
        profile.workbook = table_report::Parts {
            values: false,
            formulas: true,
            merges: true,
            formats: true,
        };
        let options = self.opts.clone();
        self.table.measure.workbook = Some(WorkbookView {
            open: true,
            found: None,
            job: Some(super::super::analysis::Task::start(move |_, _| {
                table_report::compare([&left, &right], &profile, &options)
            })),
        });
    }

    pub(super) fn workbook_window(&mut self, ui: &Ui, c: &Colors) {
        let view = self.table.measure.workbook.as_mut();
        let Some(view) = view.filter(|view| view.open) else {
            return;
        };
        if let Some(result) = view.job.as_mut().and_then(|job| job.poll()) {
            view.found = Some(result.map_err(|e| format!("{e:#}")));
            view.job = None;
        }
        let mut close = ui.input(|i| i.key_pressed(Key::Escape));
        let mut go = None;
        let title = tr("table.workbook_title");
        widgets::fixed_dialog_window(ui.ctx(), title, widgets::dialog_size::PANEL)
            .id(self.id.with("workbook_differences"))
            .show(ui.ctx(), |ui| {
                close |= widgets::dialog_title(ui, title);
                if let Some(job) = &view.job {
                    job.status(ui);
                }
                let report = match &view.found {
                    Some(Ok(report)) => report,
                    Some(Err(error)) => {
                        ui.colored_label(c.ui.warning, error);
                        return;
                    }
                    None => return,
                };
                ui.label(tr("table.workbook_hint"));
                for note in &report.notes {
                    ui.colored_label(c.ui.warning, note);
                }
                go = workbook_list(ui, self.id, report, c);
            });
        view.open = !close && go.is_none();
        // Without a result, it is done again the next time.
        if close && !matches!(view.found, Some(Ok(_))) {
            self.table.measure.workbook = None;
        }
        if let Some((sheet, cell)) = go {
            self.go_to_workbook_cell(&sheet, cell);
        }
    }

    /// Selects a cell of the workbooks, given by its sheet, side, and row and column in it.
    fn go_to_workbook_cell(&mut self, name: &str, (side, (row, column)): Place) {
        let start = match self.sheet_ranges() {
            Some(ranges) => {
                let found = ranges[side].iter().find(|(n, _)| n == name);
                let Some((_, range)) = found else { return };
                // The heading of the sheet comes before its first row.
                range.start + 1
            }
            None => 0,
        };
        let rows = &self.table.diff.rows;
        let Some(index) = rows.iter().position(|r| r.line(side) == Some(start + row)) else {
            return;
        };
        self.reveal_table_row(index);
        self.select_table_row(index, side, column);
        self.table.scroll_to_row = Some(index);
    }
}

#[cfg(test)]
impl TextView {
    pub fn report_lines(&self) -> Vec<String> {
        self.table_report_lines(self.keyed().unwrap())
    }

    pub fn listed_rows(&self) -> usize {
        self.table_rows().len()
    }

    /// The record of the selected cell, headings of sheets counted, and its column.
    pub fn selected_cell(&self) -> Option<(usize, usize)> {
        let row = self.table.diff.rows.get(self.table_cursor()?)?;
        Some((row.line(self.active_pane)?, self.table.column))
    }
}

/// A side with a row and column of a sheet.
type Place = (usize, (usize, usize));

enum Act {
    Go(usize, usize),
    Sort(usize),
    Edit(usize),
    Apply,
    Drop,
    Load,
    Save,
}

/// How far apart two values of a column may be, or nothing when they have to be the same.
fn limits(rule: &Compiled) -> String {
    let unit = match rule.unit.as_str() {
        "" => String::new(),
        unit => format!(" {unit}"),
    };
    let absolute = rule.tolerance.absolute.as_ref();
    let relative = rule.tolerance.relative.as_ref();
    let limits: Vec<String> = absolute
        .map(|limit| format!("±{limit}{unit}"))
        .into_iter()
        .chain(relative.map(|limit| format!("±{}%", percent_of(limit))))
        .collect();
    limits.join(" / ")
}

/// A fraction in percent, exactly.
fn percent_of(fraction: &Decimal) -> String {
    let hundred = Decimal::parse("100").expect("a number");
    let percent = fraction.times(&hundred);
    percent.unwrap_or_else(|| fraction.clone()).to_string()
}

/// Where the differences of a column are, from the first row on the left to the last on the
/// right: the darker, the larger. Rows out of tolerance have a mark above as well. A click
/// goes to the largest difference there.
fn strip(
    ui: &mut Ui,
    name: &str,
    stretches: &[Stretch],
    largest: &Decimal,
    c: &Colors,
) -> Option<usize> {
    const WIDTH: f32 = 5.0;
    let size = vec2(WIDTH * stretches.len() as f32, 18.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let outside: usize = stretches.iter().map(|s| s.outside).sum();
    let measured: usize = stretches.iter().map(|s| s.measured).sum();
    let told = |outside: usize, measured: usize, largest: &Decimal| {
        trf(
            "table.measure_stretch",
            &[
                ("outside", outside.to_string()),
                ("count", measured.to_string()),
                ("value", short(largest)),
            ],
        )
    };
    response.widget_info(|| {
        let text = format!("{name}: {}", told(outside, measured, largest));
        egui::WidgetInfo::labeled(egui::accesskit::Role::Button, true, text)
    });
    let most = largest.to_f64();
    let painter = ui.painter();
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, ui.visuals().weak_text_color()),
        StrokeKind::Outside,
    );
    for (i, part) in stretches.iter().enumerate() {
        let left = rect.left() + i as f32 * WIDTH;
        let share = match &part.largest {
            Some((value, _)) if most > 0.0 => (value.to_f64() / most).clamp(0.0, 1.0) as f32,
            _ => 0.0,
        };
        if share > 0.0 {
            // The smallest difference can still be seen.
            let color = c.ui.warning.gamma_multiply(0.2 + 0.8 * share);
            let bar = egui::Rect::from_min_max(
                pos2(left, rect.top() + 4.0),
                pos2(left + WIDTH, rect.bottom()),
            );
            painter.rect_filled(bar, 0.0, color);
        }
        if part.outside > 0 {
            let ink = ui.visuals().text_color();
            let top = pos2(left + WIDTH / 2.0, rect.top() + 2.0);
            painter.circle_filled(top, 1.6, ink);
        }
    }
    let here = response.hover_pos().and_then(|at| {
        let part = ((at.x - rect.left()) / WIDTH) as usize;
        stretches.get(part)
    });
    let clicked = response.clicked();
    if let Some((part, (value, _))) = here.and_then(|p| Some((p, p.largest.as_ref()?))) {
        response.on_hover_text(told(part.outside, part.measured, value));
    }
    if !clicked {
        return None;
    }
    // From the keyboard, to the largest difference of all.
    let part = here.or_else(|| {
        let value = |p: &&Stretch| p.largest.as_ref().map(|(v, _)| v.clone());
        stretches
            .iter()
            .filter(|p| p.largest.is_some())
            .max_by(|a, b| match (value(a), value(b)) {
                (Some(a), Some(b)) => a.cmp_abs(&b),
                _ => std::cmp::Ordering::Equal,
            })
    });
    part.and_then(|p| p.largest.as_ref()).map(|(_, row)| *row)
}

fn rule_ui(ui: &mut Ui, edit: &mut RuleEdit, c: &Colors) -> Option<Act> {
    let mut act = None;
    let kinds = [
        (Kind::Auto, "table.rule_auto"),
        (Kind::Number, "table.rule_number"),
        (Kind::Text, "table.rule_text"),
        (Kind::Ignore, "table.rule_ignore"),
    ];
    ui.strong(trf(
        "table.rule_for",
        &[("column", edit.rule.column.clone())],
    ));
    ui.horizontal_wrapped(|ui| {
        if edit.rule.kind == Kind::Date {
            // Its formats are written in a profile.
            ui.label(tr("table.rule_date"));
        } else {
            for (kind, key) in kinds {
                widgets::radio_value(ui, &mut edit.rule.kind, kind, tr(key));
            }
        }
    });
    let numeric = !matches!(edit.rule.kind, Kind::Text | Kind::Ignore);
    ui.horizontal_wrapped(|ui| {
        let field = |ui: &mut Ui, text: &mut String, key: &'static str| {
            let caption = ui.label(tr(key)).id;
            let input = egui::TextEdit::singleline(text).desired_width(80.0);
            ui.add_enabled(numeric, input).labelled_by(caption);
        };
        field(ui, &mut edit.absolute, "table.rule_absolute");
        if edit.rule.kind != Kind::Date {
            field(ui, &mut edit.relative, "table.rule_relative");
        }
        if widgets::bar_secondary_button(ui, tr("table.rule_apply")).clicked() {
            act = Some(Act::Apply);
        }
        if widgets::bar_secondary_button(ui, tr("table.rule_drop")).clicked() {
            act = Some(Act::Drop);
        }
    });
    if !edit.error.is_empty() {
        ui.colored_label(c.ui.warning, &edit.error);
    }
    act
}

/// The most differences of one kind listed for a sheet.
const LISTED: usize = 500;

/// The differences of each sheet, and the cell of the one clicked.
fn workbook_list(
    ui: &mut Ui,
    id: egui::Id,
    report: &table_report::Report,
    c: &Colors,
) -> Option<(String, Place)> {
    let mut go = None;
    let mut any = false;
    let height = (ui.ctx().content_rect().height() - 240.0).max(160.0);
    let none = || "—".to_owned();
    egui::ScrollArea::vertical()
        .id_salt(id.with("workbook_scroll"))
        // A dialog as high as its content leaves only a line without this.
        .min_scrolled_height(height)
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for sheet in &report.sheets {
                if !sheet.differs() && sheet.problem.is_none() && sheet.warnings.is_empty() {
                    continue;
                }
                any = true;
                ui.add_space(f32::from(theme::space::SM));
                ui.strong(&sheet.name);
                match sheet.presence {
                    Presence::Both => {}
                    Presence::Added => {
                        ui.label(tr("table.state_added"));
                    }
                    Presence::Removed => {
                        ui.label(tr("table.state_removed"));
                    }
                }
                for told in sheet.problem.iter().chain(&sheet.warnings) {
                    ui.colored_label(c.ui.warning, told);
                }
                let mut line = |ui: &mut Ui, at: Option<Place>, what: String| {
                    ui.horizontal_wrapped(|ui| {
                        if let Some((side, at)) = at {
                            if widgets::bar_secondary_button(ui, &address(at)).clicked() {
                                go = Some((sheet.side_name(side).to_owned(), (side, at)));
                            }
                        }
                        ui.label(what);
                    });
                };
                if let Some(formulas) = &sheet.formulas {
                    for change in formulas.changed.iter().take(LISTED) {
                        let kind = tr(match change.kind {
                            FormulaKind::FormulaOnly => "table.wb_formula",
                            FormulaKind::FormulaAndValue => "table.wb_formula_value",
                            FormulaKind::ValueOnly => "table.wb_value",
                            FormulaKind::Added => "table.wb_formula_added",
                            FormulaKind::Removed => "table.wb_formula_removed",
                        });
                        let mut what = kind.to_owned();
                        if change.kind != FormulaKind::ValueOnly {
                            let text = |f: &Option<String>| {
                                f.as_ref().map_or_else(none, |f| format!("={f}"))
                            };
                            what += &format!(": {} → {}", text(&change.left), text(&change.right));
                        }
                        let [a, b] = &change.values;
                        if a != b {
                            let text = |v: &Option<String>| v.clone().unwrap_or_else(none);
                            what += &format!(" · {} → {}", text(a), text(b));
                        }
                        for why in &change.uncertain {
                            what += " · ";
                            what += tr(match why {
                                Uncertain::NoResult => "table.wb_no_result",
                                Uncertain::Volatile => "table.wb_volatile",
                                Uncertain::External => "table.wb_external",
                            });
                        }
                        line(ui, change.place(), what);
                    }
                    let more = formulas.omitted + formulas.changed.len().saturating_sub(LISTED);
                    if more > 0 {
                        let more = [("count", more.to_string())];
                        line(ui, None, trf("table.wb_more", &more));
                    }
                }
                if let Some(merges) = &sheet.merges {
                    let changes = [
                        ("table.wb_merge_removed", &merges.removed),
                        ("table.wb_merge_added", &merges.added),
                    ];
                    for (key, ranges) in changes {
                        if !ranges.is_empty() {
                            line(ui, None, format!("{}: {}", tr(key), ranges.join(", ")));
                        }
                    }
                }
                if let Some(formats) = &sheet.formats {
                    for change in formats.changed.iter().take(LISTED) {
                        let name = |f: &str| match f {
                            "" => tr("table.wb_general").to_owned(),
                            f => f.to_owned(),
                        };
                        let what = format!(
                            "{}: {} → {}",
                            tr("table.wb_format"),
                            name(&change.left),
                            name(&change.right)
                        );
                        line(ui, Some((0, change.at)), what);
                    }
                    let more = formats.omitted + formats.changed.len().saturating_sub(LISTED);
                    if more > 0 {
                        let more = [("count", more.to_string())];
                        line(ui, None, trf("table.wb_more", &more));
                    }
                }
            }
            if !any {
                ui.label(tr("table.workbook_same"));
            }
        });
    go
}
