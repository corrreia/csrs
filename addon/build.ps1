# Builds the csrs UI kit addon with CS2's own resource compiler (Windows only).
#
#   powershell -ExecutionPolicy Bypass -File build.ps1
#   powershell -ExecutionPolicy Bypass -File build.ps1 -Cs2 "D:\Steam\steamapps\common\Counter-Strike Global Offensive"
#
# Needs the Counter-Strike 2 Workshop Tools (not in Steam's tools list): start CS2, Settings,
# search "Workshop Tools", install, quit. They are there when a content\ folder sits next to game\.
# Then publish the addon from the Workshop Tools (README.md).

param(
    [string]$Cs2 = "",
    [string]$Addon = "csrs_ui"
)

$ErrorActionPreference = "Stop"
$src = Split-Path -Parent $MyInvocation.MyCommand.Path

if (-not $Cs2) {
    $roots = @("C:\Program Files (x86)\Steam")
    $vdf = "C:\Program Files (x86)\Steam\steamapps\libraryfolders.vdf"
    if (Test-Path $vdf) {
        foreach ($m in (Select-String -Path $vdf -Pattern '"path"\s+"(.+?)"' -AllMatches).Matches) {
            $roots += $m.Groups[1].Value.Replace('\\', '\')
        }
    }
    foreach ($r in $roots) {
        $c = Join-Path $r "steamapps\common\Counter-Strike Global Offensive"
        if (Test-Path $c) { $Cs2 = $c; break }
    }
}
if (-not $Cs2 -or -not (Test-Path $Cs2)) { throw "Counter-Strike 2 not found; pass -Cs2 <install folder>" }

$compiler = Join-Path $Cs2 "game\bin\win64\resourcecompiler.exe"
if (-not (Test-Path $compiler)) { throw "resourcecompiler.exe missing: install the CS2 Workshop Tools first (see the top of this script)" }

$content = Join-Path $Cs2 "content\csgo_addons\$Addon"
$game = Join-Path $Cs2 "game\csgo_addons\$Addon"
New-Item -ItemType Directory -Force -Path $content, $game | Out-Null
Copy-Item -Recurse -Force (Join-Path $src "panorama") $content
if (-not (Test-Path (Join-Path $game "addoninfo.txt"))) {
    Set-Content -Path (Join-Path $game "addoninfo.txt") -Value "`"AddonInfo`"`r`n{`r`n`t`"IsPlayable`"`t`"0`"`r`n}"
}
Write-Output "Sources copied to $content"

foreach ($s in (Get-ChildItem -Path (Join-Path $content "panorama") -Recurse -Include *.xml, *.css -File)) {
    & $compiler -i $s.FullName -r | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "compile failed: $($s.FullName)" }
}

$ok = $true
foreach ($f in @("panorama\layout\custom_game\csrs_ui.vxml_c", "panorama\styles\custom_game\csrs_ui.vcss_c", "panorama\styles\custom_game\csrs_ui_gen.vcss_c", "panorama\styles\custom_game\csrs_looks.vcss_c", "panorama\styles\custom_game\csrs_brand.vcss_c")) {
    $p = Join-Path $game $f
    if (Test-Path $p) { Write-Output ("OK      {0} ({1} bytes)" -f $f, (Get-Item $p).Length) }
    else { Write-Output "MISSING $f"; $ok = $false }
}
if (-not $ok) { throw "the compiler ran but produced no output; run it by hand to see its messages" }
Write-Output ""
Write-Output "Built '$Addon'. Publish it from the Workshop Tools, then set its id on the server (README.md)."
