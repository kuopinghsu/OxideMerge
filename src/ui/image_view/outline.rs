//! What the Outline and the Change inspector tell of an image compare: its regions.
use super::super::outline_panel::{hash_of, Details, Navigable};
use super::*;
use crate::core::change_explorer::ChangeKind;
use crate::core::outline::{Outline, Place};

impl Navigable for ImageView {
    fn sides(&self) -> usize {
        self.images.len()
    }

    fn outline_version(&mut self, _ctx: &egui::Context) -> Option<u64> {
        let regions: Vec<_> = (0..self.diff.regions.len())
            .map(|i| {
                let info = self.region_info.get(i);
                (
                    self.bounds(i),
                    info.map(|info| (info.kind as u8, info.pixels)),
                )
            })
            .collect();
        let language = crate::i18n::current_language();
        Some(hash_of(&(regions, self.threshold, language)))
    }

    fn outline(&self) -> Outline {
        let mut out = Outline::default();
        for i in 0..self.diff.regions.len() {
            let name = trf("outline.region", &[("n", (i + 1).to_string())]);
            let [x, y, w, h] = self.bounds(i);
            let at = format!("{w}×{h} @ {x}, {y}");
            let kind = self.region_info.get(i).map(|info| info.kind);
            out.push(0, &name, at, Some(Place::Difference(i))).kind = Some(match kind {
                Some(RegionKind::Added) => ChangeKind::Added,
                Some(RegionKind::Removed) => ChangeKind::Removed,
                _ => ChangeKind::Modified,
            });
        }
        out.finish()
    }

    fn place(&self) -> Option<Place> {
        self.cur.map(Place::Difference)
    }

    fn go_to_place(&mut self, place: Place) {
        if let Place::Difference(i) = place {
            self.go_to_diff(i);
        }
    }

    fn details(&self, place: Place) -> Details {
        let mut out = Details::default();
        let Place::Difference(i) = place else {
            return out;
        };
        let Some(region) = self.diff.regions.get(i) else {
            return out;
        };
        let [x, y, w, h] = self.bounds(i);
        out.fact(tr("inspector.position"), format!("{x}, {y}"));
        out.fact(tr("col.size"), format!("{w}×{h}"));
        if let Some(info) = self.region_info.get(i) {
            let area = (u64::from(w) * u64::from(h)).max(1);
            let share = info.pixels as f64 / area as f64 * 100.0;
            let of = [
                ("n", info.pixels.to_string()),
                ("percent", format!("{share:.1}")),
            ];
            out.why.push(trf("explain.pixels", &of));
        }
        // The strongest difference in it, which tells a shade from another picture.
        if let [first, .., last] = &self.images[..] {
            let [x0, y0, rw, rh] = *region;
            let mut most = 0u8;
            for y in y0..(y0 + rh).min(first.height()).min(last.height()) {
                for x in x0..(x0 + rw).min(first.width()).min(last.width()) {
                    let (a, b) = (first.get_pixel(x, y), last.get_pixel(x, y));
                    let apart = a.0.iter().zip(b.0).map(|(a, b)| a.abs_diff(b));
                    most = most.max(apart.max().unwrap_or(0));
                }
            }
            if !self.aligned() {
                let of = [
                    ("n", most.to_string()),
                    ("threshold", self.threshold.to_string()),
                ];
                out.why.push(trf("explain.color_step", &of));
            }
        }
        if self.sizes_differed {
            out.why.push(tr("explain.image_scaled").into());
        }
        out
    }
}
