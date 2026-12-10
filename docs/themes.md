# Theme Files

A reference for writing OxideMerge **theme files**: what every color key paints, which keys follow others, and how a **KDE Plasma color scheme** maps to the keys. The user guide explains the **theme editor** under _Custom theme colors_; `assets/themes` holds 26 ready-made themes to start from; `docs/theme.schema.json` is the **JSON Schema** that lets editors such as VS Code complete and check the keys.

## File format

A theme file is a JSON file with a `light` appearance, a `dark` one, or both. Each appearance has up to three sections, `ui`, `diff` and `syntax`, which match the _Interface_, _Compare views_ and _Syntax_ tabs of the theme editor.

```json
{
  "$schema": "https://raw.githubusercontent.com/kuopinghsu/OxideMerge/main/docs/theme.schema.json",
  "name": "Soft grey",
  "light": {
    "ui": { "background": "#ECEDEF", "accent": "#3E6FD8" },
    "diff": { "added_line": "#DCEFD8", "removed_line": "#F6DEDE" },
    "syntax": { "comment": "#6A737D", "string": "#0A6E31" }
  },
  "dark": {
    "ui": { "background": "#2A2B30" }
  }
}
```

- **Colors:** `#RRGGBB`, or `#RRGGBBAA` for a color that is not opaque.
- **Optional keys:** every key is optional. A key left out keeps the built-in color of its appearance, so a short file changes only the colors it names.
- **`name`:** optional; both appearances share it. A file without one is named after the file.
- **`$schema`:** read by editors only; OxideMerge ignores it.

> [!important]
> Import refuses a file with an unknown key or a color it can't read, and names it in the message. Check the file against the schema first.

## Interface colors

The `ui` section colors the application around the compared content.

### Surfaces

| Key                   | Paints                                                                                                |
| --------------------- | ----------------------------------------------------------------------------------------------------- |
| `bar_background`      | The title bar, menu bar and tab strip.                                                                |
| `background`          | The window content, side panels, dialogs, toolbars and the status bar.                                |
| `frame_background`    | Grouped settings, pane and column headers, cards and drawers, and the area around the compared files. |
| `menu_background`     | Menus, context menus, drop-down lists, the command palette and toasts.                                |
| `tooltip_background`  | Tooltips.                                                                                             |
| `tooltip_text`        | The text of tooltips; their hints use it muted toward `tooltip_background`.                           |
| `view_background`     | Text fields, lists and tables, such as the folder comparison list.                                    |
| `view_background_alt` | The striped rows of lists and tables.                                                                 |

### Borders

| Key             | Paints                                                                    |
| --------------- | ------------------------------------------------------------------------- |
| `border`        | Separators, outlines of panels and fields, and the lines under headers.   |
| `border_strong` | Outlines that need more weight: secondary buttons, checkboxes and fields. |

### Controls

| Key                     | Paints                                                                                                                                                     |
| ----------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `control`               | Raised controls: buttons, combo boxes, checkboxes, slider handles, the selected segment of grouped buttons, toggle buttons that are on and the active tab. |
| `control_hover`         | Raised controls under the pointer. Their border turns `accent`, as in KDE Plasma.                                                                          |
| `control_pressed`       | Pressed raised controls.                                                                                                                                   |
| `control_group`         | The track behind grouped buttons: tool groups and segmented choices. Usually a shade darker than both `background` and `control`.                          |
| `control_group_hover`   | Buttons on the track of a button group under the pointer, and unselected segments. Best as a tint (`#RRGGBBAA`), as the track is darker than the window.   |
| `control_group_pressed` | Pressed buttons on the track of a button group.                                                                                                            |

### Items

| Key             | Paints                                                                                                                                                                                                                                          |
| --------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `item_hover`    | Menu items, list rows, the menu bar's titles, inactive tabs and flat buttons on the window and the bars under the pointer, and the open menu's title. Best as a tint (`#RRGGBBAA`), so it shows on menus, lists, the window and the bars alike. |
| `item_pressed`  | Pressed menu items, list rows and flat buttons, and the close button of a tab under the pointer.                                                                                                                                                |
| `item_selected` | Selected list rows and text selected in fields. Keep text readable on it.                                                                                                                                                                       |

