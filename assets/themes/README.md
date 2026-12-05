# Theme files

Color themes for OxideMerge. To use one, open **View → Theme → Edit theme colors…**, choose
**Import…** and pick a file; or copy it into the `themes` folder of the settings folder (the
editor's **Themes folder** button opens it), and it is listed under **Themes** in the editor. Every file here holds a `light` and a `dark` appearance, and
importing it sets both. The format and every color key are described in
[`docs/themes.md`](../../docs/themes.md), and the theme editor in the user guide, under *Custom theme
colors*.

The release packages carry these files: in a `themes` folder beside the program in the Windows
.zip and the Linux .tar.gz, in the `Themes` folder of the macOS disk image, and in
`usr/share/oxidemerge/themes` inside the AppImage. To take the AppImage's out, run it with
`--appimage-extract 'usr/share/oxidemerge/themes/*'`: they land in
`squashfs-root/usr/share/oxidemerge/themes` in the current folder.

Ten of them are also built into OxideMerge, under **Themes** in the theme editor: the two
color-blind friendly ones, `colorblind-blue-orange.json` and `colorblind-teal-rose.json`, and
eight of distinct styles, `breeze.json`, `catppuccin-mocha.json`, `dracula.json`,
`eldritch-cthulhu.json`, `github.json`, `paper.json`, `solarized.json` and `tokyo-night.json`. The notices below apply to
those copies too.

![The background, text, accent, line and search colors of every theme, light and dark](themes.png)

`themes.png` shows the colors of every theme here as its file sets them, before the color-blind
and high-contrast options. ★ marks those built into OxideMerge, listed first.

## Popular editor themes

Made for OxideMerge from each theme's published palette, with its light and dark version and its
syntax colors. The interface, diff line and search colors are made from the palette; their text
keeps at least 4.5:1 contrast on every diff line color.

| File | Light | Dark | Palette from |
|------|-------|------|--------------|
| `dracula.json` | Alucard | Dracula | [Dracula](https://draculatheme.com/spec) (MIT, Dracula Theme) |
| `github.json` | GitHub Light | GitHub Dark | [primer/github-vscode-theme](https://github.com/primer/github-vscode-theme) (MIT, Primer) |
| `gruvbox.json` | Gruvbox Light | Gruvbox Dark | [morhetz/gruvbox](https://github.com/morhetz/gruvbox) (MIT, Pavel Pertsev) |
| `one.json` | One Light | One Dark | [Atom](https://github.com/atom/atom) `one-light-syntax` and `one-dark-syntax` (MIT, GitHub Inc.) |

One's comments and line numbers are a little stronger than Atom's, to read at 3:1.

Their copyright and license notices are in `LICENSE-popular-themes.txt`.

## OxideMerge themes

Made for OxideMerge, each with a light and a dark appearance. Their text keeps at least 7:1
contrast, like the built-in themes, and 4.5:1 on every diff line color.

| File | Light | Dark |
|------|-------|------|
| `paper.json` | Warm Paper | Sepia Night |
| `slate.json` | Soft Grey | Dim Slate |
| `ocean.json` | Mint | Deep Ocean |
| `lavender.json` | Lavender | Graphite (with a lavender accent) |

`paper.json`, built into OxideMerge, also has syntax colors made for it: inks of its warm palette,
each reading at 3:1 or more on the code background and on the diff line colors.

## Color-blind friendly themes

Made for OxideMerge for people who tell some colors apart poorly. They keep the same text contrast
as the themes above, and they don't rely on hue alone: the kinds of line also differ in lightness.
A test simulates each color vision deficiency (Machado, Oliveira and Fernandes, 2009) and checks
that added, removed, changed and conflicting lines, word highlights and search hits stay apart.

| File | For | Colors |
|------|-----|--------|
| `colorblind-blue-orange.json` | Red-green color blindness (protanopia, deuteranopia), and tritanopia | Added lines blue, removed lines orange, changed lines violet-grey, conflicts magenta, after the Okabe–Ito palette |
| `colorblind-teal-rose.json` | Blue-yellow color blindness (tritanopia) | Added lines teal, removed lines rose, changed lines warm grey, conflicts purple |

## Converted from SourceGit themes

Converted from [sourcegit-org/sourcegit-theme](https://github.com/sourcegit-org/sourcegit-theme),
Copyright (c) 2024 sourcegit-scm, under the MIT License (see `LICENSE-sourcegit-theme.txt`).

Light and dark versions of the same theme were put in one file and renamed; SourceGit themes
without a counterpart of the other appearance are not included. Missing colors were filled in
from the others, and diff line colors were made lighter or darker where text on them was hard to
read. Otherwise the themes look as their authors made them.

SourceGit themes have no syntax colors. Those of `catppuccin-mocha.json`,
`eldritch-cthulhu.json`, `nord.json`, `solarized.json` and `tokyo-night.json` were added from each
theme's published palette: Catppuccin's style guide (Latte and Mocha), Eldritch's, Nord's,
Solarized's and Tokyo Night's (Light and Night). Eldritch's and Nord's palettes are dark only, so
their light appearances use darker shades of the same hues. Colors that read at less than 3:1 on the code background or a diff line color
were made darker or lighter, keeping their hue. Their notices are in `LICENSE-popular-themes.txt`.

| File | Light, from | Dark, from |
|------|-------------|------------|
| `catppuccin-frappe.json` | `Catpuccin_Latte.json` | `Catpuccin_Frappe.json` |
| `catppuccin-macchiato.json` | `Catpuccin_Latte.json` | `Catpuccin_Macchiato.json` |
| `catppuccin-mocha.json` | `Catpuccin_Latte.json` | `Catpuccin_Mocha.json` |
| `eldritch-abyss.json` | `Eldritch_Dusk.json` | `Eldritch_Abyss.json` |
| `eldritch-cthulhu.json` | `Eldritch_Dusk.json` | `Eldritch_Cthulhu.json` |
| `nord.json` | `Nord_Light.json` | `Nord.json` |
| `solarized.json` | `Solarized_Light.json` | `Solarized_Dark.json` |
| `solarized-bordered.json` | `Solarized_Light_Bordered.json` | `Solarized_Dark_Bordered.json` |
| `tokyo-night.json` | `TokyoNight_Light.json` | `TokyoNight.json` |
| `tokyo-night-storm.json` | `TokyoNight_Light.json` | `TokyoNight_Storm.json` |
| `yinkie.json` | `YInkieTheme_Light.json` | `YInkieTheme_Dark.json` |

## Converted from KDE Plasma color schemes

Converted with the same mapping the **Use the KDE Plasma color scheme** option uses, described in
[`docs/themes.md`](../../docs/themes.md). Status colors (success, warning, danger) and dim text are
lifted when they do not read on the window, and diff line colors are shifted when a scheme ink
would vanish on the editor page—Oxygen Dark's positive green on its dark view, for example. Diff
line colors were also made lighter or darker where text on them was hard to read.

The Breeze schemes come from [KDE Breeze](https://invent.kde.org/plasma/breeze), by Andrew Lake,
Marco Martin, Nate Graham, Noah Davis, Neal Gompa, David Redondo and Thomas Duckworth, under
LGPL-2.0-or-later.

The Oxygen and Zion schemes come from [KDE Oxygen](https://invent.kde.org/plasma/oxygen)
(`color-schemes`), by the KDE Community. Those files carry no license notice of their own; the
Oxygen project is distributed under the GPL (GPL-2.0-or-later and related licenses).

| File | Light, from | Dark, from |
|------|-------------|------------|
| `breeze.json` | `BreezeLight.colors` | `BreezeDark.colors` |
| `breeze-classic.json` | `BreezeClassic.colors` | `BreezeDark.colors` |
| `oxygen.json` | `Oxygen.colors` | `OxygenDark.colors` |
| `oxygen-cold.json` | `OxygenCold.colors` | `OxygenDark.colors` |
| `zion.json` | `Zion.colors` | `ZionReversed.colors` |

`breeze.json`, built into OxideMerge, also has syntax colors, from the Breeze Light and Breeze Dark
themes of KDE KSyntaxHighlighting, the colors Kate and KWrite use (MIT, see
`LICENSE-popular-themes.txt`). Those themes show keywords in bold in the text's color; OxideMerge
draws no bold, so keywords take Breeze's blue in the light appearance and Kate's control-flow
yellow in the dark. Colors that read at less than 3:1 on the code background or a diff line color
were made darker or lighter, keeping their hue. As built into OxideMerge, `breeze.json` comes
under the LGPL notice in `LICENSE-popular-themes.txt`.
