# Typothek — Product Requirements

Status: draft 1, 2026-12-13; version 0.1.0 built the same day, checks continued on 2026-12-14. What is done and measured is in [tasks.md](tasks.md).

## 1. Summary

Typothek is an open-source font manager for Windows. It browses, previews, tags, filters, organizes and activates fonts, and it stays fast with a library of many thousands of font files.

No maintained open-source font manager with activation exists on Windows today. The freeware ones (FontBase, NexusFont) are closed, and they slow down on large libraries.

## 2. Goals and non-goals

### Goals, in priority order

1. **Speed.** Browsing and previewing thousands of fonts happens in real time. Section 4 sets the budget; every feature must fit inside it.
2. **Find the right font.** Tags and filters in the manner of Google Fonts: writing system, language, feeling, appearance, technology, license.
3. **Organize.** Favorites, lists and projects.
4. **Preview.** Custom preview text, applied to all visible fonts as you type.
5. **Activate and deactivate** fonts without admin rights and without copying files.
6. **Know the license** of every font, and filter by it.

### Non-goals for version 1

- Editing or converting fonts.
- Buying, syncing or downloading fonts from foundries or cloud services.
- macOS and Linux builds. The core stays portable so they remain possible.
- Auto-activation plugins for Adobe, Affinity or Office documents.
- Automatic "feeling" tagging by a machine-learning model.

## 3. Users

- **Designer with a large library** (5,000 to 50,000 files across several drives) who activates fonts per project and must not ship an unlicensed font.
- **Occasional user** who wants to see what is installed and try a line of text in every font.

## 4. Performance budget

This is the headline requirement. Reference library: **10,000 font files, about 3,000 families**. Stretch library: 50,000 files. Reference machine: a mid-range desktop with an SSD and an integrated GPU.

| Action | Budget |
|---|---|
| Start to first interactive frame, index already built | ≤ 1 s (aim: 500 ms) |
| Scrolling the font list | 60 fps; 95% of frames ≤ 16.7 ms, none above 33 ms |
| Row enters the viewport → its preview is drawn | ≤ 50 ms; during a fast fling a cached thumbnail shows, never an empty row |
| Keystroke in the preview text → all visible rows updated | ≤ 50 ms |
| Change a filter or tag facet → result list updated | ≤ 16 ms |
| Text search by name → result list updated | ≤ 30 ms |
| First scan, metadata only | ≥ 500 files per second; the UI is usable from the first second |
| Rescan of an unchanged library | ≤ 2 s |
| Activate or deactivate one font | ≤ 100 ms |
| Activate a project of 50 fonts | ≤ 1 s |
| Memory with the reference library open | ≤ 300 MB |

Rules that follow from the budget:

- Fonts are **never loaded into Windows** just to preview them. Typothek renders previews itself from the font file.
- The list is virtualized: only visible rows cost anything.
- Filtering runs on an in-memory index, not on the database.
- Scanning, parsing and rasterizing run off the UI thread.
- A benchmark with the reference library runs in CI; a regression against this table fails the build.

## 5. Features

### 5.1 Library and scanning

- The user adds folders as **sources**. Windows' own font folders (system and per-user) are sources by default and are read-only.
- Formats: TTF, OTF, TTC and OTC collections, WOFF, WOFF2, variable fonts, color fonts (COLR, SVG, CBDT, sbix).
- Files are indexed in place. Typothek never moves, copies or deletes a font file unless the user asks for an export.
- Scans are incremental (path, size and modified time). A file watcher picks up changes while the app runs.
- Duplicates are detected by content hash and shown as one font with several locations.
- Broken or unreadable files are listed with the reason, not silently skipped.
- Fonts are grouped into families by the typographic family name (name ID 16, then 1); styles expand under the family.

### 5.2 Browse and preview

- **List view:** one row per family with a live preview line. **Grid view:** cards. Both virtualized.
- **Preview text** is global and editable in the toolbar. Presets: pangram, alphabet, numerals, the font's own name, a paragraph, and a sample in the language chosen in the filter. Custom presets can be saved.
- Size slider, line height, foreground and background color, light and dark ground.
- **Detail view** for one family: all styles, waterfall of sizes, glyph grid with Unicode search, variable-axis sliders, OpenType feature toggles, metadata, license, file locations.
- **Compare:** pin two to four fonts and see them stacked with the same text.
- A font that lacks glyphs for the preview text shows a "missing glyphs" marker instead of fallback glyphs.

