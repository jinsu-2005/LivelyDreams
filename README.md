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

  <img src="docs/media/readme-demo.gif" alt="LivelyDreams live Windows 11 desktop demo" width="820" />
</div>

---

## Why LivelyDreams

- **0% GPU when hidden** — Auto-pauses on maximized apps, File Explorer, snapped split windows, fullscreen games, display off, and sleep.
- **Native Rust engine** — Hardware DXVA video decoding (D3D11 down to D3D10 for older laptops), DirectComposition overlays, and ~11 MB live RAM (~2 MB when paused).
- **Close Studio to 0 MB RAM** — Exit the UI completely while `LivelyDreamsEngine.exe` stays silent in the system tray.
- **Bring your own video** — Drop MP4, WebM, MKV, MOV, or GIF files. Match native FPS, link huge movie files with 0 MB cloned, tune speed up to `8x`, and grade colors live.
- **Universal web wallpapers** — Drop any HTML5, WebGL, Canvas, audio-reactive scene, or community ZIP/folder with 64-band WASAPI audio and auto-detected controls.
- **Built-in Discover Gallery** — Stream and apply community wallpapers directly from [`LivelyDreams-Gallery`](https://github.com/jinsu-2005/LivelyDreams-Gallery) with live hover previews and SHA-256 verification.

---

## Screenshots

<table>
  <tr>
    <td><img src="docs/media/01-hero-desktop.jpg" alt="Live Interactive Desktop" /><br /><sub>Interactive WebGL Desktop (11.8 MB RAM · 0.0% GPU)</sub></td>
    <td><img src="docs/media/02-video-dxva.jpg" alt="4K DXVA Video Library" /><br /><sub>4K Hardware DXVA Video Wallpapers</sub></td>
  </tr>
  <tr>
    <td><img src="docs/media/03-interactive-webgl.jpg" alt="Universal WebGL Wallpapers" /><br /><sub>Interactive WebGL Scenes &amp; Live Clocks</sub></td>
    <td><img src="docs/media/04-discover-gallery.jpg" alt="Live Discover Gallery" /><br /><sub>Built-In Discover Gallery with Live Previews</sub></td>
  </tr>
</table>

---

## Download (`v1.0.0`)

- **Windows Installer (Recommended):** [LivelyDreams-1.0.0-Windows-x64-Setup.exe](https://github.com/jinsu-2005/LivelyDreams/releases/download/v1.0.0/LivelyDreams-1.0.0-Windows-x64-Setup.exe)
- **Portable ZIP:** [LivelyDreams-1.0.0-Windows-x64-Portable.zip](https://github.com/jinsu-2005/LivelyDreams/releases/download/v1.0.0/LivelyDreams-1.0.0-Windows-x64-Portable.zip)
- **Microsoft Store / MSIX:** [v1.0.0 Release Assets](https://github.com/jinsu-2005/LivelyDreams/releases/tag/v1.0.0) · Store manifest in [`packaging/msix/`](packaging/msix/) · Store submission pack in [`media/ms-store/`](media/ms-store/)

---

## Discover Gallery & Web Creator Docs

- **Community Gallery:** Browse or submit free wallpapers & themes at [**jinsu-2005/LivelyDreams-Gallery**](https://github.com/jinsu-2005/LivelyDreams-Gallery).
- **Web Wallpaper Specification & Compatibility Report:** See [`docs/WEB_WALLPAPER_COMPATIBILITY.md`](docs/WEB_WALLPAPER_COMPATIBILITY.md).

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
