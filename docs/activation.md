# Font activation

Typothek activates fonts for the signed-in user. It needs no administrator
rights and leaves the font file where it is.

| Mode | How | Lasts |
|---|---|---|
| Until sign-out | `AddFontResourceExW` | until you sign out or restart |
| Permanent | the same, plus a value under `HKCU\Software\Microsoft\Windows NT\CurrentVersion\Fonts` that points at the file | until you deactivate it (needs Windows 10 1809 or later) |

After a change Typothek posts `WM_FONTCHANGE` to all windows.

Typothek records what it activated and only ever deactivates those fonts.
Fonts in Windows' own folders are shown as active and cannot be deactivated
from Typothek. `typothek-cli deactivate-all` undoes everything; the
uninstaller runs it.

At start Typothek compares its record with Windows: session activations from
an earlier sign-in are forgotten, permanent ones whose registry value was
removed elsewhere are dropped, and active fonts whose file is missing (a
drive that is not connected) are reported, not dropped.

## Measured on 2026-12-13

One test font (not installed before), Windows 10 LTSC 2021:

| Step | Result |
|---|---|
| Activate for the session | Windows lists the family; 11 ms |
| Deactivate | the family is gone again |
| Activate permanently | the family is listed and the registry value exists |
| Deactivate | family and registry value are gone |
| Activate 50 files | 9.9 s with 16 threads, 14.5 s one after another (see below) |

The budget for 50 fonts is 1 s and it is missed by a wide margin on this PC.
The cause, measured on 2026-12-14: loading one font for all programs took
about 255 ms, loading it for one program only (`FR_PRIVATE`) took 0 to 3 ms.
When a font is loaded for all programs, Windows tells every open window and
waits for the answers. Three programs on this PC answered slowly (about 107,
87 and 48 ms, together about 250 ms). With none of them in the way, one font
took 5 to 11 ms. Typothek cannot shorten the wait; activation runs in the
background, so the window stays usable.

## Programs

Checked on 2026-12-14 with one font activated for the session, Windows 10
LTSC 2021:

| Program | Activated font shows up | Deactivated font disappears |
|---|---|---|
| Word 16 | at once, no restart | after Word is restarted |
| Affinity (2026) | after Affinity is restarted | after Affinity is restarted |
| Chrome | in a newly started Chrome; not in a page that is already open, even after a reload | in a newly started Chrome |

Not checked: Photoshop, Illustrator and InDesign (not installed here).
Blender loads fonts from files and has no list of installed fonts, so
activation does not matter to it.

Rule of thumb: if an activated font does not show up, restart the program.
