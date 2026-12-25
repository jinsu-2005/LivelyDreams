<#
.SYNOPSIS
    Builds a Microsoft Store-ready MSIX package for LivelyDreams.
.DESCRIPTION
    Stages the release executables (LivelyDreams.exe, LivelyDreamsEngine.exe,
    LivelyDreamsWebHelper.exe), AppxManifest.xml, and Store PNG assets, then
    invokes Windows SDK makeappx.exe (and optionally signtool.exe).
.PARAMETER ReleaseDir
    Directory containing the compiled x64 release binaries.
    Defaults to ..\..\target\release relative to this script.
.PARAMETER OutputPath
    Output .msix file path. Defaults to ..\..\release\LivelyDreams-0.4.0-x64.msix.
.PARAMETER Version
    4-part MSIX version string (e.g. 0.4.0.0). Overrides AppxManifest Version in staging.
.PARAMETER IdentityName
    Optional Partner Center Package/Identity/Name override.
.PARAMETER Publisher
    Optional Partner Center Package/Identity/Publisher override (e.g. "CN=XXXXXXXX-...").
.PARAMETER PublisherDisplayName
    Optional Partner Center PublisherDisplayName override.
.PARAMETER PfxPath
    Optional code-signing PFX certificate path for sideload testing.
    (Note: Microsoft Store signs packages automatically upon submission.)
.PARAMETER PfxPassword
    Optional password for PfxPath.
#>
[CmdletBinding()]
param(
    [string]$ReleaseDir = "",
    [string]$OutputPath = "",
    [string]$Version = "",
    [string]$IdentityName = "",
    [string]$Publisher = "",
    [string]$PublisherDisplayName = "",
    [string]$PfxPath = "",
    [string]$PfxPassword = ""
)

$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = (Resolve-Path (Join-Path $ScriptDir "..\..")).Path

if ([string]::IsNullOrWhiteSpace($ReleaseDir)) {
    $ReleaseDir = Join-Path $RepoRoot "target\release"
}
if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"') {
        $Version = "$($Matches[1]).0"
    } else {
        $Version = "0.4.0.0"
    }
}
$ShortVer = ($Version -split '\.')[0..2] -join '.'
if ([string]::IsNullOrWhiteSpace($OutputPath)) {
    $OutDir = Join-Path $RepoRoot "release"
    New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
    $OutputPath = Join-Path $OutDir "LivelyDreams-$ShortVer-x64.msix"
}

function Find-WindowsSdkTool([string]$ToolName) {
    $cmd = Get-Command $ToolName -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }

    $kitsRoot = "${env:ProgramFiles(x86)}\Windows Kits\10\bin"
    if (Test-Path $kitsRoot) {
        $found = Get-ChildItem -Path $kitsRoot -Directory |
            Sort-Object Name -Descending |
            ForEach-Object { Join-Path $_.FullName "x64\$ToolName" } |
            Where-Object { Test-Path $_ } |
            Select-Object -First 1
        if ($found) { return $found }
    }
    return $null
}

$makeappx = Find-WindowsSdkTool "makeappx.exe"
if (-not $makeappx) {
    throw "Windows SDK makeappx.exe not found. Install the Windows 10/11 SDK or run on GitHub Actions windows-latest."
}

$RequiredBins = @(
    "LivelyDreams.exe",
    "LivelyDreamsEngine.exe",
    "LivelyDreamsWebHelper.exe"
)
foreach ($bin in $RequiredBins) {
    $p = Join-Path $ReleaseDir $bin
    if (-not (Test-Path $p)) {
        throw "Missing required release binary: $p. Run 'cargo build --workspace --release' first."
    }
}

$StageDir = Join-Path $RepoRoot "target\msix-stage"
if (Test-Path $StageDir) {
    Remove-Item -Recurse -Force $StageDir
}
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null
New-Item -ItemType Directory -Force -Path (Join-Path $StageDir "Assets") | Out-Null

foreach ($bin in $RequiredBins) {
    Copy-Item -Path (Join-Path $ReleaseDir $bin) -Destination (Join-Path $StageDir $bin) -Force
}

Copy-Item -Path (Join-Path $ScriptDir "Assets\*") -Destination (Join-Path $StageDir "Assets") -Recurse -Force

$BundledSrc = Join-Path $RepoRoot "assets\bundled-wallpapers"
if (Test-Path $BundledSrc) {
    Copy-Item -Path $BundledSrc -Destination (Join-Path $StageDir "bundled-wallpapers") -Recurse -Force
}
$LicenseSrc = Join-Path $RepoRoot "LICENSE"
if (Test-Path $LicenseSrc) {
    Copy-Item -Path $LicenseSrc -Destination (Join-Path $StageDir "LICENSE") -Force
}

# Copy and patch AppxManifest.xml
[xml]$manifest = Get-Content (Join-Path $ScriptDir "AppxManifest.xml") -Raw
$manifest.Package.Identity.Version = $Version
if (-not [string]::IsNullOrWhiteSpace($IdentityName)) {
    $manifest.Package.Identity.Name = $IdentityName
}
if (-not [string]::IsNullOrWhiteSpace($Publisher)) {
    $manifest.Package.Identity.Publisher = $Publisher
}
if (-not [string]::IsNullOrWhiteSpace($PublisherDisplayName)) {
    $manifest.Package.Properties.PublisherDisplayName = $PublisherDisplayName
}
$manifestOut = Join-Path $StageDir "AppxManifest.xml"
$manifest.Save($manifestOut)

$outParent = Split-Path -Parent $OutputPath
if (-not (Test-Path $outParent)) {
    New-Item -ItemType Directory -Force -Path $outParent | Out-Null
}
if (Test-Path $OutputPath) {
    Remove-Item -Force $OutputPath
}

Write-Host "Packing MSIX using $makeappx ..."
& $makeappx pack /d $StageDir /p $OutputPath /o
if ($LASTEXITCODE -ne 0) {
    throw "makeappx pack failed with exit code $LASTEXITCODE"
}

if (-not [string]::IsNullOrWhiteSpace($PfxPath)) {
    $signtool = Find-WindowsSdkTool "signtool.exe"
    if (-not $signtool) {
        throw "signtool.exe not found in Windows SDK."
    }
    Write-Host "Signing MSIX with $PfxPath ..."
    $signArgs = @("sign", "/fd", "SHA256", "/a", "/f", $PfxPath)
    if (-not [string]::IsNullOrWhiteSpace($PfxPassword)) {
        $signArgs += @("/p", $PfxPassword)
    }
    $signArgs += $OutputPath
    & $signtool @signArgs
    if ($LASTEXITCODE -ne 0) {
        throw "signtool failed with exit code $LASTEXITCODE"
    }
}

Write-Host "MSIX package ready: $OutputPath"