### 5.3 Filters

A filter panel like the one at Google Fonts. Facets combine with AND across groups and OR inside a group. Each facet shows a live count.

| Group | Facets | Source |
|---|---|---|
| Language | Writing system; language | Computed from the character map against language character sets |
| Feeling | Business, Fancy, Calm, Playful, Cute, Artistic, Vintage, Loud, Sophisticated, Futuristic, Active, Stiff, Innovative, Happy, Childlike, Rugged, Awkward, Excited | Tags (5.4) |
| Appearance | Holidays, Techno, Monospaced, Blobby, Marker, Art Deco, Art Nouveau, Distressed, Stencil, Wood type, Medieval, Blackletter, Pixel, Not text, Tuscan, Wacky, Shaded, Inline | Tags (5.4); Monospaced is computed |
| Calligraphy | All, Handwritten, Formal, Informal, Upright | Tags (5.4); "All" is pre-filled from PANOSE and OS/2 class |
| Serif | All, Transitional, Slab, Old Style, Modern, Humanist, Scotch, Fatface, Didone | Tags (5.4); "All" is pre-filled from PANOSE and OS/2 class |
| Sans Serif | All, Humanist, Geometric, Neo Grotesque, Rounded, Superellipse, Grotesque, Glyphic | Tags (5.4); "All" is pre-filled from PANOSE and OS/2 class |
| Technology | Variable, Color, None; also format and axes present (weight, width, slant, optical size, custom) | Computed |
| Seasonal | Lunar New Year, Valentine's, Holi, Halloween, Diwali, Christmas, Hanukkah, Kwanzaa | Tags (5.4) |
| Properties | Number of styles (slider), weight range, width, has italic, x-height, contrast | Computed |
| License | See 5.7 | Computed, correctable |
| Status | Active, inactive, favorite, in list, in project, untagged, duplicate, source folder | State |
| Foundry and designer | Free text and pick list | Name table |

- Text search matches family, style, foundry, designer and tags, as you type.
- A filter combination can be saved as a **smart list**.

### 5.4 Tags

- Tags attach to a family; a single style can override.
- Tags are grouped. The groups Feeling, Appearance, Calligraphy, Serif, Sans Serif and Seasonal ship with the sets in 5.3, which mirror the Google Fonts filter panel. The user can add tags and groups of their own (for example Use, Era, Client) and edit the shipped ones.
- Each tag button in the filter panel is drawn in a font that carries that tag, as Google does.
- Tagging is fast with many fonts selected: multi-select, a tag palette with keyboard shortcuts, drag onto a tag.
- **Seed tags:** for families that Google Fonts also carries, Typothek imports Google's published tag data so a new library is not empty. Seed tags are marked as such and can be overridden. (The data location and its license must be confirmed; see section 9.)
- Tags, lists and projects export to and import from one JSON file, so they survive a reinstall and can be shared.

### 5.5 Favorites, lists and projects

- **Favorite:** one keystroke or click per font.
- **List:** a manual, ordered set of fonts. A font can be in any number of lists.
- **Project:** a list with extras — notes, an optional folder path, and an **activation set**: "activate project" activates all its fonts, "deactivate project" turns them off again. Switching projects can deactivate the previous one.
- **Smart list:** a saved filter (5.3).
- **Export a project:** copy its font files into a folder, with a license report. Fonts whose license forbids redistribution are flagged before the copy.

### 5.6 Activation

- Activate and deactivate a style, a family, a selection, a list or a project.
- No admin rights. Font files stay where they are.
- Two modes: **until sign-out** (session only) and **permanent** (survives a restart).
- Fonts in Windows' system font folder are shown as active and cannot be deactivated from Typothek.
- A status view lists everything Typothek has activated, with one action to deactivate all.
- If a source drive is missing at start-up, its active fonts are reported as unavailable, not silently dropped.
- Mechanism, to be confirmed by a spike: `AddFontResourceExW` plus the `WM_FONTCHANGE` broadcast for the session, and a per-user registry entry (HKCU, `...\Windows NT\CurrentVersion\Fonts`) that points at the file for permanence. Requires Windows 10 1809 or later.

