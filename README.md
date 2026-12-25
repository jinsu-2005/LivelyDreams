# LivelyDreams

An ultra-lightweight, open-source **Windows 10/11** native live wallpaper engine built in **Rust** with Direct3D 11, DXVA hardware video decoding, DirectComposition, and an on-demand isolated Edge WebView2 helper.

> **Version:** `v0.4.0` · **License:** GPL-3.0-only · **Platforms:** Windows 10 (2004+) & Windows 11 (including 24H2 / 26H2)

---

## Highlights (v0.4.0)

- **Ultra-Low GPU & RAM Footprint**
  - **Direct DXVA Hardware Video Bypass:** Neutral-graded video wallpapers blit straight from Media Foundation's DXVA decoder to an opaque `DXGI_SWAP_EFFECT_FLIP_DISCARD` swapchain via fixed-function `VideoProcessorBlt`, bypassing the 3D shader pipeline entirely.
  - **Smart Auto-Pause:** Automatically pauses rendering, trims GPU driver memory, and trims process working sets when fullscreen or maximized apps cover the desktop, when locked, or on battery.
  - **Isolated WebView2 Helper (`0 MB` when unused):** Only spawns when an HTML/WebGL wallpaper is active; uses `ICoreWebView2_3::TrySuspend`, CSS/WebGL pause freezes, low-power WebGL defaults, and Job Object (`KILL_ON_JOB_CLOSE`) cleanup with zero zombie processes.
  - **Zero-Idle-Redraw Studio UI:** Event-driven Slint UI (`winit-software` default) uses ~0% GPU when idle and exits cleanly to **0 MB RAM** on close while the background engine keeps running.
- **Modern Windows 11 Fluent UI**
  - Refined Dark & Light Slate/Mica surface hierarchy, 1 px hairline borders, theme-matched native Win11 title bar chrome, 6 curated accent colors driving active controls everywhere, and a unified multi-resolution `.ico` (16×16–256×256).
  - **Trigger-Anchored Popover Dropdowns:** Settings & Customize dropdowns open cleanly anchored below (or flipped above near screen bottom) their trigger with keyboard navigation (`Up`/`Down`/`Enter`/`Esc`) and click-outside dismissal.
  - **Wallpaper Gallery Polish:** Reliable hover action buttons, debounced smooth continuous hover previews with instant memory release on leave, and a cursor-anchored **Right-Click Context Menu** (*Apply to Display*, *Customize*, *Pause/Resume Preview*, *Favorite*, *Open File Location*, *Delete*).

> **Note on Desktop Widgets:** The experimental desktop widgets subsystem has been archived cleanly into [`future update plan/widget/`](future%20update%20plan/widget/) for a dedicated future release, keeping the v0.4.0 core focused and lean.

---

## Architecture

| Binary | Crate | Purpose |
|---|---|---|
| **`LivelyDreams.exe`** | `crates/studio` | Native Slint desktop library & settings UI (exits to 0 MB RAM on close) |
| **`LivelyDreamsEngine.exe`** | `crates/engine` | Persistent Win32 background engine (`Progman`/`WorkerW`, D3D11/DXVA, DirectComposition, System Tray, Named Pipe IPC) |
| **`LivelyDreamsWebHelper.exe`** | `crates/web-helper` | Isolated on-demand Edge WebView2 host for HTML/CSS/WebGL/interactive wallpapers (0 MB when unused) |
| **`LivelyDreamsSetup.exe`** | `crates/installer` | Native Direct2D per-user Windows installer & uninstaller |

Supporting workspace crates: `crates/core` (`studio-core` config, library scanner, per-wallpaper metadata) and `crates/ipc` (`studio-ipc` framed `postcard` Named Pipe protocol).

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

## Packaging & Distribution

### Portable Archive + Native Installer + Inno Setup + MSIX
```powershell
# Build Portable ZIP + Native LivelyDreamsSetup.exe
.\scripts\build-release.ps1

# Also build Inno Setup installer and Microsoft Store MSIX package
.\scripts\build-release.ps1 -BuildInno -BuildMsix
```

- **Inno Setup Script:** [`packaging/LivelyDreams.iss`](packaging/LivelyDreams.iss)
- **Microsoft Store (MSIX):** [`packaging/msix/AppxManifest.xml`](packaging/msix/AppxManifest.xml), 56 Store tile/logo PNG assets in [`packaging/msix/Assets/`](packaging/msix/Assets/), and [`packaging/msix/README.md`](packaging/msix/README.md)
- **Automated Releases:** Pushing a git tag `v*` triggers [`.github/workflows/release.yml`](.github/workflows/release.yml), which runs tests, builds release binaries, packages the Portable ZIP, Inno Setup installer, and MSIX Store bundle with `SHA256SUMS.txt`, and publishes them to GitHub Releases.

---

## Screenshots (v0.4.0 Checklist)

Capture and drop updated v0.4.0 screenshots into `docs/screenshots/` for the repository showcase and Microsoft Store listing:

- [ ] `docs/screenshots/01-gallery-dark.png` — Wallpaper Library (Dark Mode, hover preview + action icons)
- [ ] `docs/screenshots/02-gallery-light.png` — Wallpaper Library (Light Mode + Right-Click Context Menu)
- [ ] `docs/screenshots/03-settings-general.png` — Redesigned Settings with anchored popover dropdown open
- [ ] `docs/screenshots/04-settings-performance.png` — Performance rules & Live Resource Monitor (low GPU/RAM)
- [ ] `docs/screenshots/05-customize-drawer.png` — Per-wallpaper Customize / Properties panel
- [ ] `docs/screenshots/06-desktop-live.png` — Live Windows 11 desktop with active wallpaper & system tray menu

---

## Brand & Icon Assets (`assets/icons/`)
- **Windows:** `app.ico` (16 / 24 / 32 / 48 / 64 / 128 / 256 px, 32-bit RGBA), `mstile-150x150.png`, `browserconfig.xml`
- **Microsoft Store (MSIX):** `packaging/msix/Assets/` (`StoreLogo`, `Square44x44Logo` + `targetsize` / `altform-unplated`, `Square150x150Logo`, `Wide310x150Logo`, `LargeTile`, `SmallTile`, `SplashScreen`)
- **Web / PWA:** `favicon.ico`, `icon.svg`, `site.webmanifest`, `apple-touch-icon.png`, `icon-{16..1024}.png`

---

## License

Licensed under **GPL-3.0-only**. See [`Cargo.toml`](Cargo.toml) and [`CHANGELOG.md`](CHANGELOG.md) for version history.
