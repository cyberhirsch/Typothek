# Typothek — Tasks

Follows [PRD.md](PRD.md). "Budget" means the performance table in PRD section 4. A milestone is done when its acceptance line holds on the reference library (10,000 files).

## Milestone 0 — Spikes (decide before building)

- [x] Assemble the test library: 10,000 font files — built without a download: `testdata/make-reference-library.py` copies the 1,339 fonts on this PC eight times and changes the family names in each copy, giving 10,592 files in 2,912 families (5.3 GB in `D:\Typothek-testlib\reference-10k`). It is synthetic: the size and shape of a large library, not its variety. A library of 10,000 different fonts and the 50,000-file stretch set still need a download, which needs a go-ahead.
- [x] Add a set of deliberately broken font files for scanner tests — 16 cases built at test time from a font on the machine (`crates/typothek-core/tests/broken_files.rs`), so no font file sits in the repository
- [x] Render spike A (native Rust, `wgpu`): virtualized list of 10,000 rows, editable preview text — `spikes/render-native`, measured 2026-12-13 (results below). It uses one texture per row, not a glyph atlas yet.
- [x] ~~Render spike B (Tauri 2)~~ — dropped; native Rust chosen on 2026-12-13 without building it
- [x] Measure: frame times while scrolling, keystroke-to-preview time, start-up time, memory (spike A only)
- [x] Activation spike: `AddFontResourceExW` + `WM_FONTCHANGE`, and the per-user registry entry pointing at a file in place — confirmed on 2026-12-13 with one test font in both modes; see milestone 6 and `docs/activation.md`
- [x] Check the activation spike in Affinity, Photoshop or Illustrator, Word, Blender and a browser; note which need a restart — Word, Affinity and Chrome checked on 2026-12-14 (see milestone 5 and `docs/activation.md`); Photoshop and Illustrator are not installed on this PC
- [x] Confirm where Google publishes its font tag data: `tags/all/families.csv` in the `google/fonts` repository — 35,230 rows for 1,951 families, format `family,,/Group/Tag,weight 0–100`; groups Expressive, Sans, Serif, Slab, Script, Seasonal, Theme, Monospace, Purpose, Quality, Special use. `tags/tags_metadata.csv` names the tags.
- [x] Confirm the license of that tag data: the repository states none for the `tags` folder (its license folders cover the fonts only) — not confirmed with Google. Decided on 2026-12-14 to build the import all the same. Typothek does not contain or ship the data: the import reads `families.csv` from the user's own copy of the repository.
- [x] Decide the UI stack: native Rust
- [x] Decide: project license, minimum Windows version — MIT (confirmed with the public release on 2026-12-14) and Windows 10 1809 (set in the installer, open to change)
- [x] Set up the repository, CI build and the benchmark harness — local git repository, `.github/workflows/ci.yml` (never run: nothing is pushed), `typothek-cli budget` and `typothek --bench`

Acceptance: a written decision on the stack with the measurements, and a prototype that meets the scrolling and preview budgets.

### Spike A results (2026-12-13)

Run: 1,325 font files on disk (1,361 faces) repeated to 10,000 rows, each row rendered separately; 32 pt preview, 13 rows visible, 8 worker threads, frame rate uncapped. Machine: 16-core CPU, RTX 3090 — well above the reference machine. Raw data: `spikes/render-native/bench-cold.json`.

| Budget line | Budget | Measured |
|---|---|---|
| Scroll at 30 rows/s | no frame above 33 ms | worst frame 6.4 ms; no empty rows |
| Scroll at 400 rows/s | no frame above 33 ms, no empty rows | one frame of 40.6 ms in 4,883; 2 empty row-frames in 67,178 |
| Row visible → preview drawn (after a jump) | ≤ 50 ms | median 5.9 ms, worst 11.4 ms for the whole view |
| Keystroke → all visible rows updated | ≤ 50 ms | median 6.2 ms, worst 10.1 ms |
| Name filter over 10,000 rows | ≤ 30 ms | 1.4 ms |
| First scan | ≥ 500 files/s | about 12,000 files/s (files were probably in the OS cache) |
| Start to first frame, index cached | ≤ 1 s | 0.92 s; full first view 1.04 s — at the limit |
| Memory | ≤ 300 MB | 238 MB with 600 cached rows |

