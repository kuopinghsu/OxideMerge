//! Command palette: one search field over commands, recent comparisons and settings.

use crate::i18n::tr;
use crate::ui::icons;
use crate::ui::widgets::{self, Icon};
use egui::text::LayoutJob;
use egui::{pos2, vec2, Align2, FontId, Key, Modifiers, Rect, Sense, TextFormat};
use std::rc::Rc;

pub struct Entry<A> {
    pub icon: Icon,
    pub label: String,
    /// The English label, also searched when the interface is in another language, so
    /// "import" finds 匯入設定 ("" when it is the label).
    pub alias: String,
    /// Shortcut or category, shown dimmed on the right.
    pub detail: String,
    pub action: A,
}

pub enum Outcome<A> {
    Keep,
    Close,
    Pick(A),
}

pub struct Palette {
    query: String,
    selected: usize,
    focus: bool,
    /// The last ranking, with the query and the number of entries it was made for: the
    /// palette repaints often while the query stays the same.
    cache: Option<(String, usize, Rc<Vec<Ranked>>)>,
}

impl Default for Palette {
    fn default() -> Self {
        Palette {
            query: String::new(),
            selected: 0,
            focus: true,
            cache: None,
        }
    }
}

/// Matches `query` in `text`, ignoring case and spaces in the query, as VS Code does: its
/// first character anywhere, then each one right after the one before or at the start of a
/// word. So "image" finds "Compare as: Image" but not "Ignore comment changes", while "nd"
/// still finds "Next Difference" and "copy right" finds "Copy to Right". Returns a score
/// (higher is better) and the matched character positions.
pub fn fuzzy_match(query: &str, text: &str) -> Option<(i32, Vec<usize>)> {
    let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
    let q: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(fold)
        .collect();
    if q.is_empty() {
        return Some((0, Vec::new()));
    }
    let t: Vec<char> = text.chars().collect();
    let starts: Vec<bool> = (0..t.len())
        .map(|i| word_start(i.checked_sub(1).map(|p| t[p]), t[i]))
        .collect();
    let t: Vec<char> = t.into_iter().map(fold).collect();
    // best[i][j]: the best score with the query's character i at text position j, and the
    // position of character i - 1 it follows.
    let mut best: Vec<Vec<Option<(i32, usize)>>> = vec![vec![None; t.len()]; q.len()];
    for (j, &c) in t.iter().enumerate() {
        if c == q[0] {
            let score = 1 + if starts[j] { 8 } else { 0 } - j as i32;
            best[0][j] = Some((score, usize::MAX));
        }
    }
    // Each character follows either the one right before it, or, at the start of a word, the
    // best of all earlier ones: kept as it goes, so a match costs the query's length times the
    // text's, as every name is matched again each frame.
    for i in 1..q.len() {
        // The best match of character i - 1 before position j, and where it is.
        let mut earlier: Option<(i32, usize)> = None;
        for j in 1..t.len() {
            if let Some((score, _)) = best[i - 1][j - 1] {
                if earlier.is_none_or(|(s, _)| score > s) {
                    earlier = Some((score, j - 1));
                }
            }
            if t[j] != q[i] {
                continue;
            }
            let bonus = 1 + if starts[j] { 8 } else { 0 };
            let next = best[i - 1][j - 1].map(|(score, _)| (score + bonus + 5, j - 1));
            let jump = earlier
                .filter(|_| starts[j])
                .map(|(score, k)| (score + bonus, k));
            best[i][j] = match (next, jump) {
                (Some(n), Some(m)) => Some(if m.0 > n.0 { m } else { n }),
                (n, m) => n.or(m),
            };
        }
    }
    let last = q.len() - 1;
    let (mut j, (score, _)) = best[last]
        .iter()
        .enumerate()
        .filter_map(|(j, b)| b.map(|b| (j, b)))
        .max_by_key(|&(j, (score, _))| (score, std::cmp::Reverse(j)))?;
    let mut pos = vec![0; q.len()];
    for i in (0..q.len()).rev() {
        pos[i] = j;
        if i > 0 {
            j = best[i][j].map(|(_, k)| k).unwrap_or(0);
        }
    }
    Some((score, pos))
}