The item and flat-button states of the built-in themes are the text color as a tint. A theme that leaves them out gets that tint.

### Text

| Key             | Paints                                                                                       |
| --------------- | -------------------------------------------------------------------------------------------- |
| `text`          | Labels and other interface text; made faint, the scroll bar thumbs and slider rails.         |
| `text_dim`      | Secondary text: hints, captions, column headings and inactive icons.                         |
| `text_disabled` | Labels of controls that can't be used.                                                       |
| `text_selected` | Text on `item_selected`: selected rows and the selected entry of a list. Without it, `text`. |

### Accent

| Key              | Paints                                                                                                                                                    |
| ---------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `accent`         | Primary buttons, focus outlines, the borders of hovered controls, switches that are on, filled slider tracks, checkmarks and the icons of selected items. |
| `accent_hover`   | Hovered primary buttons.                                                                                                                                  |
| `accent_pressed` | Pressed primary buttons.                                                                                                                                  |
| `accent_text`    | Text and icons drawn on `accent`.                                                                                                                         |

### Status and identity

| Key                                                | Paints                                                                            |
| -------------------------------------------------- | --------------------------------------------------------------------------------- |
| `success`                                          | Success messages, identical items and additions.                                  |
| `warning`                                          | Warnings and changed items.                                                       |
| `danger`                                           | Errors, destructive actions and conflicts.                                        |
| `side_left`, `side_middle`, `side_right`           | The identity colors of the compared sides, such as the _Left_ and _Right_ badges. |
| `folder_icon`                                      | Folder icons in lists.                                                            |
| `transparency_checker_1`, `transparency_checker_2` | The checkerboard behind transparent images.                                       |

## Compare view colors

The `diff` section colors the compared content: text, documents, tables, images, binary files and the folder list.

### Text and margins

| Key                 | Paints                                                                                                             |
| ------------------- | ------------------------------------------------------------------------------------------------------------------ |
| `text`              | The compared text. Plain code is drawn in it too.                                                                  |
| `text_background`   | Behind the compared text, formatted documents and tables. Follows `ui.background` when left out.                   |
| `gutter_background` | The line number column.                                                                                            |
| `gutter_text`       | Line numbers.                                                                                                      |
| `current_line`      | The outline of the cursor row, and of the current item in documents and images. Follows `ui.accent` when left out. |
| `table_grid_line`   | The grid of the table view of CSV files and sheets.                                                                |

### Lines

A line color fills the whole row. A key ending in `_current` is the same kind of line in the current difference, usually a little stronger.

| Key                                      | Paints                                                      |
| ---------------------------------------- | ----------------------------------------------------------- |
| `changed_line`, `changed_line_current`   | Lines that differ between the sides.                        |
| `added_line`, `added_line_current`       | Lines only one side has; in the inline view, added lines.   |
| `removed_line`, `removed_line_current`   | Removed lines of the inline view.                           |
| `missing_line`, `missing_line_current`   | The empty rows opposite lines that only the other side has. |
| `moved_line`                             | Lines moved to another place.                               |
| `ignored_line`                           | Differences that the comparison is set to ignore.           |
| `conflict_line`, `conflict_line_current` | Unresolved conflicts of a three-way merge.                  |

### Changed words

| Key                                    | Paints                                   |
| -------------------------------------- | ---------------------------------------- |
| `changed_text`, `changed_text_current` | The changed words within a changed line. |
| `added_text`                           | Added words in the inline view.          |
| `removed_text`                         | Removed words in the inline view.        |

The word colors are drawn on top of the line colors, so they need to stand out from them while the text stays readable on both.

### Markers and overview

