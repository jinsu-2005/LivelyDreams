# Microsoft Store (MSIX) Packaging Guide

This folder contains everything required to package **LivelyDreams** as a Windows 10/11 **MSIX** bundle for sideloading or **Microsoft Store** submission via Partner Center.

> **Live Microsoft Store Listing:** [apps.microsoft.com/detail/9NJH2DT493S4](https://apps.microsoft.com/detail/9NJH2DT493S4) (`Package/Identity/Name: JinsuJ.LivelyDreams` · `Store ID: 9NJH2DT493S4`)

## Contents
- `AppxManifest.xml` — Full-trust Desktop Bridge (`runFullTrust`) MSIX manifest declaring `LivelyDreams.exe`, `LivelyDreamsEngine.exe` (`windows.startupTask`), file associations, and visual assets.
- `Assets/` — All 56 Microsoft Store logo, tile, taskbar (`targetsize` + `altform-unplated` + `altform-lightunplated`), and splash screen PNGs across `scale-100`, `125`, `150`, `200`, and `400`.
- `build-msix.ps1` — PowerShell script that stages the x64 release executables + manifest + assets and packs them with Windows SDK `makeappx.exe` (and optionally signs with `signtool.exe`).

## Local Build (Requires Windows 10/11 SDK)
```powershell
# 1. Build release binaries
cargo build --workspace --release

# 2. Pack unsigned MSIX (ready for Partner Center upload)
.\packaging\msix\build-msix.ps1

# Optional: Pack with your Partner Center identity + sign for local sideload testing
.\packaging\msix\build-msix.ps1 `
  -IdentityName "YourReserved.LivelyDreams" `
  -Publisher "CN=XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX" `
  -PublisherDisplayName "Your Publisher Name" `
  -PfxPath "path\to\codesign.pfx" `
  -PfxPassword "your-password"
```

## Microsoft Store Submission Steps
1. Reserve the app name **LivelyDreams** in [Microsoft Partner Center](https://partner.microsoft.com/dashboard).
2. Copy the assigned **Package/Identity/Name**, **Publisher**, and **PublisherDisplayName** from Partner Center → *Product Management → Product Identity*, and update `STORE_PRODUCT_ID` in `crates/core/src/lib.rs` with your assigned Store Product ID (so *Check in Microsoft Store* opens your exact listing).
3. Pass those values to `build-msix.ps1` (or update `AppxManifest.xml` directly). `build-msix.ps1` automatically stages `LivelyDreams.exe`, `LivelyDreamsEngine.exe`, `LivelyDreamsWebHelper.exe`, `LICENSE`, `Assets\`, and the 5 original starter wallpapers in `bundled-wallpapers\`.
4. Upload the generated `release\LivelyDreams-<version>-x64.msix` directly to your Partner Center submission (Microsoft Store re-signs packages automatically — do not upload a self-signed certificate).
5. Because LivelyDreams integrates with the native desktop (`Progman`/`WorkerW` and `LivelyDreamsEngine.exe`), include a brief note in the Store certification notes explaining why `runFullTrust` is required for live desktop wallpaper rendering.