/// Whether `c`, after `prev`, starts a word: the first character, one after a space or a
/// sign, a capital after a small letter ("camelCase"), or a character of a script written
/// without spaces, Chinese or Japanese, where each one is a word of its own. Korean puts
/// spaces between its words, so its syllables are not.
fn word_start(prev: Option<char>, c: char) -> bool {
    let Some(prev) = prev else {
        return true;
    };
    !prev.is_alphanumeric() || (prev.is_lowercase() && c.is_uppercase()) || unspaced(c)
}

/// Characters of scripts written without spaces between words: Chinese and Japanese.
fn unspaced(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF // Hiragana, Katakana
        | 0x3400..=0x4DBF // CJK Extension A
        | 0x4E00..=0x9FFF // CJK Unified Ideographs
        | 0xF900..=0xFAFF) // CJK Compatibility Ideographs
}

/// Where the query matched an entry: in its label, or else in its English alias.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Hit {
    Label,
    Alias,
}

/// Matches `query` against an entry's label and its English alias: the better of the two,
/// the label on a tie. Returns the score, where it matched and the matched characters there.
fn entry_match<A>(query: &str, e: &Entry<A>) -> Option<(i32, Hit, Vec<usize>)> {
    let label = fuzzy_match(query, &e.label).map(|(s, p)| (s, Hit::Label, p));
    let alias = (!e.alias.is_empty())
        .then(|| fuzzy_match(query, &e.alias))
        .flatten()
        .map(|(s, p)| (s, Hit::Alias, p));
    match (label, alias) {
        (Some(l), Some(a)) => Some(if a.0 > l.0 { a } else { l }),
        (l, a) => l.or(a),
    }
}

/// A match of [`Palette::ranked`]: score, index of the entry, where it matched and the matched
/// characters there.
type Ranked = (i32, usize, Hit, Vec<usize>);

