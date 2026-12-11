# Rebuild the web build of the engine (the wasm player used by the editor preview) and lay out
# the assets it fetches at runtime.
#
# Output: public/player/wasm/{dps_player.js,dps_player_bg.wasm} and public/player/assets/ (a copy
# of assets/). Both are build artifacts and are gitignored, so a fresh clone has to run this once.
#
# This is `cargo rustc` rather than a plain bin build because:
#   - the engine's default features include `video` (ffmpeg static lib), which has no wasm build,
#     hence --no-default-features --features play,wasm_player (`wasm_player` is the feature the bin
#     requires, see DPS/dps/Cargo.toml);
#   - miniquad's wasm backend imports host functions with no Rust declarations, so linking needs
#     --allow-undefined.
# tools/patch_bindgen.mjs is required afterwards: wasm-bindgen turns those imports into
# `import * as importN from "env"`, and no browser has an "env" module (see the script header).
#
# Usage (from the repository root):
#   powershell -NoProfile -ExecutionPolicy Bypass -File DPR\public\player\build.ps1

$ErrorActionPreference = "Stop"

# ...\repository\DPR\public\player -> ...\repository
$repo = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path
$player = $PSScriptRoot
# Build artifacts land in <repo>\target by default; a local .cargo/config.toml or
# CARGO_TARGET_DIR can move that elsewhere. Try CARGO_TARGET_DIR first, then both
# layouts, and locate the wasm actually produced instead of assuming one path.
$targetCandidates = @()
if ($env:CARGO_TARGET_DIR) { $targetCandidates += $env:CARGO_TARGET_DIR }
$targetCandidates += (Join-Path $repo "target")
$targetCandidates += (Join-Path (Split-Path $repo) "target")

# The sandbox this repo is developed in denies %TEMP%; keep compiler temp files under
# the build directory (already writable) instead of somewhere outside the checkout.
$tmpRoot = Join-Path $targetCandidates[0] "cargo-temp"
if (-not (Test-Path $tmpRoot)) { New-Item -ItemType Directory -Force $tmpRoot | Out-Null }
$env:TEMP = $tmpRoot
$env:TMP = $env:TEMP

$env:RUSTFLAGS = '--cfg getrandom_backend="wasm_js"'

Push-Location $repo
try {
    cargo rustc -p dps --bin wasm_player --release --target wasm32-unknown-unknown `
        --no-default-features --features play,wasm_player -- -C link-arg=--allow-undefined
    if ($LASTEXITCODE -ne 0) { throw "cargo rustc failed" }

    $wasm = $null
    foreach ($candidate in $targetCandidates) {
        $path = Join-Path $candidate "wasm32-unknown-unknown\release\wasm_player.wasm"
        if (Test-Path $path) { $wasm = $path; break }
    }
    if (-not $wasm) { throw "wasm_player.wasm not found under: $($targetCandidates -join ', ')" }

    # wasm-bindgen must match the wasm-bindgen version in Cargo.lock (0.2.x); rustup
    # installs it into the cargo bin directory, but fall back to PATH when it is
    # somewhere else.
    $wasmBindgen = Join-Path $env:USERPROFILE ".cargo\bin\wasm-bindgen.exe"
    if (-not (Test-Path $wasmBindgen)) { $wasmBindgen = "wasm-bindgen" }

    & $wasmBindgen $wasm `
        --out-dir (Join-Path $player "wasm") --out-name dps_player --target web --no-typescript
    if ($LASTEXITCODE -ne 0) { throw "wasm-bindgen failed" }

    node (Join-Path $player "tools\patch_bindgen.mjs") (Join-Path $player "wasm\dps_player.js") dps_player
    if ($LASTEXITCODE -ne 0) { throw "patch_bindgen failed" }

    # The player page loads the font, resource pack skins and sounds via `assets/...`, so keep a
    # mirror of the repository's assets next to it. Two files are render-only (the recorder's
    # background and the loading-screen character), never read by the wasm player, and dropping
    # them keeps the installer from shipping a second ~5 MB copy.
    robocopy (Join-Path $repo "assets") (Join-Path $player "assets") /MIR /NFL /NDL /NJH /NJS /NC /NS | Out-Null
    foreach ($name in @("background.png", "char.png")) {
        $stale = Join-Path (Join-Path $player "assets") $name
        if (Test-Path $stale) { Remove-Item -Force $stale }
    }
} finally {
    Pop-Location
}

Write-Host "web engine rebuilt: $player"
