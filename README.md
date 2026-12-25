# LivelyDreams

An ultra-lightweight, open-source **Windows 10/11** native live wallpaper engine built in **Rust** with **zero-copy DXVA Hardware Decode MPO overlays**, DirectComposition, Direct3D 11, an isolated on-demand Edge WebView2 helper, and a modern **Windows 11 Fluent UI & Themes Studio**.

> **Version:** `v0.4.0` · **License:** GNU GPL v3.0 ([`LICENSE`](LICENSE)) · **Author:** [Jinsu J](https://github.com/jinsu-2005) · **Platforms:** Windows 10 (2004+) & Windows 11 (including 24H2 / 26H2)

---

## Highlights (v0.4.0)

### 1. Ultra-Low GPU & RAM Engine
- **Zero-Copy DXVA Hardware Decode MPO Overlay:** Neutral-graded video wallpapers decode directly into DXGI hardware decode swapchains (`IDXGIFactoryMedia::CreateDecodeSwapChainForCompositionSurfaceHandle` + DirectComposition) with **~0% 3D / VPE GPU usage** and bounded low-latency Media Foundation pools (`MF_LOW_LATENCY`). Color-graded clips automatically use a single-pass NV12 shader fallback.
- **True Frame-Pacing & Pause Resource Teardown:** `Global FPS Limit` genuinely caps decode + presentation work. Manual pause or continuous occlusion (fullscreen/maximized apps, screen lock, or battery saver) freezes the sharp current desktop frame, drops the decoder & ~30 MF threads, and drops GPU usage to **0%**.
- **Isolated WebView2 Helper (`0 MB` when unused):** Spawns on demand for HTML/WebGL/interactive wallpapers with `ICoreWebView2_3::TrySuspend`, low-power WebGL defaults, clean Job Object (`KILL_ON_JOB_CLOSE`) containment, and shared `AppUserModelID` (`LivelyDreams.App`) for tidy Windows Task Manager grouping.
- **Zero-Idle-Redraw Studio UI:** Event-driven Slint UI (`winit-software` default) uses **~0% GPU** at idle and exits cleanly to **0 MB RAM** on close while `LivelyDreamsEngine.exe` keeps running silently in the background.

### 2. Modern Windows 11 UI, Themes Studio & Fluent Tray Menu
- **Expandable Left-Sidebar Settings:** Clean left-sidebar tree (*General*, *Performance*, *Playback*, *Displays & Storage*) with concise, zero-caption icon rows and trigger-anchored popover dropdowns (edge-flipped, click-outside-to-dismiss, `Up`/`Down`/`Enter`/`Esc` keyboard navigation).
- **Themes Studio (`Themes` section below Settings):**
  - **Default System Themes:** True Windows 11 Neutral Charcoal Dark (`#1C1C1C` / `#272727`) and Clean Light (`#F3F3F3` / `#FFFFFF`).
  - **5 Curated Additional Themes:** *Midnight Blue*, *OLED Pitch Black*, *Nord Frost*, *Synthwave Glass*, and *Emerald Slate*. Selecting an Additional Theme automatically hides the top-right Light/Dark quick switcher.
  - **Windows 11 Glass & Opacity:** Native `DWMWA_SYSTEMBACKDROP_TYPE` (*Mica*, *Acrylic Glass*, *Mica Alt*, *Solid*) plus a **70%–100% Surface Opacity** slider and 7 accent swatches.
  - **Custom App Icon Picker:** 6 colorful multi-resolution `.ico` themes (*Aurora*, *Ocean*, *Emerald*, *Sunset*, *Synthwave*, *Obsidian*) updating the window title bar, taskbar, and system tray live.
- **Custom Fluent Windows 11 System Tray Menu:** Native Direct2D rounded-corner popup menu matching the active theme & accent with live telemetry header, vector icons, Pause/Resume, Clear Wallpaper, Profile selector, Trim Memory, Open Studio, and Exit.
- **Streamlined Library & Workflow:**
  - Auto-dismissing bottom-right toast notifications (pause on hover + manual dismiss).
  - Native `SHOpenFolderAndSelectItems` Explorer reveal (opens exact file location, never falls back to Documents).
  - Async non-blocking **Move Library...** with pre-flight space/permission checks, automatic rollback on failure, and a top-of-window animated progress banner.
  - Event-driven `ReadDirectoryChangesW` live library watcher + iconified gallery controls with hover tooltips.
  - Streamlined Import modal supporting drag-and-drop, direct media/archive picker, and validated **Import Web Wallpaper Folder** picker.

### 3. Standardized Web Wallpapers & 5 Bundled Original Wallpapers
- **Dual-Schema Compatibility:** Supports both **Lively Wallpaper** (`LivelyInfo.json` + `LivelyProperties.json` + `livelyPropertyListener`) and **Wallpaper Engine** (`project.json` + `general.properties` + `wallpaperPropertyListener.applyUserProperties`).
- **5 Bundled Offline Interactive Wallpapers (`assets/bundled-wallpapers/`):** Ships out-of-the-box with 5 original, copyright-free (GPL-3.0 / CC0) interactive HTML5/Canvas wallpapers (*Aurora Silk*, *Fluid Velvet*, *Minimal Glass Clock*, *Cyber Horizon*, *Midnight Rain*) with full customizable controls and live-captured animated previews.

> **Note on Desktop Widgets:** Archived cleanly into [`future update plan/widget/`](future%20update%20plan/widget/) for a dedicated future milestone.

---

## Roadmap (`v1.1` — Community Discover Gallery)

To keep the main `LivelyDreams` repository lean (< 20 MB), pure GPL-3.0, and isolated from media copyright risk, the upcoming **Discover Gallery** will live in a dedicated companion repository (`LivelyDreams-Gallery`) using zero-cost GitHub Releases + GitHub Pages (`catalog.json` with HTTP ETag offline caching, SHA-256 verification on download, and strict offline-only HTML sandboxing for community submissions).

---

## Architecture

| Binary | Crate | Purpose |
|---|---|---|
| **`LivelyDreams.exe`** | `crates/studio` | Native Slint library, Settings, Themes Studio & About UI (exits to 0 MB RAM on close) |
| **`LivelyDreamsEngine.exe`** | `crates/engine` | Persistent Win32 background engine (`Progman`/`WorkerW`, DXVA MPO Overlay, DirectComposition, Fluent D2D Tray, Named Pipe IPC) |
| **`LivelyDreamsWebHelper.exe`** | `crates/web-helper` | Isolated on-demand Edge WebView2 host for Lively & Wallpaper Engine web wallpapers (0 MB when unused) |
| **`LivelyDreamsSetup.exe`** | `crates/installer` | Native Direct2D per-user Windows installer & uninstaller |

Supporting workspace crates: `crates/core` (`studio-core` config, dual-schema metadata, library migration, Store detection) and `crates/ipc` (`studio-ipc` framed `postcard` Named Pipe protocol).

---

## Build, Test & Run

### Prerequisites
- Windows 10 (19041+) or Windows 11 (x64)
- Rust stable toolchain (`x86_64-pc-windows-msvc`) + Visual Studio Build Tools (`rc.exe` / Windows SDK)
- *(Optional)* [Inno Setup 6](https://jrsoftware.org/isinfo.php) for `.exe` wizard installer packaging
- *(Optional)* Windows 10/11 SDK (`makeappx.exe`, `signtool.exe`) for Microsoft Store `.msix` packaging

### Commands

```powershell
# Run all workspace unit tests
cargo test --workspace

# Build optimized release binaries
cargo build --workspace --release

# Run background engine memory/CPU/host benchmark
.\target\release\LivelyDreamsEngine.exe --bench

# Launch LivelyDreams Studio (auto-starts Background Engine)
.\target\release\LivelyDreams.exe
```

---

## Packaging & Microsoft Store (MSIX)

```powershell
# Build Portable ZIP + Native LivelyDreamsSetup.exe (includes 5 bundled wallpapers + GPL-3.0 LICENSE)
.\scripts\build-release.ps1

# Also build Inno Setup installer and Microsoft Store MSIX package
.\scripts\build-release.ps1 -BuildInno -BuildMsix
```

- **Inno Setup Script:** [`packaging/LivelyDreams.iss`](packaging/LivelyDreams.iss) (includes GPL-3.0 license screen + bundled wallpapers)
- **Microsoft Store (MSIX):** [`packaging/msix/AppxManifest.xml`](packaging/msix/AppxManifest.xml), 56 Store tile/logo PNG assets in [`packaging/msix/Assets/`](packaging/msix/Assets/), and [`packaging/msix/README.md`](packaging/msix/README.md)
- **Store-Aware Updates:** Packaged MSIX builds automatically detect Store identity (`GetCurrentPackageFullName`), suppress background auto-update checks, and open the Microsoft Store product page when clicking *Check in Microsoft Store*. Standalone builds keep manual GitHub Releases checks.
- **Automated CI/CD:** Pushing a `v*` tag triggers [`.github/workflows/release.yml`](.github/workflows/release.yml) to test, build, package Portable ZIP + Inno Setup `.exe` + MSIX `.msix` + `SHA256SUMS.txt`, and publish a GitHub Release.

---

## Community & Links

- **Author:** [Jinsu J](https://github.com/jinsu-2005)
- **Repository:** [github.com/jinsu-2005/LivelyDreams](https://github.com/jinsu-2005/LivelyDreams)
- **Report an Issue:** [github.com/jinsu-2005/LivelyDreams/issues](https://github.com/jinsu-2005/LivelyDreams/issues)
- **Discussions:** [github.com/jinsu-2005/LivelyDreams/discussions](https://github.com/jinsu-2005/LivelyDreams/discussions)
- **Website:** [jinsu-2005.github.io/LivelyDreams](https://jinsu-2005.github.io/LivelyDreams)

---

## License

Licensed under the **GNU General Public License v3.0 (`GPL-3.0-only`)**. See [`LICENSE`](LICENSE) and [`CHANGELOG.md`](CHANGELOG.md) for full details.