impl Palette {
    /// Starts the search with `query`, typed before the palette opened.
    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.selected = 0;
    }

    /// The query typed so far.
    #[cfg(test)]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The entries matching the query, best first, ranked again only when the query changes.
    fn ranked<A>(&mut self, entries: &[Entry<A>]) -> Rc<Vec<Ranked>> {
        if let Some((query, n, ranked)) = &self.cache {
            if *query == self.query && *n == entries.len() {
                return ranked.clone();
            }
        }
        let mut matches: Vec<Ranked> = entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| entry_match(&self.query, e).map(|(s, h, p)| (s, i, h, p)))
            .collect();
        matches.sort_by_key(|m| std::cmp::Reverse(m.0));
        let matches = Rc::new(matches);
        self.cache = Some((self.query.clone(), entries.len(), matches.clone()));
        matches
    }

    pub fn show<A: Clone>(&mut self, ctx: &egui::Context, entries: &[Entry<A>]) -> Outcome<A> {
        let matches = self.ranked(entries);
        let typed = self.query.clone();
        self.selected = self.selected.min(matches.len().saturating_sub(1));
        let mut moved = false;
        let mut enter = false;
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) && !matches.is_empty() {
                self.selected = (self.selected + 1) % matches.len();
                moved = true;
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) && !matches.is_empty() {
                self.selected = (self.selected + matches.len() - 1) % matches.len();
                moved = true;
            }
            enter = i.consume_key(Modifiers::NONE, Key::Enter);
        });
        let id = egui::Id::unique("command_palette");
        let mut picked: Option<usize> = None;
        let modal = egui::Modal::new(id)
            .frame(widgets::dialog_frame(ctx))
            .area(egui::Modal::default_area(id).anchor(Align2::CENTER_TOP, vec2(0.0, 90.0)))
            .show(ctx, |ui| {
                let width = widgets::dialog_fit_width(ctx, widgets::dialog_size::LARGE);
                widgets::fixed_dialog(ui, widgets::dialog_size::LARGE);
                let p = widgets::pal(ui);
                let field = widgets::search_edit(ui, &mut self.query, tr("palette.hint"), width);
                if self.focus {
                    field.request_focus();
                    self.focus = false;
                }
                if field.changed() {
                    self.selected = 0;
                }
                ui.add_space(f32::from(crate::ui::theme::space::SM));
                if matches.is_empty() {
                    ui.add_space(f32::from(crate::ui::theme::space::MD));
                    ui.vertical_centered(|ui| {
                        ui.label(egui::RichText::new(tr("palette.no_results")).color(p.text_dim));
                    });
                    ui.add_space(f32::from(crate::ui::theme::space::MD));
                    return;
                }
                egui::ScrollArea::vertical()
                    .max_height(widgets::list_height(ui.ctx(), 380.0))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        for (k, (_, i, hit, pos)) in matches.iter().enumerate() {
                            let r = entry_row(ui, &entries[*i], *hit, pos, k == self.selected, &p);
                            if moved && k == self.selected {
                                r.scroll_to_me(None);
                            }
                            if r.clicked() {
                                picked = Some(*i);
                            }
                        }
                    });
            });
        if enter {
            // What was typed with Enter in the same frame changes the matches.
            let now = if self.query != typed {
                self.ranked(entries)
            } else {
                matches.clone()
            };
            picked = now.get(self.selected).map(|m| m.1);
        }
        if let Some(i) = picked {
            return Outcome::Pick(entries[i].action.clone());
        }
        if modal.should_close() {
            return Outcome::Close;
        }
        Outcome::Keep
    }
}

