# fisch-macro
# Copyright (C) 2026 Isara
# SPDX-License-Identifier: GPL-3.0-only
#
# Builds the release exe and the installer: target\installer\fisch-macro-setup-<version>.exe
# Needs Inno Setup 6 (winget install JRSoftware.InnoSetup).

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
# Strip this machine's folder names (the Windows user name among them) from the paths a release build keeps.
$root = (Resolve-Path "$PSScriptRoot\..").Path
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { "$env:USERPROFILE\.cargo" }
$env:RUSTFLAGS = "--remap-path-prefix=$root=src --remap-path-prefix=$cargoHome=cargo --remap-path-prefix=$env:USERPROFILE=home"
cargo build --release --bin fisch-macro
if ($LASTEXITCODE -ne 0) { throw 'cargo build failed' }

$iscc = @(
    "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { throw 'Inno Setup 6 not found. Install it with: winget install JRSoftware.InnoSetup' }

& $iscc /Q "/DAppVersion=$version" installer\fisch-macro.iss
if ($LASTEXITCODE -ne 0) { throw 'Inno Setup failed' }
Get-Item "target\installer\fisch-macro-setup-$version.exe" | Select-Object Name, Length