| Key                   | Paints                                                                                                |
| --------------------- | ----------------------------------------------------------------------------------------------------- |
| `change_marker`       | The bars that mark differences beside the lines and in the location pane.                             |
| `conflict_marker`     | The same bars for conflicts.                                                                          |
| `added_marker`        | The bars of lines only one side has, and of added lines in the inline view. Without it, `ui.success`. |
| `removed_marker`      | The bars of removed lines in the inline view. Without it, `ui.danger`.                                |
| `modified`            | Status color for changed values in the Semantic and Tree views.                                       |
| `moved`               | Status color for relocated items in the Semantic and Tree views.                                      |
| `unchanged`           | Status color for identical items in the Semantic and Tree views.                                      |
| `overview_background` | The location pane beside the scroll bar, which shows where the differences are.                       |
| `overview_viewport`   | The part of the location pane that is in view.                                                        |

### Selection and search

| Key                | Paints                                                                                               |
| ------------------ | ---------------------------------------------------------------------------------------------------- |
| `text_selection`   | Behind selected text, columns and rows; drawn slightly translucent, so the line colors show through. |
| `search_match`     | The matches of a search.                                                                             |
| `text_occurrence`  | The other places that hold the selected text, or the word the cursor is in.                          |
| `folder_error_row` | Rows of the folder list that could not be compared.                                                  |

> [!tip]
> Make `text_selection` and `text_occurrence` plainly different from each other and from every line and word color. A theme that changes `text` or `text_background` without setting them gets both made for it, readable on its colors.

## Syntax colors

The `syntax` section colors highlighted code, by the names Zed themes use. The JSON, YAML and XML tree view uses them too. A dotted key that is not set takes the color of the key before its dot, so `string.escape` follows `string`. Keys that are not set keep the highlighter's own colors.

| Key               | Colors                                    |
| ----------------- | ----------------------------------------- |
| `attribute`       | Attribute names, as in HTML and XML.      |
| `boolean`         | `true` and `false`.                       |
| `comment`         | Comments.                                 |
| `comment.doc`     | Documentation comments.                   |
| `constant`        | Named constants and built-in values.      |
| `emphasis`        | Italic text in markup such as Markdown.   |
| `emphasis.strong` | Bold text in markup.                      |
| `function`        | Function names.                           |
| `keyword`         | Keywords and storage modifiers.           |
| `link_uri`        | Link addresses in markup.                 |
| `number`          | Numbers.                                  |
| `operator`        | Operators.                                |
| `property`        | Members, and the keys of JSON and YAML.   |
| `punctuation`     | Punctuation outside comments and strings. |
| `string`          | Strings.                                  |
| `string.escape`   | Escape sequences such as `\n`.            |
| `string.regex`    | Regular expressions.                      |
| `string.special`  | Symbols and other special strings.        |
| `tag`             | Tag names, as in HTML and XML.            |
| `title`           | Headings in markup.                       |
| `type`            | Type, class, struct and enum names.       |
| `variable`        | Variables.                                |

## What changes your colors

- **High contrast:** the _High contrast_ option replaces some colors, whatever the theme sets. The theme editor shows a warning while it is on.
- **Imports:** importing a **SourceGit** theme or a KDE scheme fills keys it can't give from the ones it does, such as `accent_hover` from `accent` and `text`. A JSON theme file is read as it is.

## KDE Plasma color schemes

**Use the KDE Plasma color scheme** and **Load KDE colors** read `kdeglobals` and set the keys below. `Group.Key` names a key of the `[Colors:Group]` group, such as `Window.BackgroundNormal`. `mix(a, b, t)` is `a` moved toward `b` by `t`, from 0 (`a`) to 1 (`b`). The window color decides whether the scheme goes to the light or the dark appearance. A key the scheme can't give keeps the built-in color of that appearance.

Names used in the tables:

| Name                              | Taken from                                                                                              |
| --------------------------------- | ------------------------------------------------------------------------------------------------------- |
| `window`                          | `Window.BackgroundNormal`                                                                               |
| `text`                            | `Window.ForegroundNormal`                                                                               |
| `view`                            | `View.BackgroundNormal`, else `window`                                                                  |
| `view_text`                       | `View.ForegroundNormal`, else `text`                                                                    |
| `accent`                          | `Selection.BackgroundNormal`, else `View.DecorationFocus`                                               |
| `focus`                           | `View.DecorationFocus`, else `accent`                                                                   |
| `hover`                           | `View.DecorationHover`, else `focus`                                                                    |
| `positive`, `neutral`, `negative` | `View.ForegroundPositive`, `View.ForegroundNeutral`, `View.ForegroundNegative`                          |
| `frameContrast`                   | `[KDE] frameContrast`, the "Frames and outlines" contrast of the Plasma colors settings; 0.2 by default |