Open after this run:

- [x] Find the cause of long frames in fast scrolling — repeated on the idle PC on 2026-12-14 (5 % CPU load, no other job): four runs over 11,248 rows and three over 50,451 rows, fast scrolling had no frame above 17.3 ms except one of 22 ms in the very last frame of a run. The earlier long frames came from other load on the PC.
- [x] Shorten start-up — measured again on the idle PC: window and GPU ready after 660 to 785 ms, first frame after 754 to 885 ms (four runs, 11,248 rows). Inside the 1 s budget when nothing else loads the PC; an earlier run under load took 1.68 s. Creating the window before the GPU device was not tried.
- [x] Repeat on a real 10,000-file library, on an integrated GPU, and with vsync on — done as far as this PC allows, see "Real library, software renderer and vsync" below: the real library is the Google Fonts collection (3,939 files, not 10,000); there is no integrated GPU, so the software renderer stood in; vsync on and off gave the same frame times here
- [x] Add color fonts and non-Latin text to the benchmark — `--text` sets the benchmark text. Run on 2026-12-14 with Latin, Cyrillic, Greek, Hebrew, Arabic, Chinese and Japanese in one line, and with emoji: no empty row, fast scroll worst 11.7 ms and 4.4 ms, keystroke worst 9.7 ms and 8.4 ms, slowest single line 17 ms and 24 ms on a worker thread.
- [x] Record which files fail to parse: `C:\Windows\Fonts\mstmc.ttf` (the reason is not recorded yet)

## Milestone 1 — Scan and index

Code: `crates/typothek-core` (library) and `crates/typothek-cli` (the `typothek-cli` command: `scan`, `stats`, `failed`, `dupes`, `watch`, `fuzz`).

- [x] Database schema: sources, files, faces, families, tags, lists, projects, license, activation — `db.rs`, schema version 1. The tables for tags, lists, license and activation are a first draft; nothing uses them yet.
- [x] Font parser: names, family grouping, weight, width, slant, PANOSE, OS/2 class, `fsType`, vendor, character map, variable axes, color tables, OpenType features — `parse.rs`, on `skrifa` / `read-fonts`
- [x] Support TTF, OTF, TTC, OTC, WOFF, WOFF2 — TTF, OTF, TTC and WOFF2 ran on real files; no OTC or WOFF file was at hand, so those two paths are untested
- [x] Parallel scanner with progress, running off the UI thread — `scan.rs`: thread pool for parsing, one writer, progress callback and cancel flag
- [x] Incremental rescan by path, size and modified time
- [x] Content hash (BLAKE3) and duplicate detection
- [x] File watcher for sources — `watch.rs` and `typothek-cli watch`; not connected to a UI yet
- [x] Default sources: Windows system and per-user font folders, read-only
- [x] Guarded parsing: a broken file is recorded with its error and never crashes the scan — a panic in the parser becomes an error for that file. A hard crash (stack overflow, a file cut off while mapped) is not caught; that needs a separate parser process.
- [x] In-memory snapshot loaded at start-up — `snapshot.rs`: one record per face, grouped by family, duplicates flagged. Facet bit sets come with milestone 3.
- [x] Fuzz the parser path with the broken-file set — the broken set passes (no panic, every reject has a reason); also: `typothek-cli fuzz` damaged 300 real fonts 100 times each (30,000 cases, 0 panics, slowest 6.1 ms). 96% of the damaged copies still parsed, so the damage is mild; the broken-file set of milestone 0 does not exist yet.
- [x] A source folder that is missing keeps its fonts in the index and is reported — the status bar names the folder, Settings marks it "not available", and a row whose file cannot be read says "File not available or not readable" instead of staying empty (checked with a folder moved away)
- [x] Run on the 10,000-file reference library — see "Reference library results" below

