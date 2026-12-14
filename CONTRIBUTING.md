# Contributing

Thank you for helping with Typothek.

## Before you start

- Speed comes first. The performance budget is in [PRD.md](PRD.md), section 4.
  A change that breaks a line of that table needs a very good reason.
- Typothek must never move, change or delete a user's font file.
- Font files are untrusted input. Cap every count you read from a file.

## Working on the code

```powershell
cargo build --release
```

```powershell
cargo test --release
```

```powershell
target\release\typothek-cli.exe budget
```

`budget` scans the fonts on your PC into a temporary library and fails if a
checked budget line is missed. The window has its own benchmark:
`typothek.exe --bench out.json` scrolls and types by itself and writes the
frame times.

`typothek.exe --script steps.txt` plays clicks, drags, keys and text into the
window through the same path as real input and saves screenshots, so the
interface can be tried without touching the mouse. The steps are listed at
the top of `crates/typothek-app/src/script.rs`.

Use a library of your own while developing, so your real one stays untouched:
`--db target\dev.db` works for both programs.

## Do not add font files

Do not commit font files, not even open ones, without their license file.
Tests build what they need from the fonts on the machine.

## Pull requests

- One topic per pull request.
- Say what you measured if the change touches scanning, filtering or drawing.
- New text in the interface is plain and short. License information always
  says where it came from.
