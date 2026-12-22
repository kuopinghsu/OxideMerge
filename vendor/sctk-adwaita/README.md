# sctk-adwaita 0.10.1, patched

winit draws the window's title bar with this crate on GNOME with Wayland. This is the crate from
crates.io (<https://github.com/PolyMeilex/sctk-adwaita>, MIT license) with one change: a character
that the title font lacks is drawn with a font that has it, so Chinese, Japanese and Korean names
show instead of empty boxes. The change is in `src/title/ab_glyph_renderer.rs`.

[docs/development.md](../../docs/development.md#patched-title-bar-library) says how to compare it
with the original, and when to remove it.