Acceptance: first scan ≥ 500 files per second; unchanged rescan ≤ 2 s; start to interactive ≤ 1 s.

### Milestone 1 results (2026-12-13)

Library: 1,339 font files on this PC (Windows fonts, per-user fonts, `TOP100`, 14 WOFF2 files) — 1,375 faces, 371 families, 235 variable faces, 173 sets of duplicate files. 8 parser threads. Not the 10,000-file reference library and not the reference machine.

| Budget line | Budget | Measured |
|---|---|---|
| First scan, files not in the OS cache | ≥ 500 files/s | 709 files/s (1.95 s in all) |
| First scan, files in the OS cache | ≥ 500 files/s | about 3,900 files/s with 8 threads, 1,200 with 1 |
| Rescan, nothing changed | ≤ 2 s | 28–35 ms |
| Open database and load the snapshot | part of ≤ 1 s | 14–26 ms |
| Start to interactive | ≤ 1 s | not measured: there is no window yet. The spike needed 1.05 s for window and GPU alone. |

- Database size: 3.7 MB. Snapshot in memory: 0.2 MB.
- One file fails: `C:\Windows\Fonts\mstmc.ttf`, "Invalid sfnt version 0xFC14D95B" — not a font file in a known format.
- 7 unit tests pass (parser, database, scan / rescan / change / remove, watcher).

## Milestone 2 — Browse and preview

Code: `crates/typothek-app` (the `typothek` program). It opens the library database, scans in the background, rescans when a source folder changes, and draws every preview itself from the font file.

- [x] Virtualized list view, one row per family, styles expandable
- [x] Virtualized grid view
- [x] Text pipeline: shaping, glyph rasterization — `swash`, on worker threads. **Changed from the plan:** there is no GPU glyph atlas; each line is one cached texture, as in the spike, and that met the budget. Text is split into runs by script and each run is shaped with its own rules and direction (Arabic joins and runs right to left). Mixed-direction text is ordered by a simple rule, not the full Unicode bidirectional algorithm.
- [x] Preview-line cache per face, text and size, with a memory limit — 128 MB by default, adjustable in Settings; oldest lines are evicted a few per frame
- [x] Thumbnail cache on disk for the default preview text — `thumbs.bin` beside the database (1.6 MB for 967 fonts), held compressed in memory; a row not rendered yet shows its thumbnail enlarged. Color fonts get no thumbnail.
- [x] Global preview text field with presets and saved custom presets — Pangram, Alphabet, Numerals, Font name, Paragraph, Language sample; custom texts are saved in `presets.txt` beside the database
- [x] Size, line height, colors, light and dark ground — line height applies to the paragraph in the detail panel; list and grid previews are single lines
- [x] "Missing glyphs" marker instead of fallback glyphs
- [x] Detail view: styles, waterfall, paragraph, glyph grid with Unicode search, metadata, file locations — the glyph search takes characters, `U+0041` or a Unicode name such as "arrow"; a click copies the character
- [x] Variable-axis sliders and named instances in the detail view
- [x] OpenType feature toggles in the detail view — each feature: on, off, font default
- [x] Color font rendering (COLR first, then SVG and bitmap formats) — COLR checked on screen with Segoe UI Emoji. Color bitmaps checked on 2026-12-14 with a test font built for it (PNG images in an `sbix` table): drawn in color at the right size beside outline glyphs. SVG glyphs are drawn with resvg since 2026-12-14 and were checked with a second test font (one document for one glyph, one shared by two): right colors, on the baseline, at 12 to 96 px. Not tried: `CBDT` bitmaps (same code as `sbix`), gzip-compressed SVG documents, and a real color font of either kind, since none is on this PC. A font's SVG cannot make Typothek open other files.
- [x] Compare view for two to four pinned fonts
- [x] Keyboard navigation through list, grid and detail — the detail panel itself is reached with Tab only, as the UI library provides it

