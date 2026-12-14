# Builds Typothek and packs the portable version: a zip with both programs.
# Run from the repository root:  powershell -File packaging\build-portable.ps1
$ErrorActionPreference = 'Stop'
cargo build --release --locked
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$version = (Select-String -Path crates\typothek-app\Cargo.toml -Pattern '^version = "(.+)"').Matches[0].Groups[1].Value
$dir = "target\portable\Typothek-$version"
Remove-Item -Recurse -Force target\portable -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dir | Out-Null
Copy-Item target\release\typothek.exe, target\release\typothek-cli.exe, README.md, LICENSE $dir
@'
Typothek, portable

Start typothek.exe. To keep the library beside the program instead of in
%APPDATA%\Typothek, start it like this:

    typothek.exe --db data\typothek.db

Before you delete this folder, run

    typothek-cli.exe deactivate-all

(add --db data\typothek.db if you used that), so no activated font is left
behind in Windows.
'@ | Set-Content -Encoding utf8 "$dir\PORTABLE.txt"
Compress-Archive -Path $dir -DestinationPath "target\portable\Typothek-$version-portable.zip" -Force
"Wrote target\portable\Typothek-$version-portable.zip"
