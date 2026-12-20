<#
.SYNOPSIS
    Rebuilds the static ARMv7 Kobo Libra Colour binary (`sumi-kobo`) and stages `kobo-release/`.
.DESCRIPTION
    Uses the portable Zig toolchain and compiled upstream FBInk inside `.toolchain/` to cross-compile
    `sumi-kobo` for `armv7-unknown-linux-musleabihf` with zero WSL/Docker dependencies.
#>
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$zig = Join-Path $root ".toolchain\zig\zig.exe"
$fbink = Join-Path $root ".toolchain\FBInk"
$obj = Join-Path $fbink "arm_obj"
$cc = Join-Path $root ".toolchain\zig-arm-cc.exe"
$ar = Join-Path $root ".toolchain\zig-arm-ar.cmd"

if (-not (Test-Path $zig) -or -not (Test-Path "$obj\libfbink.a")) {
    throw "Missing .toolchain/zig or .toolchain/FBInk/arm_obj/libfbink.a"
}

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"

# 1. Recompile C shim in case fbink_shim.c changed
& $zig cc -target arm-linux-musleabihf -mcpu=cortex_a7 -O2 -Wall -Wextra `
    -I"$fbink" -DFBINK_FOR_KOBO -DFBINK_MINIMAL -DFBINK_WITH_DRAW -DFBINK_WITH_IMAGE -DFBINK_WITH_INPUT `
    -c "$root\crates\sumi-kobo\csrc\fbink_shim.c" -o "$obj\fbink_shim.o"
if ($LASTEXITCODE -ne 0) { throw "fbink_shim.c compile failed ($LASTEXITCODE)" }
& $zig ar rcs "$obj\libfbink_shim.a" "$obj\fbink_shim.o"
if ($LASTEXITCODE -ne 0) { throw "libfbink_shim.a archive failed ($LASTEXITCODE)" }

# 2. Cross-compile static ARMv7 release binary
$env:CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER = $cc
$env:CC_armv7_unknown_linux_musleabihf = $cc
$env:AR_armv7_unknown_linux_musleabihf = $ar
$env:CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_RUSTFLAGS = "-C target-cpu=cortex-a7 -C target-feature=+crt-static -C link-self-contained=no"

Push-Location $root
try {
    cargo build --release --target armv7-unknown-linux-musleabihf -p sumi-kobo
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
} finally {
    Pop-Location
}

# 3. Stage drag-and-drop kobo-release/ with strict Unix LF line endings
$rel = Join-Path $root "kobo-release"
if (Test-Path $rel) { Remove-Item -Recurse -Force $rel }
New-Item -ItemType Directory -Force -Path "$rel\.adds\sumi", "$rel\.adds\nm" | Out-Null

Copy-Item -Force "$root\target\armv7-unknown-linux-musleabihf\release\sumi-kobo" "$rel\.adds\sumi\sumi-kobo"

function Write-UnixLF($src, $dst) {
    $text = [System.IO.File]::ReadAllText($src)
    $lf = $text.Replace("`r`n", "`n").Replace("`r", "`n")
    [System.IO.File]::WriteAllBytes($dst, [System.Text.UTF8Encoding]::new($false).GetBytes($lf))
}

Write-UnixLF "$root\crates\sumi-kobo\dist\sumi.sh"   "$rel\.adds\sumi\sumi.sh"
Write-UnixLF "$root\crates\sumi-kobo\dist\nickel.sh" "$rel\.adds\sumi\nickel.sh"
Write-UnixLF "$root\crates\sumi-kobo\dist\nm_sumi"   "$rel\.adds\nm\sumi"
Copy-Item -Force "$root\crates\sumi-kobo\dist\INSTALL_KOBO.txt" "$rel\INSTALL_KOBO.txt"

Write-Host "`nReady! Copy '$rel\.adds' to the root of your Kobo Libra Colour." -ForegroundColor Green