Checked on screen by screenshots: list, grid, detail panel, filters with counts, tag buttons drawn in fonts, project view, light and dark, missing-glyph marker, color emoji, Arabic and Hebrew. **Never operated by hand:** mouse clicks, drag and drop, context menus, keyboard, dialogs, sliders. Screenshots cannot exercise those.

Acceptance: scrolling and preview budgets hold; no empty rows during a fling.

### Milestone 2 results (2026-12-13, final build)

`typothek --bench`, 1,339 rows (all families expanded) from 1,375 faces, 32 pt, 13 rows visible, 8 preview threads, frame rate uncapped, RTX 3090 — not the reference library or machine. Three runs with the thumbnail file present. The list scrolls back and forth, so after the first pass every line comes from the cache; a 10,000-row library will not fit the cache and will lean on the thumbnails instead.

| Budget line | Budget | Measured (three runs) |
|---|---|---|
| Scroll at 30 rows/s | no frame above 33 ms | worst frame 33.9 / 33.5 / 6.2 ms; two runs had 2 frames just above 33 ms |
| Scroll at 400 rows/s | no frame above 33 ms, no empty rows | worst frame 6.9 / 8.9 / 11.5 ms; 95% ≤ 3 ms; no empty rows |
| Keystroke → all visible rows updated | ≤ 50 ms | median 9 ms, worst 11 ms |
| Start to first frame | ≤ 1 s | 745 / 929 / 984 ms; full first view 896 / 1,064 / 1,130 ms. An earlier run took 1.68 s. |
| Memory | ≤ 300 MB | 215 MB peak with 126 MB of cached lines |

Open after this run:

- [x] Start-up sits at the limit and varies between runs — on the idle PC 754 to 885 ms to the first frame in four runs; it depends on what else the PC is doing, since almost all of it is window and GPU set-up
- [x] A single frame of about 33.7 ms in slow scrolling — traced on 2026-12-14. The benchmark now records the app's own share of its longest frame: 0.9 to 1.2 ms of the 33.5 to 33.9 ms, in every run at the same moment, about 0.35 s after the benchmark opens all families. So the time is not spent in Typothek's interface code but after it, in drawing or in the display (two screen refreshes). It happens once per run, not during scrolling in general. What exactly waits there was not found.
- [x] Line textures are stored as RGBA although they are masks — not changed: the interface library (egui 0.38) accepts RGBA images only, so a one-channel texture would need drawing code of our own beside it. The cache limit (128 MB by default, adjustable) bounds the cost.
- [x] Repeat with the 10,000-file library — see "Reference library results" below; the preview workers kept up with fast scrolling, so no thumbnail had to stand in
- [x] Visual design is the UI library's default look; PRD open question 3 — decided on 2026-12-14: the look stays as it is for 0.1.0

### Reference library results (2026-12-13)

10,592 font files in 2,912 families (10,888 faces), generated as described in milestone 0; the window run also holds the Windows font folders, 11,248 rows with all families expanded. Same PC as before (16 cores, RTX 3090), so still not the reference machine. Files were in the OS cache.

| Budget line | Budget | Measured |
|---|---|---|
| First scan | ≥ 500 files/s | 1,013 files/s right after the files were written; 5,050 files/s on a second fresh scan |
| Rescan, nothing changed | ≤ 2 s | 24 to 26 ms |
| Open database, snapshot and index | part of ≤ 1 s | 78 ms snapshot, 93 ms with the index |
| Facet change / text search | ≤ 16 ms / ≤ 30 ms | 0.17 ms / 0.08 ms |
| Scroll at 30 rows/s | no frame above 33 ms | five runs: 95% ≤ 3.7 ms; one run clean, four with 1 or 2 frames of about 33.7 ms |
| Scroll at 400 rows/s | no frame above 33 ms, no empty rows | five runs: worst frame 6.4 to 12.1 ms; no empty and no stale rows |
| Keystroke → all visible rows updated | ≤ 50 ms | median 5 to 7 ms, worst 8.9 ms |
| Start to first frame | ≤ 1 s | 825 to 1,000 ms; full first view 956 to 1,150 ms |
| Memory | ≤ 300 MB | 229 to 233 MB; 288 MB in the run that also scanned and built 8,105 thumbnails |