`Window.BackgroundAlternate` is not used: Qt uses only the view's alternate color, for striped rows.

### Interface colors from KDE

| Key                                                                 | Value                                                                                  | Note                                                                                                                            |
| ------------------------------------------------------------------- | -------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `ui.bar_background`                                                 | `Header.BackgroundNormal`, else `window`                                               | Breeze paints the menu bar with the Header colors; schemes without them, such as Breeze Classic, use the window color.          |
| `ui.background`                                                     | `window`                                                                               |                                                                                                                                 |
| `ui.frame_background`                                               | `mix(window, view, 0.3)`                                                               | Breeze's frame color.                                                                                                           |
| `ui.menu_background`                                                | `mix(window, view, 0.3)`                                                               | Breeze draws menus in its frame color.                                                                                          |
| `ui.tooltip_background`                                             | `Tooltip.BackgroundNormal`, else `ui.menu_background`                                  |                                                                                                                                 |
| `ui.tooltip_text`                                                   | `Tooltip.ForegroundNormal`, else `text`                                                |                                                                                                                                 |
| `ui.view_background`                                                | `view`                                                                                 |                                                                                                                                 |
| `ui.view_background_alt`                                            | `View.BackgroundAlternate`, else `mix(view, text, 0.03)`                               |                                                                                                                                 |
| `ui.border`                                                         | `mix(window, text, frameContrast)`                                                     | Breeze's frame outline color.                                                                                                   |
| `ui.border_strong`                                                  | `mix(window, text, 1.5 × frameContrast)`                                               |                                                                                                                                 |
| `ui.control`                                                        | `Button.BackgroundNormal`                                                              |                                                                                                                                 |
| `ui.control_hover`                                                  | `mix(ui.control, hover, 0.15)`                                                         | Plasma marks a hovered button by its border; the fill only leans toward the hover color.                                        |
| `ui.control_pressed`                                                | `mix(ui.control, hover, 0.3)`                                                          |                                                                                                                                 |
| `ui.control_group`                                                  | `window − (ui.control − window)`; when the two are the same, `mix(window, text, 0.05)` | The window color moved away from the button color by the same step, so the track is darker than both in light and dark schemes. |
| `ui.control_group_hover`                                            | `text` at 13 % opacity                                                                 | A mid-tone hover color can match the track; the text always moves away from it.                                                 |
| `ui.control_group_pressed`                                          | `text` at 20 % opacity                                                                 |                                                                                                                                 |
| `ui.item_hover`                                                     | `hover` at 30 % opacity                                                                | Breeze's hovered menu item, as a tint over whatever is below.                                                                   |
| `ui.item_pressed`                                                   | `hover` at 45 % opacity                                                                |                                                                                                                                 |
| `ui.text`                                                           | `text`                                                                                 |                                                                                                                                 |
| `ui.text_dim`                                                       | `Window.ForegroundInactive`                                                            |                                                                                                                                 |
| `ui.text_disabled`                                                  | `mix(ui.text_dim, window, 0.45)`                                                       |                                                                                                                                 |
| `ui.text_selected`                                                  | Not set: `ui.text`                                                                     |                                                                                                                                 |
| `ui.accent`                                                         | `accent`                                                                               |                                                                                                                                 |
| `ui.accent_hover`                                                   | `mix(accent, text, 0.15)`                                                              |                                                                                                                                 |
| `ui.accent_pressed`                                                 | `mix(accent, text, 0.3)`                                                               |                                                                                                                                 |
| `ui.item_selected`                                                  | `mix(view, accent, 0.5)`                                                               | Clearly stronger than the hover tint.                                                                                           |
| `ui.accent_text`                                                    | `Selection.ForegroundNormal`, else black or white                                      | Black or white, whichever reads better on `accent`.                                                                             |
| `ui.success`                                                        | `positive`                                                                             |                                                                                                                                 |
| `ui.warning`                                                        | `neutral`                                                                              |                                                                                                                                 |
| `ui.danger`                                                         | `negative`                                                                             |                                                                                                                                 |
| `ui.transparency_checker_1`                                         | `mix(window, text, 0.04)`                                                              |                                                                                                                                 |
| `ui.transparency_checker_2`                                         | `mix(window, text, 0.1)`                                                               |                                                                                                                                 |
| `ui.side_left`, `ui.side_middle`, `ui.side_right`, `ui.folder_icon` | Built-in                                                                               |                                                                                                                                 |