### 5.7 License

- Read from the font: copyright (name ID 0), license text (ID 13), license URL (ID 14), vendor (OS/2 `achVendID`) and embedding permissions (OS/2 `fsType`).
- Read from the folder: sidecar files such as `OFL.txt`, `LICENSE`, `UFL.txt`, an EULA PDF.
- Classified into: SIL OFL, Apache, Ubuntu Font License, public domain or CC0, free for personal use, commercial, bundled with software (Microsoft, Adobe and so on), unknown.
- Each classification shows **where it came from** and how sure it is. The user can correct it; a correction can apply to a whole folder or foundry.
- Filters: by license class, "free for commercial use", "may be redistributed", "embedding allowed", "unknown".
- The detail view shows the full license text and opens the license URL.
- Typothek states that the classification is a heuristic and not legal advice.

## 6. Data

- One SQLite database in `%APPDATA%\Typothek` holds sources, files, faces, families, tags, lists, projects, license records and activation state.
- At start-up the app loads a compact in-memory snapshot of it (one record per face, facets as bit sets) and filters on that.
- A preview-thumbnail cache on disk, keyed by file hash, can be deleted at any time and rebuilds itself.
- User data (tags, lists, projects, license corrections) is keyed by a content hash and family name, so it survives moving the font files.

## 7. Architecture

Decided on 2026-12-13 after the render spike (results in [tasks.md](tasks.md)): native Rust.

- **Language:** Rust, one native executable.
- **Font parsing:** the `fontations` crates (`read-fonts`, `skrifa`), memory-mapped files.
- **Previews:** Typothek's own text pipeline — shaping and glyph rasterization with `swash` on worker threads. Each preview line is cached as one texture per face, text and size. A GPU glyph atlas was planned and not built: line textures met the budget.
- **UI:** native and GPU-drawn with `egui` on `wgpu`, for the chrome and the font list alike.
- **Index:** SQLite for storage, an in-memory columnar snapshot for queries.
- **Windows integration:** `windows-sys` and `winreg` for activation, registry and font-change notifications.

Rejected without a measurement: Tauri 2 with a web UI and the same Rust core. It is quicker to style, but a web view cannot hold thousands of fonts without the core rendering the previews anyway, and the native spike met the preview budget with a wide margin.

## 8. Risks

| Risk | Mitigation |
|---|---|
| The preview budget cannot be met with the chosen UI stack | Milestone 0 is a measured prototype before any feature work |
| Some applications do not see fonts activated per user, or need a restart | Spike with Affinity, Adobe, Office, Blender; document per application |
| License detection is wrong and a user relies on it | Show source and confidence, allow correction, state that it is not legal advice |
| The name sits close to Typotheque, an existing type foundry | Check trademarks before a public release |
| Malformed font files crash the parser | Parse in a guarded worker, fuzz the scanner, list failures |
| Google's tag data is not licensed for reuse or changes format | Confirm before building the import; seed tags are optional |

## 9. Open questions

1. ~~Open-source license~~ — MIT.
2. ~~UI stack~~ — decided: native Rust (section 7).
3. ~~Visual design~~ — its own look, the interface library's default with adjusted colors, for 0.1.0.
4. Should a later version show Google Fonts that are not on disk and download them on demand?
5. ~~Minimum Windows version~~ — Windows 10 1809, set in the installer; open to change.
6. Under what terms Google's tag data may be reused. It is published at `tags/all/families.csv` in the `google/fonts` repository (1,951 families), but that folder carries no license statement.

## 10. Milestones

0. Spikes: render performance, activation, test library.
1. Scan and index.
2. Browse and preview.
3. Filters and search.
4. Tags.
5. Favorites, lists and projects.
6. Activation.
7. License.
8. Polish and first release.

The tasks for each are in [tasks.md](tasks.md).