Database 29 MB, thumbnail file 13 MB.

## Milestone 3 — Filters and search

Code: `crates/typothek-core/src/facets.rs` (what is computed from a font), `index.rs` (the facet index), `crates/typothek-app/src/sidebar.rs` (the panel).

- [x] Facet index as bit sets in the in-memory snapshot — one bit per option per family; rebuilt after every change to user data
- [x] Writing-system detection from the character map — 30 writing systems
- [x] Language support detection against language character sets — 35 languages, each with a sample sentence
- [x] Appearance classification (serif, sans, slab, mono, script, handwriting, display, symbol) — from PANOSE, the OS/2 class, the name, and last the shape of the capital I; one class per family by majority of its styles. No family in the test library stayed unclassified, but the class was not checked family by family.
- [x] Technology facets: variable, color, format, axes
- [x] Property facets: style count, weight range, width, italic, x-height, contrast — contrast comes from PANOSE and is missing for fonts without it
- [x] Status facets: active, favorite, in list, in project, untagged, duplicate, source
- [x] Foundry and designer facets
- [x] Filter panel with collapsible groups and live counts
- [x] As-you-type text search over family, style, foundry, designer and tags
- [x] Sort orders: name, date added, style count, weight, recently used
- [x] Smart lists: save, rename and delete a filter combination
- [x] Language filter switches the preview text to a sample in that language

Acceptance: facet change ≤ 16 ms, text search ≤ 30 ms.

Measured (2026-12-13): on the test library a facet change takes 0.04 ms and a text search 0.02 ms. On 50,000 generated families (a unit test, one style each) a facet change takes 0.8 ms and a text search 1.2 ms. Both hold with a wide margin.

## Milestone 4 — Tags

- [x] Tag and tag-group model; ship the groups Feeling, Appearance, Calligraphy, Serif, Sans Serif and Seasonal with the sets in PRD 5.3
- [x] Pre-fill the "All" tag of Serif, Sans Serif and Calligraphy, and Monospaced, from font data
- [x] Draw each tag button in a font that carries the tag
- [x] Tag editor: create, rename, merge, delete, regroup — Menu → Tags…
- [x] Tag palette with keyboard shortcuts — T opens it; 1 to 9 and 0 tag the selection
- [x] Multi-select tagging and drag onto a tag — Ctrl+click, Shift+click, Ctrl+A; drag works onto tags and onto lists
- [x] Per-style override of family tags — in the detail panel: add a tag to one style, or switch a family tag off for it
- [x] User correction of the computed appearance class — in the detail panel
- [x] Seed-tag import from Google's tag data — `typothek-cli seed-tags <families.csv>` and Menu → Import Google Fonts tags…. A family gets a tag when its best score is 50 or more (`--min-score` changes that); tags get the origin `seed` and nothing the user set is changed. Run on the real data: 10,405 family tags for 1,924 families, 3 new tags (Competent, Sincere, Brush); quality scores, "Purpose" and "Special use" are left out. The data's license is still unconfirmed and the data is not part of Typothek.
- [x] "Untagged" view for working through a new library — Status → Untagged
- [x] Export and import of tags as JSON — Menu, or `typothek-cli export` / `import`

Acceptance: tagging 500 selected families takes one action and updates the list within the filter budget.

Measured on the reference library (`typothek-cli budget`): tagging 500 families takes 6.6 ms to write and 16.2 ms until the list is filtered again — at the 16 ms limit, not under it. Rebuilding the whole index after each change is the larger part.