fn entry_row<A>(
    ui: &mut egui::Ui,
    e: &Entry<A>,
    hit: Hit,
    pos: &[usize],
    selected: bool,
    p: &crate::ui::theme::Palette,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &e.label));
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, crate::ui::theme::radius::SM, p.item_selected);
    } else if resp.hovered() {
        painter.rect_filled(rect, crate::ui::theme::radius::SM, p.item_hover);
    }
    let cy = rect.center().y;
    let icon_w = crate::ui::theme::icon_px(16.0);
    icons::paint(
        &painter,
        Rect::from_center_size(
            pos2(rect.left() + 10.0 + icon_w / 2.0, cy),
            vec2(icon_w, icon_w),
        ),
        e.icon,
        if selected { p.accent } else { p.text_dim },
    );
    let detail = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            e.detail.clone(),
            FontId::proportional(crate::ui::theme::size::small()),
            p.text_dim,
        )
    });
    let detail_x = rect.right() - 10.0 - detail.size().x;
    painter.galley(
        pos2(detail_x, cy - detail.size().y / 2.0),
        detail,
        p.text_dim,
    );

    let font = FontId::proportional(crate::ui::theme::size::body());
    let mut job = LayoutJob::default();
    let mut run = String::new();
    let mut run_hit = false;
    let flush = |job: &mut LayoutJob, run: &mut String, hit: bool, plain: egui::Color32| {
        if !run.is_empty() {
            job.append(
                run,
                0.0,
                TextFormat {
                    font_id: font.clone(),
                    color: if hit { p.accent } else { plain },
                    ..Default::default()
                },
            );
            run.clear();
        }
    };
    // Matched through the alias: the label as it is, then the alias dimmed with the matched
    // characters, to show why the entry is listed.
    let label_pos: &[usize] = if hit == Hit::Label { pos } else { &[] };
    for (i, ch) in e.label.chars().enumerate() {
        let hit = label_pos.binary_search(&i).is_ok();
        if hit != run_hit {
            flush(&mut job, &mut run, run_hit, p.text);
            run_hit = hit;
        }
        run.push(ch);
    }
    flush(&mut job, &mut run, run_hit, p.text);
    if hit == Hit::Alias {
        run.push_str("   ");
        run_hit = false;
        for (i, ch) in e.alias.chars().enumerate() {
            let hit = pos.binary_search(&i).is_ok();
            if hit != run_hit {
                flush(&mut job, &mut run, run_hit, p.text_dim);
                run_hit = hit;
            }
            run.push(ch);
        }
        flush(&mut job, &mut run, run_hit, p.text_dim);
    }
    let label = ui.fonts_mut(|f| f.layout_job(job));
    let clip = Rect::from_min_max(rect.min, pos2(detail_x - 12.0, rect.max.y));
    painter.with_clip_rect(clip).galley(
        pos2(rect.left() + 20.0 + icon_w, cy - label.size().y / 2.0),
        label,
        p.text,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
    use super::{entry_match, fuzzy_match, Entry, Hit};

    fn entry(label: &str, alias: &str) -> Entry<()> {
        Entry {
            icon: crate::ui::widgets::Icon::Export,
            label: label.into(),
            alias: alias.into(),
            detail: String::new(),
            action: (),
        }
    }

    #[test]
    fn english_aliases_find_translated_commands() {
        let import = entry("匯入設定", "Import Settings");
        let (_, hit, pos) = entry_match("import", &import).unwrap();
        assert_eq!(hit, Hit::Alias);
        assert_eq!(pos, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(entry_match("匯入", &import).unwrap().1, Hit::Label);
        assert!(entry_match("export", &import).is_none());
        // An entry without an alias matches by its label only.
        assert!(entry_match("import", &entry("匯入設定", "")).is_none());
    }

    #[test]
    fn the_label_wins_a_tie_with_the_alias() {
        let e = entry("Exportieren", "Export");
        assert_eq!(entry_match("export", &e).unwrap().1, Hit::Label);
    }

    #[test]
    fn subsequence_matches_ignore_case_and_spaces() {
        assert!(fuzzy_match("cr", "Copy to Right").is_some());
        assert!(fuzzy_match("copy right", "Copy to Right").is_some());
        assert!(fuzzy_match("xyz", "Copy to Right").is_none());
        assert_eq!(fuzzy_match("", "anything").map(|m| m.0), Some(0));
    }

    #[test]
    fn word_starts_and_runs_score_higher() {
        let score = |q, t| fuzzy_match(q, t).unwrap().0;
        assert!(score("nd", "Next Difference") > score("nd", "Undo"));
        assert!(score("find", "Find") > score("find", "Refind"));
    }

    /// After its first character, the query goes on right after the last match or at the start
    /// of a word, never from the middle of one.
    #[test]
    fn letters_scattered_inside_words_do_not_match() {
        assert!(fuzzy_match("image", "Ignore comment changes").is_none());
        let (_, pos) = fuzzy_match("image", "Compare as: Image").unwrap();
        assert_eq!(pos, vec![12, 13, 14, 15, 16]);
        // Initials, and words picked out of the label.
        assert_eq!(fuzzy_match("nd", "Next Difference").unwrap().1, vec![0, 5]);
        assert_eq!(fuzzy_match("cr", "Copy to Right").unwrap().1, vec![0, 8]);
        assert!(fuzzy_match("copy right", "Copy to Right").is_some());
        assert!(fuzzy_match("tright", "Copy to Right").is_some());
        // camelCase humps are words too.
        assert!(fuzzy_match("sw", "showWhitespace").is_some());
        // The first character may be inside a word, when the rest follows it.
        assert!(fuzzy_match("ndo", "Undo").is_some());
        assert!(fuzzy_match("fined", "Refined").is_some());
        assert!(fuzzy_match("find", "Refined").is_none());
    }

    /// The matcher keeps the best earlier match as it goes; it scores as trying every earlier
    /// position would, and finds the same names.
    #[test]
    fn the_running_best_scores_as_trying_every_position() {
        fn every_position(query: &str, text: &str) -> Option<i32> {
            let fold = |c: char| c.to_lowercase().next().unwrap_or(c);
            let q: Vec<char> = query
                .chars()
                .filter(|c| !c.is_whitespace())
                .map(fold)
                .collect();
            let raw: Vec<char> = text.chars().collect();
            let starts: Vec<bool> = (0..raw.len())
                .map(|i| super::word_start(i.checked_sub(1).map(|p| raw[p]), raw[i]))
                .collect();
            let t: Vec<char> = raw.into_iter().map(fold).collect();
            let mut best = vec![vec![None::<i32>; t.len()]; q.len()];
            for j in 0..t.len() {
                if t[j] == q[0] {
                    best[0][j] = Some(1 + if starts[j] { 8 } else { 0 } - j as i32);
                }
            }
            for i in 1..q.len() {
                for j in 0..t.len() {
                    if t[j] != q[i] {
                        continue;
                    }
                    for k in 0..j {
                        let (Some(score), next) = (best[i - 1][k], k + 1 == j) else {
                            continue;
                        };
                        if next || starts[j] {
                            let s = score
                                + 1
                                + if next { 5 } else { 0 }
                                + if starts[j] { 8 } else { 0 };
                            best[i][j] = Some(best[i][j].map_or(s, |b: i32| b.max(s)));
                        }
                    }
                }
            }
            best[q.len() - 1].iter().flatten().copied().max()
        }
        // Every name of up to six characters from a small alphabet, against a few queries.
        let alphabet = ['a', 'b', 'A', ' ', '設'];
        let queries = ["a", "ab", "ba", "aa", "aba", "bab", "a設", "設a", "aab"];
        let mut names = vec![String::new()];
        let mut level = vec![String::new()];
        for _ in 0..6 {
            level = level
                .iter()
                .flat_map(|n| alphabet.iter().map(move |c| format!("{n}{c}")))
                .collect();
            names.extend(level.iter().cloned());
        }
        let mut checked = 0;
        for name in &names {
            for q in queries {
                let fast = fuzzy_match(q, name);
                assert_eq!(
                    fast.as_ref().map(|m| m.0),
                    every_position(q, name),
                    "{q:?} in {name:?}"
                );
                if let Some((_, pos)) = fast {
                    let chars: Vec<char> = name.chars().collect();
                    let typed: Vec<char> = q.chars().collect();
                    assert!(
                        pos.windows(2).all(|w| w[0] < w[1]),
                        "{q:?} in {name:?}: {pos:?}"
                    );
                    for (p, c) in pos.iter().zip(typed) {
                        assert!(
                            chars[*p].to_lowercase().eq(c.to_lowercase()),
                            "{q:?} in {name:?}"
                        );
                    }
                }
                checked += 1;
            }
        }
        assert!(checked > 10_000, "{checked}");
    }

    /// A first character inside a word is found even after an earlier one that leads nowhere.
    #[test]
    fn the_first_character_is_tried_everywhere() {
        // The `c` of "cat" is no word start, and the one before it cannot go on.
        assert_eq!(fuzzy_match("ca", "c xcat").unwrap().1, vec![3, 4]);
    }

    /// Chinese and Japanese, written without spaces, match character by character; Korean,
    /// with its spaces, by words.
    #[test]
    fn scripts_without_spaces_match_any_of_their_characters() {
        assert!(fuzzy_match("匯設", "匯入設定").is_some());
        assert!(fuzzy_match("設定", "匯入設定").is_some());
        assert!(fuzzy_match("イン", "設定をインポート").is_some());
        assert!(fuzzy_match("설가", "설정 가져오기").is_some());
        assert!(fuzzy_match("정져", "설정 가져오기").is_none());
    }
}
