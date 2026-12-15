//! About dialog, opened from the Help menu or the logo in the header, and the card and title
//! strip it shares with the Help & Shortcuts dialog.

use crate::i18n::{tr, trf};
use crate::ui::{theme, widgets};
use egui::RichText;

const FEATURES: [&str; 4] = [
    "about.feature_compare",
    "about.feature_merge",
    "about.feature_options",
    "about.feature_platforms",
];

/// Draws the dialog. Returns true once it should close.
pub fn show(ctx: &egui::Context) -> bool {
    let mut close = false;
    let response = widgets::modal(ctx, egui::Id::unique("about_dialog")).show(ctx, |ui| {
        widgets::fixed_dialog(ui, widgets::dialog_size::LARGE);
        title_bar(ui, tr("menu.about"), &mut close);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = theme::space::XL as f32;
            widgets::logo(ui, 120.0);
            ui.vertical(body);
        });
        widgets::dialog_footer(ui, |ui| {
            if widgets::secondary_button(ui, tr("btn.close")).clicked()
                || ui.input(|i| i.key_pressed(egui::Key::Escape))
            {
                close = true;
            }
        });
    });
    close || response.should_close()
}

/// The title row of the About and Help & Shortcuts dialogs: shared info-dialog chrome.
pub fn title_bar(ui: &mut egui::Ui, title: &str, close: &mut bool) {
    if widgets::dialog_title_info(ui, title) {
        *close = true;
    }
}

/// What the About dialog shows for the build: just `date` for a clean release of the matching
/// version tag, where `build` (the crate's `OXIDEMERGE_BUILD_ID`) is then that same date and
/// nothing more (see `build_info::identifier` in the build script); otherwise `date` and the
/// commit `build` was built from together, so a bug report names exactly what was built, not
/// just when.
fn build_label(date: &str, build: &str) -> String {
    if build == date {
        date.to_string()
    } else {
        format!("{date}, {build}")
    }
}

fn body(ui: &mut egui::Ui) {
    let p = widgets::pal(ui);
    let build = env!("OXIDEMERGE_BUILD_ID");
    let date = env!("OXIDEMERGE_BUILD_DATE");
    let shown = build_label(date, build);
    ui.label(
        RichText::new(format!("OxideMerge {}", env!("CARGO_PKG_VERSION")))
            .font(theme::semibold(theme::size::display()))
            .color(p.text),
    );
    // On a line of its own: a build with its commit is too long to sit beside the name
    // without wrapping under it.
    ui.label(
        RichText::new(trf("about.build", &[("date", shown)]))
            .size(theme::size::caption())
            .color(p.text_dim),
    );
    ui.add_space(f32::from(theme::space::XXS));
    ui.add(
        egui::Label::new(
            RichText::new(tr("about.slogan"))
                .size(theme::size::subtitle())
                .color(p.text_dim),
        )
        .wrap(),
    );

    heading(ui, tr("about.features"));
    for feature in FEATURES {
        text(ui, &format!("•  {}", tr(feature)));
    }

    heading(ui, tr("about.license"));
    let repository = env!("CARGO_PKG_REPOSITORY");
    link(ui, repository.trim_start_matches("https://"), repository);
    let year = date.get(..4).unwrap_or(date);
    text(
        ui,
        &trf(
            "about.copyright",
            &[
                ("year", year.to_string()),
                ("license", env!("CARGO_PKG_LICENSE").to_string()),
            ],
        ),
    );
}

fn heading(ui: &mut egui::Ui, title: &str) {
    let color = widgets::pal(ui).text;
    ui.add_space(theme::space::LG as f32);
    // A section under the dialog's title: one step smaller than it.
    ui.label(
        RichText::new(title)
            .font(theme::semibold(theme::size::subtitle()))
            .color(color),
    );
}

fn text(ui: &mut egui::Ui, line: &str) {
    let color = widgets::pal(ui).text;
    ui.add(
        egui::Label::new(
            RichText::new(line)
                .size(theme::size::control())
                .color(color),
        )
        .wrap(),
    );
}

fn link(ui: &mut egui::Ui, label: &str, url: &str) {
    let color = ui.visuals().hyperlink_color;
    ui.hyperlink_to(
        RichText::new(label)
            .size(theme::size::control())
            .color(color),
        url,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_build_shows_only_its_date() {
        assert_eq!(build_label("2026.11.06", "2026.11.06"), "2026.11.06");
    }

    #[test]
    fn any_other_build_shows_its_date_and_the_commit_together() {
        assert_eq!(build_label("2026.11.06", "abc1234"), "2026.11.06, abc1234");
        assert_eq!(
            build_label("2026.11.06", "abc1234-dirty"),
            "2026.11.06, abc1234-dirty"
        );
        assert_eq!(build_label("2026.11.06", "unknown"), "2026.11.06, unknown");
    }
}