## Milestone 5 — Favorites, lists and projects

- [x] Favorite toggle with a keystroke — F
- [x] Lists: create, rename, delete, reorder, add and remove fonts — lists are reordered with Move up / Move down; fonts inside a list keep the order they were added in (the core can reorder them, the window has no control for it)
- [x] Projects: a list plus notes, folder path and activation set
- [x] Sidebar with favorites, lists, smart lists, projects and sources — sources are in the filter panel (Source folder) and in Settings
- [x] Add to list or project by drag, context menu and shortcut — the shortcut exists for favorites only
- [x] Export and import of lists and projects as JSON
- [x] Project export: copy font files to a folder with a license report — `LICENSES.txt`; fonts without an open license are listed before the copy and can be left out

Acceptance: user data survives moving a source folder and rescanning. By design (user data is keyed by family name and content hash, never by a scan row); covered by a unit test for rescans, not tested by actually moving a folder.

## Milestone 6 — Activation

Details and measurements: `docs/activation.md`.

- [x] Activation service: activate and deactivate a face, session mode — works per font file; a collection file activates all its faces
- [x] Permanent mode through the per-user registry entry
- [x] Batch activation for family, selection, list and project
- [x] Activation state shown in list, grid and detail; "active" filter
- [x] Project switch: activate the new project, optionally deactivate the previous one
- [x] Protect Windows system fonts from deactivation — Typothek deactivates only what it activated itself
- [x] Status view of everything Typothek activated, with "deactivate all" — Menu → Activated fonts…
- [x] Reconcile at start-up: registry against database against files on disk; report missing drives
- [x] Listen for font changes made outside Typothek and refresh state — it watches the per-user font list in the registry; fonts another program loads only for its session are not seen
- [x] Notes per application on whether a restart is needed — in `docs/activation.md`, from the checks below
- [x] Check activated fonts in Affinity, Photoshop or Illustrator, Word, Blender and a browser (from milestone 0) — checked on 2026-12-14: Word 16 lists an activated font at once and drops a deactivated one only after a restart; Affinity needs a restart both ways; Chrome does not show a newly activated font in a page that is already open, even after a reload, and a freshly started Chrome does. **Not checked: Photoshop, Illustrator, InDesign — not installed on this PC.** Blender loads fonts from files and has no list of installed fonts.

Acceptance: one font ≤ 100 ms, 50 fonts ≤ 1 s; uninstalling Typothek leaves no orphaned activations.

Measured (2026-12-13): one font 11 ms — holds. **50 fonts: 9.9 s — misses the budget by a factor of ten.** Every call after the first took 0.2 to 0.3 s inside Windows; the cause is not traced. Activation runs in the background so the window stays usable. The installer's uninstall step runs `typothek-cli deactivate-all`; the installer was built but never run.

## Milestone 7 — License

Details and accuracy: `docs/license-detection.md`.

- [x] Extract copyright, license text, license URL, vendor and `fsType` from each font
- [x] Detect sidecar license files in the font's folder and its parents — the folder and one level up
- [x] Classifier: OFL, Apache, Ubuntu Font License, public domain or CC0, personal use only, commercial, bundled with software, unknown
- [x] Store the source and confidence of each classification
- [x] User correction for a font, a folder or a foundry
- [x] License facets in the filter panel, including "free for commercial use" and "unknown"
- [x] License badge in list and grid; full text and URL in the detail view
- [x] Redistribution warning in the project export
- [x] "Not legal advice" notice where a license is shown — detail panel, export dialog, license report, About
- [x] Test set of fonts with known licenses; report the classifier's accuracy — `testdata/license-labels.csv`, 71 families: 71 correct. The set has only open and bundled fonts and its labels were written from memory, so the figure says little about commercial or personal-use fonts.

Acceptance: measured accuracy on the test set is published in the repository; every classification shows its source.

## Milestone 8 — Polish and first release

