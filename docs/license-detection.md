# License detection

Typothek sorts every font file into one of eight classes: SIL Open Font
License, Apache, Ubuntu Font License, public domain / CC0, free for personal
use, commercial, bundled with software, unknown.

It is a heuristic and not legal advice. The interface says so wherever a
license is shown, and every verdict names its source and how sure it is.

## Where the verdict comes from, in this order

1. The license address in the font (name ID 14), then the license text
   (ID 13), then the copyright notice (ID 0): known wording or addresses.
2. A license file beside the font, or one folder up: `OFL.txt`, `LICENSE`,
   `COPYING`, `UFL.txt`, a `README`, an EULA.
3. Fonts in the Windows font folder, or made by Microsoft or Apple, count as
   bundled with software.
4. Wording of a commercial license in the font, or a foundry known to sell
   its fonts, counts as commercial.
5. Otherwise: unknown.

You can correct the class for one file, for a folder or for a foundry. The
most specific correction wins.

## Measured accuracy

Test set: [testdata/license-labels.csv](../testdata/license-labels.csv), 71
families. Run on 2026-12-13 against a library of 1,339 font files:

| Result | Families |
|---|---|
| Correct | 71 (100%) |
| Unknown | 0 |
| Wrong | 0 |

Read this number with care:

- The labels were written from memory of the Google Fonts catalogue and of
  what ships with Windows; they were not checked against each foundry.
- The set holds only open and bundled fonts. It has no commercial and no
  "personal use only" fonts, which are the hard cases.
- In the same library 66 of 1,339 files stayed "unknown", among them the
  TeX Gyre and URW families, whose licenses (GUST, AGPL with exception) have
  no class of their own.

Repeat the measurement with `typothek-cli licenses testdata\license-labels.csv`.
