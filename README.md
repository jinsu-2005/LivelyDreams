<div align="center">
  <img src="assets/icons/icon-192.png" alt="LivelyDreams" width="76" />
  <h1>LivelyDreams</h1>
  <p><strong>Ultra-lightweight open-source live wallpaper engine for Windows 10 &amp; 11.</strong></p>

  <p>
    <a href="https://github.com/jinsu-2005/LivelyDreams/releases/tag/v1.0.0"><img src="https://img.shields.io/badge/release-v1.0.0-34D399?style=flat-square" alt="v1.0.0" /></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-blue?style=flat-square" alt="GPL-3.0" /></a>
    <a href="https://jinsu-2005.github.io/LivelyDreams/"><img src="https://img.shields.io/badge/website-live-1C1C1C?style=flat-square" alt="Website" /></a>
    <a href="https://github.com/jinsu-2005/LivelyDreams-Gallery"><img src="https://img.shields.io/badge/discover-gallery-34D399?style=flat-square" alt="Discover Gallery" /></a>
  </p>

  <img src="docs/screenshots/hero-dark.png" alt="LivelyDreams v1.0.0" width="900" />
</div>

---

## Why LivelyDreams

- **0% GPU when hidden** — Auto-pauses on maximized apps, File Explorer, snapped split windows, fullscreen games, display off, and sleep.
- **Native Rust engine** — DXVA hardware video decoding (D3D11 down to D3D10 for older laptops), DirectComposition overlays, and ~2 MB RAM when paused.
- **0 MB Studio on close** — Close the UI completely while `LivelyDreamsEngine.exe` stays silent in the system tray.
- **Native video FPS & 1080p optimizer** — Match original video FPS, adjust speed up to `8x`, grade colors live, or downscale 4K to 1080p H.264 natively.
- **Universal web wallpapers** — Supports **Lively**, **Wallpaper Engine (Web)**, **DesktopHut**, **Sucrose**, and standard HTML5/WebGL ZIPs with 64-band WASAPI audio reactivity.
- **Windows 11 UI & Themes** — Collapsible icon rail, Dark & Light modes, curated + online themes, 6 custom app icons, and a custom Direct2D Fluent tray menu.

---

## Screenshots

<table>
  <tr>
    <td><img src="docs/screenshots/collapsed-rail.png" alt="Condensed Icon Rail" /><br /><sub>Condensed Icon Rail</sub></td>
    <td><img src="docs/screenshots/light-mode.png" alt="Clean Light Mode" /><br /><sub>Clean Light Mode</sub></td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/discover.png" alt="Discover Gallery" /><br /><sub>Live Discover Gallery</sub></td>
    <td><img src="docs/screenshots/themes.png" alt="Themes Studio" /><br /><sub>Themes Studio &amp; App Icons</sub></td>
  </tr>
</table>

---

## Download (`v1.0.0`)

- **Windows Installer (Recommended):** [LivelyDreams-1.0.0-Windows-x64-Setup.exe](https://github.com/jinsu-2005/LivelyDreams/releases/download/v1.0.0/LivelyDreams-1.0.0-Windows-x64-Setup.exe)
- **Portable ZIP:** [LivelyDreams-1.0.0-Windows-x64-Portable.zip](https://github.com/jinsu-2005/LivelyDreams/releases/download/v1.0.0/LivelyDreams-1.0.0-Windows-x64-Portable.zip)
- **Microsoft Store / MSIX:** [v1.0.0 Release Assets](https://github.com/jinsu-2005/LivelyDreams/releases/tag/v1.0.0) · Store manifest in [`packaging/msix/`](packaging/msix/)

---

## Discover Gallery & Web Compatibility

- **Community Gallery:** Browse or submit free wallpapers & themes at [**jinsu-2005/LivelyDreams-Gallery**](https://github.com/jinsu-2005/LivelyDreams-Gallery) (synced directly into the app's **Discover** tab with SHA-256 verification and hover previews).
- **Creator Guide & Format Report:** See [`docs/WEB_WALLPAPER_COMPATIBILITY.md`](docs/WEB_WALLPAPER_COMPATIBILITY.md) for Lively, Wallpaper Engine, DesktopHut, and Sucrose ZIP schemas.

---

## Build from Source

Requires Windows 10/11 x64 and stable Rust (`x86_64-pc-windows-msvc`).

```powershell
cargo test --workspace
cargo build --workspace --release
.\scripts\build-release.ps1 -BuildInno -BuildMsix
```

---

## Links & License

- **Website:** [jinsu-2005.github.io/LivelyDreams](https://jinsu-2005.github.io/LivelyDreams/)
- **Author:** [Jinsu J](https://github.com/jinsu-2005)
- **Issues & Discussions:** [Issues](https://github.com/jinsu-2005/LivelyDreams/issues) · [Discussions](https://github.com/jinsu-2005/LivelyDreams/discussions)
- **License:** GNU GPL v3.0 ([`LICENSE`](LICENSE)) · [`CHANGELOG.md`](CHANGELOG.md)
