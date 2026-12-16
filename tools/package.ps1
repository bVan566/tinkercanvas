# Builds the public download into dist\public. Uploads nothing.
# Only the files listed here are included; never the local dist folder, which
# holds personal layout, characters and notes.
$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $true
$root = Split-Path $PSScriptRoot
Set-Location $root

$cargoHome = $env:CARGO_HOME ? $env:CARGO_HOME : "$HOME\.cargo"
$private = $env:USERNAME, $HOME

# Separate target folder: these flags would otherwise rebuild everything twice.
# The separator is needed because paths may contain spaces.
$env:CARGO_ENCODED_RUSTFLAGS = @(
    # Built in, so people do not need the Visual C++ runtime installed.
    "-Ctarget-feature=+crt-static"
    "--remap-path-prefix=$root=tinkercanvas"
    "--remap-path-prefix=$cargoHome=cargo"
    "--remap-path-prefix=$HOME=home"
) -join [char]0x1f
try { cargo build --release --locked --target-dir target\public --bin tinkercanvas } finally { $env:CARGO_ENCODED_RUSTFLAGS = $null }

$meta = cargo metadata --format-version 1 --locked --filter-platform x86_64-pc-windows-msvc | ConvertFrom-Json -AsHashtable
$version = ($meta.packages | Where-Object name -eq 'tinkercanvas').version
$out = "dist\public"
$stage = "$out\tinkercanvas-$version"
if (Test-Path $out) { Remove-Item $out -Recurse -Force }
New-Item -ItemType Directory $stage | Out-Null

# Notices for every component linked into the program.
$linked = cargo tree -e normal,no-proc-macro --target x86_64-pc-windows-msvc --prefix none --locked -f '{p}' |
    Where-Object { $_ } | ForEach-Object { ($_ -split ' ')[0..1] -join ' ' } | Sort-Object -Unique
$text = [Text.StringBuilder]::new("TinkerCanvas includes the following open-source components.`n")
# For packages that name the MIT License but do not include its text.
$mit = @'
Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
'@
foreach ($p in $meta.packages | Sort-Object { $_.name }, { $_.version }) {
    if ($p.name -in 'tinkercanvas', 'tinkercanvas-engine' -or "$($p.name) v$($p.version)" -notin $linked) { continue }
    [void]$text.Append("`n$('=' * 78)`n$($p.name) $($p.version)`nLicence: $($p.license)`n$($p.repository)`n")
    if ($p.license -match 'Slint') {
        [void]$text.Append("Used under the Slint Royalty-free Desktop, Mobile, and Web Applications License 2.0.`n")
        $files = @(Get-ChildItem "$(Split-Path $p.manifest_path)\LICENSES" -Filter '*Royalty-free*')
    } else {
        $files = @(Get-ChildItem (Split-Path $p.manifest_path) -File | Where-Object Name -Match '^(LICEN[CS]E|COPYING|COPYRIGHT|NOTICE|UNLICENSE)')
    }
    if (-not $files) {
        if ($p.license -notmatch '\bMIT\b') { throw "$($p.name): no licence text found" }
        [void]$text.Append("Used under the MIT License. Copyright (c) $($p.authors -join ', ')`n`n$mit`n")
    }
    foreach ($f in $files) { [void]$text.Append("`n--- $($f.Name)`n$((Get-Content $f -Raw).Trim())`n") }
}
Set-Content "$stage\THIRD-PARTY-NOTICES.txt" $text.ToString()
Copy-Item target\public\release\tinkercanvas.exe, release\README.md, release\made-with-slint.svg, LICENSE $stage

# Refuse to package anything that identifies the person who built it.
foreach ($f in Get-ChildItem $stage -File) {
    $bytes = [IO.File]::ReadAllBytes($f)
    foreach ($content in [Text.Encoding]::Latin1.GetString($bytes), [Text.Encoding]::Unicode.GetString($bytes)) {
        foreach ($term in $private | Where-Object { $_ }) {
            if ($content.Contains($term, 'OrdinalIgnoreCase')) { throw "$($f.Name) contains a private term; nothing was packaged" }
        }
    }
}
Compress-Archive $stage "$out\tinkercanvas-$version-windows-x64.zip"
# The installer, if Inno Setup 6 is on this computer. Only building it needs
# Inno Setup; installing it needs nothing.
$iscc = "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" |
    Where-Object { Test-Path $_ } | Select-Object -First 1
if ($iscc) {
    $icon = Get-ChildItem target\public\release\build -Recurse -Filter tinkercanvas.ico | Sort-Object LastWriteTime | Select-Object -Last 1
    & $iscc /Q "/DAppVersion=$version" "/DStage=$(Resolve-Path $stage)" "/DIcon=$($icon.FullName)" "/O$(Resolve-Path $out)" installer\tinkercanvas.iss
} else {
    Write-Warning 'Inno Setup 6 not found: built the zip only'
}
Get-ChildItem $out -Recurse -File | Select-Object Length, FullName
Get-FileHash "$out\*.zip", "$out\*.exe" | Select-Object Hash, Path