- [x] Settings: sources, cache size, default preview text, activation mode, theme — plus interface size and the project-switch rule; stored in the database
- [x] First-run flow: choose sources, scan, land in the library — a welcome window on the first start
- [x] Installer and a portable build — `target/portable/Typothek-0.1.0-portable.zip` and `target/installer/Typothek-0.1.0.msi` (WiX). The installer was tried on 2026-12-14: silent install for the current user puts both programs, README and LICENSE in `%LOCALAPPDATA%\Programs\Typothek` and a Start menu entry; uninstall removes all of it and deactivates a font that was activated permanently before. The library in `%APPDATA%\Typothek` stays, as intended.
- [x] Performance benchmark as a CI gate against the budget — the workflow ran on GitHub on 2026-12-14 for branch `main` and tag `v0.1.0`, both green (build, 17 tests, `typothek-cli budget`, 5,000 damaged fonts with no panic; 8 min 43 s). Limits of the gate: the runner has 147 font files, and the first-scan rate is only checked from 500 files up (it was 24 files/s there, from a cold disk); the window benchmark is not part of CI because it needs a GPU.
- [x] Run the stretch library (50,000 files) and record the results — see "Stretch library results" below; generated copies, not 50,000 different fonts
- [x] Accessibility pass: keyboard, contrast, scaling — keyboard navigation and an interface-size setting (75% to 200%) exist. Preview ground: main text 15.9:1 dark and 17.6:1 light, secondary text 5.4:1 and 5.1:1. Panels: the interface library's low-contrast colors are replaced, and a test checks ten text and ground pairs per theme against 4.5:1 (lowest: 5.3:1 dark, 5.0:1 light). The window's accessibility tree was read through Windows UI Automation: toolbar, sidebar, filters and now the font rows carry names. No screen reader program was run and no person with a screen reader tried it.
- [x] Trademark check on the name — searched on 2026-12-14: EUIPO eSearch has no trade mark "Typothek" or "Typotheque". WIPO's Global Brand Database (90 sources, among them the German, US and international registers) has one record for "Typothek": German registration 896096 of D. Stempel AG, class 16, expired on 31 July 2000. The type foundry Typotheque has a very similar name and no registered mark was found for it at EUIPO. This is a search, not legal advice.
- [x] README, screenshots, license file, contribution guide
- [x] First tagged release — local tag `v0.1.0` only; nothing is pushed or published

## Later

- Google Fonts catalog: show fonts not on disk and download on demand
- Auto-activation for documents in design applications
- Automatic feeling tags from a model
- macOS and Linux builds

### Stretch library results (2026-12-14)

50,312 font files in 13,832 families (51,718 faces, 25 GB), made by `testdata/make-reference-library.py` with 38 copies; copies of the 1,300 fonts on this PC with changed family names, not 50,000 different fonts. Idle PC, files in the OS cache.

| Line | Measured |
|---|---|
| First scan | 47.0 s, 1,070 files/s |
| Rescan, nothing changed | 123 ms |
| Open database and load the snapshot | 388 ms |
| Start to first frame (with the Windows fonts: 50,451 rows) | 1.19 to 1.21 s in three runs — above the 1 s budget, which is set for 10,000 files |
| Scroll at 400 rows/s | no empty row; 99 % of frames ≤ 3.8 ms; longest 16.4 to 22 ms |
| Scroll at 30 rows/s | 99 % of frames ≤ 3.7 ms; the one frame of about 33.7 ms described under milestone 2 |
| Keystroke until all visible lines are updated | worst 7.7 ms |
| Memory | 295 to 303 MB, peak 361 MB in the run that built 36,972 thumbnails |

### Checks through scripted input and other programs (2026-12-14)

