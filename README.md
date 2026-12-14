# Typothek

An open-source font manager for Windows. It browses, previews, tags, filters,
organizes and activates fonts, and it is built to stay fast with thousands of
font files.

![List with the detail panel](docs/screenshots/list-and-detail.png)

| | |
|---|---|
| ![Grid with filters](docs/screenshots/filtered-grid.png) | ![A project on the light ground](docs/screenshots/project-light.png) |
| ![Color fonts](docs/screenshots/color-fonts.png) | The screenshots show the Google Fonts collection: a smart list with the detail panel, the grid filtered by feeling and technology, a project with its styles, and color emoji. |

Status: version 0.1.0, a first working build. Read "Known limits" before you
rely on it.

## What it does

- **Browse and preview.** A list or grid of every family, drawn by Typothek
  itself from the font files. Fonts are never loaded into Windows just to be
  looked at. Type your own preview text and all rows follow.
- **Filter like Google Fonts.** Writing system, language, feeling, appearance,
  classification, technology, license, status and more. Every option shows
  how many fonts it would leave. Save a filter as a smart list.
- **Tag.** Tag groups for feeling, appearance, serif and sans styles and
  seasons are built in; add your own. Tag many fonts at once from the menu,
  with the tag palette (T, then number keys), or by dragging them onto a tag.
- **Rate.** One to five stars per family, as a filter and a sort order;
  "Hide 1-star fonts" keeps the ones you ruled out off the screen.
- **Favorites, lists and projects.** A project is a list with notes, a folder
  and one-click activation of all its fonts.
- **Activate and deactivate** fonts for your Windows account, until sign-out
  or permanently. No administrator rights, and the font files stay where
  they are.
- **License.** Typothek reads what each font and its folder say about the
  license, shows where the answer came from, and lets you correct it. This is
  a hint, not legal advice.

Typothek never moves, changes or deletes a font file. A project export copies
files to a folder you choose.

## Build and run

Requires Windows 10 version 1809 or later and a current Rust toolchain.

```powershell
cargo build --release
```

```powershell
target\release\typothek.exe
```

The first start scans Windows' font folders. Add your own folders in the
welcome window or under Menu → Settings.

The library is stored in `%APPDATA%\Typothek`. Pass `--db <file>` to use
another place.

## Command line

`typothek-cli` works on the same library without the window:

| Command | Does |
|---|---|
| `scan` | Scan all font folders (only changed files are read again) |
| `stats`, `failed`, `dupes` | Show what the library holds |
| `watch` | Scan again whenever a font folder changes |
| `activate <file>…`, `deactivate <file>…`, `deactivate-all`, `activated` | Font activation |
| `export <file>`, `import <file>` | Tags, lists and projects as JSON |
| `seed-tags <families.csv>` | Tag families from the tag data in your copy of the Google Fonts repository |
| `licenses <labels.csv>` | Compare detected licenses with known ones |
| `budget` | Check scan and filter times against the performance budget |
| `fuzz` | Feed damaged copies of fonts to the parser |

## Keyboard

| Key | Does |
|---|---|
| Arrows, Page Up / Down, Home, End | Move through the list or grid |
| Enter, Right, Left | Open or close a family's styles |
| Ctrl+A, Ctrl+click, Shift+click | Select several families |
| F, or click the heart after a name | Favorite |
| 1 to 5, 0 | Rate the selected families with stars; 0 removes the rating |
| T, then 1–9 and 0 | Tag palette |
| P | Pin to compare |
| Del | Remove the selected families from the open list or project (font files are never deleted) |
| Shift + mouse wheel | Change the preview size |
| Esc | Close the detail panel |

## How it is built

- `crates/typothek-core` — parsing (`skrifa`), scanning, the SQLite library,
  the in-memory snapshot and facet index, license detection, activation.
- `crates/typothek-app` — the window (`egui` on `wgpu`); previews are shaped
  and rasterized with `swash` on worker threads, SVG glyphs with `resvg`.
- `crates/typothek-cli` — the command-line tool.

[PRD.md](PRD.md) has the requirements and the performance budget;
[tasks.md](tasks.md) has what is done, what was measured and what is open.
More in [docs](docs).

## Known limits

- Measured only on one fast PC. The large test libraries (10,000 and 50,000
  files) were generated from 1,339 real fonts, so they have the size of a large
  library, not its variety; the largest real one was the Google Fonts
  collection with 3,939 files.
- Typothek needs a GPU: on Windows' software renderer a frame took about 0.2 s.
  No integrated GPU was tested.
- Activating many fonts at once can be slow: Windows waits for every open
  program to answer, about 0.25 s per font on the test PC. See
  [docs/activation.md](docs/activation.md), also for which programs need a
  restart to see a font.
- License detection is a heuristic; see
  [docs/license-detection.md](docs/license-detection.md).
- Color fonts: COLR (version 0), SVG and PNG bitmap glyphs are drawn. SVG was
  checked with Noto Color Emoji, bitmaps with a small test font only. COLR
  version 1 is not drawn; such fonts show their SVG glyphs if they have them.
  Mixed left-to-right and right-to-left text is ordered by a simple rule, not
  the full Unicode algorithm.
- The Google Fonts tag data is not part of Typothek and its license is not
  stated in that repository; `seed-tags` reads your own copy.
- The interface uses the look of its UI library with adjusted colors.

## License

MIT, see [LICENSE](LICENSE). The name sits close to that of the type foundry
Typotheque; Typothek is not connected to it.
