<#
.SYNOPSIS
    Builds LivelyDreams release binaries, portable ZIP, native setup bundle,
    optional Inno Setup installer, and optional MSIX Microsoft Store package.
#>
[CmdletBinding()]
param(
    [switch]$SkipTests,
    [switch]$BuildMsix,
    [switch]$BuildInno
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) "..")).Path
Push-Location $RepoRoot

try {
    $cargoToml = Get-Content "Cargo.toml" -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not parse workspace version from Cargo.toml"
    }

    Write-Host "=== Building LivelyDreams v$Version ===" -ForegroundColor Cyan

    if (-not $SkipTests) {
        Write-Host "Running workspace unit tests..."
        cargo test --workspace
        if ($LASTEXITCODE -ne 0) { throw "cargo test failed" }
    }

    Write-Host "Compiling release binaries..."
    cargo build --workspace --release
    if ($LASTEXITCODE -ne 0) { throw "cargo build --release failed" }

    $OutDir = Join-Path $RepoRoot "release"
    $PortableDir = Join-Path $OutDir "LivelyDreams-$Version-Windows-x64-Portable"
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    if (Test-Path $PortableDir) { Remove-Item -Recurse -Force $PortableDir }
    New-Item -ItemType Directory -Force -Path $PortableDir | Out-Null

    $Bins = @(
        "LivelyDreams.exe",
        "LivelyDreamsEngine.exe",
        "LivelyDreamsWebHelper.exe",
        "LivelyDreamsSetup.exe"
    )
    foreach ($bin in $Bins) {
        $src = Join-Path $RepoRoot "target\release\$bin"
        if (-not (Test-Path $src)) {
            throw "Missing built binary: $src"
        }
        Copy-Item -Path $src -Destination (Join-Path $PortableDir $bin) -Force
    }
    Copy-Item -Path (Join-Path $RepoRoot "README.md") -Destination (Join-Path $PortableDir "README.md") -Force
    if (Test-Path (Join-Path $RepoRoot "LICENSE")) {
        Copy-Item -Path (Join-Path $RepoRoot "LICENSE") -Destination (Join-Path $PortableDir "LICENSE") -Force
    }
    if (Test-Path (Join-Path $RepoRoot "CHANGELOG.md")) {
        Copy-Item -Path (Join-Path $RepoRoot "CHANGELOG.md") -Destination (Join-Path $PortableDir "CHANGELOG.md") -Force
    }
    $BundledSrc = Join-Path $RepoRoot "assets\bundled-wallpapers"
    if (Test-Path $BundledSrc) {
        Copy-Item -Path $BundledSrc -Destination (Join-Path $PortableDir "bundled-wallpapers") -Recurse -Force
    }

    $ZipPath = Join-Path $OutDir "LivelyDreams-$Version-Windows-x64-Portable.zip"
    if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
    Compress-Archive -Path "$PortableDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
    Write-Host "Created portable archive: $ZipPath" -ForegroundColor Green

    if ($BuildInno) {
        $iscc = Get-Command "iscc.exe" -ErrorAction SilentlyContinue
        if (-not $iscc) {
            $defaultIscc = "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe"
            if (Test-Path $defaultIscc) { $iscc = Get-Item $defaultIscc }
        }
        if ($iscc) {
            $isccPath = if ($iscc.PSObject.Properties['Source']) { $iscc.Source } else { $iscc.FullName }
            Write-Host "Building Inno Setup installer with $isccPath ..."
            & $isccPath "/DAppVersion=$Version" (Join-Path $RepoRoot "packaging\LivelyDreams.iss")
            if ($LASTEXITCODE -ne 0) { throw "ISCC failed" }
        } else {
            Write-Warning "Inno Setup (ISCC.exe) not found; skipping .iss build."
        }
    }

    if ($BuildMsix) {
        & (Join-Path $RepoRoot "packaging\msix\build-msix.ps1") -Version "$Version.0"
    }

    Write-Host "=== Release artifacts in $OutDir ===" -ForegroundColor Cyan
    Get-ChildItem $OutDir -File | Format-Table Name, Length -AutoSize
}
finally {
    Pop-Location
}