- `typothek --script steps.txt` plays clicks, drags, keys and text into the window through the same path as real input and takes screenshots (`crates/typothek-app/src/script.rs`). Tried this way and seen to work: selecting a row, the row menu, the main menu, grid view, search, a filter with its counts, the sort menu, dragging a family onto a list, the size slider, arrow keys, F and P, the settings and activated-fonts windows, the tag menu, a named instance and a feature in the detail panel, activating and deactivating a family, and the light ground.
- Found and fixed that way: the glyph grid in the detail panel showed one row only.
- Not tried: the tags editor, export and import windows, the first-run window, projects, typing into the glyph search. Windows open in the top-left corner over the sidebar, not in the middle.
- Activating 50 fonts takes about 10 s here. Cause found: loading one font for all programs takes about 255 ms on this PC, and 0 to 3 ms when it is loaded for one program only. Windows tells every open window about the new font and waits for the answers; three programs here answer slowly (about 107, 87 and 48 ms, together about 250 ms). Typothek cannot shorten that; it loads fonts in the background so the window stays usable. On a PC without such programs one font took 5 to 11 ms.

### Real library, software renderer and vsync (2026-12-14)

Measured during the day with the PC in use (about 27 % CPU load, a browser and a file sync running), so the frame times are not comparable with the idle-PC runs above.

Real library: the Google Fonts collection, cloned from github.com/google/fonts — 3,939 font files in 2,080 families (813 variable, 24 color faces), 4.2 GB with the repository's other files. It is the largest set of different open fonts at hand, not 10,000.

| Line | Measured |
|---|---|
| First scan | 3,939 files in 0.9 s, 4,337 files/s, no file failed |
| Rescan, nothing changed | 247 ms (walking 20,000 files of the repository) |
| Open database and load the snapshot | 38 ms |
| Start to first frame (with the Windows fonts: 6,717 rows) | 957 to 1,007 ms in three runs |
| Scroll at 400 rows/s | no empty row; 99 % of frames ≤ 11.4 ms; 2 to 5 frames above 16.7 ms per run, longest 38 to 55 ms |
| Scroll at 30 rows/s | 99 % of frames ≤ 17.3 ms; one run clean, two with 15 frames above 16.7 ms, longest 41 and 205 ms |
| Keystroke until all visible lines are updated | median 9 to 11 ms, worst 18 ms |
| Memory | 265 to 268 MB, peak 318 MB |

The long frames are not caused by the real fonts: Typothek's own share of each was 0.9 to 1.2 ms, and the generated library, run right afterwards under the same load, showed frames of 113 and 213 ms that it never showed on the idle PC.

Cold files: after the restart the generated library's files were no longer in the OS cache. Fast scrolling then showed a stand-in (thumbnail or older line) in 6,312 and 15,668 of about 22,000 row draws, and still no empty row.

Software renderer in place of an integrated GPU (`--software`, Microsoft Basic Render Driver, 11,248 rows): 167 ms per frame in slow scrolling, 217 ms in fast scrolling, 300 ms per keystroke. Typothek is not usable without a GPU. An integrated GPU is much faster than this renderer, so this is a floor, not a forecast; no integrated GPU was at hand.

Vsync: frame times were the same with vsync on and off (about 2 ms), so the display set-up of this PC does not hold frames back and vsync could not be tested here.

### After 0.1.0 (2026-12-14)

- Del removes the selected families from the open list or project; Shift and the mouse wheel change the preview size.
- Favorites are hearts: a heart after every family name toggles the favorite.
- Ratings: 1 to 5 stars per family (keys 1 to 5 and 0, row menu, detail panel), as a filter group and a sort order, and "Hide 1-star fonts".
- `--no-defaults` in the app leaves Windows' font folders out; the screenshots in `docs/screenshots` were taken that way from the Google Fonts collection only.
- Found while taking them: Noto Color Emoji keeps 2,664 glyphs in one SVG document of 14 MB, which the size limit skipped, so most emoji were not drawn. Large documents are no longer parsed whole; only the glyph and what it refers to is. Checked on screen with ten emoji at 12 to 64 px. This is the first real SVG color font Typothek was tried with.
- Not rebuilt after these changes: the portable zip and the installer.