### Compare view colors from KDE

| Key                                           | Value                                                | Note                                                 |
| --------------------------------------------- | ---------------------------------------------------- | ---------------------------------------------------- |
| `diff.text_background`                        | `view`                                               | Code views take the view color, like Kate.           |
| `diff.text`                                   | `view_text`                                          |                                                      |
| `diff.overview_background`                    | `view`                                               |                                                      |
| `diff.gutter_background`                      | `mix(view, view_text, 0.03)`                         |                                                      |
| `diff.gutter_text`                            | `mix(diff.text, view, 0.5)`                          |                                                      |
| `diff.added_line`                             | `mix(view, positive, 0.15)`                          |                                                      |
| `diff.added_text`                             | `mix(view, positive, 0.35)`                          |                                                      |
| `diff.added_line_current`                     | `mix(diff.added_line, diff.added_text, 0.3)`         |                                                      |
| `diff.removed_line`                           | `mix(view, negative, 0.15)`                          |                                                      |
| `diff.removed_text`                           | `mix(view, negative, 0.35)`                          |                                                      |
| `diff.removed_line_current`                   | `mix(diff.removed_line, diff.removed_text, 0.3)`     |                                                      |
| `diff.changed_line`                           | `mix(view, focus, 0.15)`                             |                                                      |
| `diff.changed_text`                           | `mix(view, focus, 0.35)`                             |                                                      |
| `diff.changed_line_current`                   | `mix(diff.changed_line, diff.changed_text, 0.3)`     |                                                      |
| `diff.changed_text_current`                   | Built-in                                             |                                                      |
| `diff.moved_line`                             | `mix(view, focus, 0.08)`                             |                                                      |
| `diff.conflict_line`                          | `mix(view, negative, 0.22)`                          |                                                      |
| `diff.conflict_line_current`                  | `mix(diff.conflict_line, diff.conflict_marker, 0.3)` |                                                      |
| `diff.conflict_marker`                        | `negative`                                           |                                                      |
| `diff.added_marker`                           | `positive`, at 3:1 on the view                       |                                                      |
| `diff.removed_marker`                         | `negative`, at 3:1 on the view                       |                                                      |
| `diff.change_marker`                          | `focus`                                              |                                                      |
| `diff.modified`                               | `focus`                                              | Semantic/Tree “modified” status.                     |
| `diff.moved`                                  | Mix of `focus` toward purple, at 3:1 on the view     | Semantic/Tree “moved” status.                        |
| `diff.unchanged`                              | `mix(view, view_text, 0.45)`, at 3:1 on the view     | Semantic/Tree “unchanged” status.                    |
| `diff.overview_viewport`                      | `focus`                                              |                                                      |
| `diff.missing_line`                           | `mix(view, view_text, 0.05)`                         |                                                      |
| `diff.missing_line_current`                   | `mix(diff.missing_line, diff.text, 0.05)`            |                                                      |
| `diff.ignored_line`                           | `mix(view, view_text, 0.02)`                         |                                                      |
| `diff.table_grid_line`                        | `mix(view, view_text, 0.15)`                         |                                                      |
| `diff.search_match`                           | `mix(view, neutral, 0.4)`                            |                                                      |
| `diff.current_line`                           | `accent`                                             |                                                      |
| `diff.text_selection`, `diff.text_occurrence` | Made by OxideMerge                                   | Made to suit `diff.text` and `diff.text_background`. |
| `diff.folder_error_row`                       | Built-in                                             |                                                      |
| `syntax.*`                                    | Built-in                                             | The scheme has no syntax colors.                     |
