<div align="center">
  <img src="assets/icons/icon-192.png" alt="LivelyDreams" width="76" />
  <h1>LivelyDreams</h1>
  <p><strong>Ultra-lightweight open-source live wallpaper engine for Windows 10 &amp; 11.</strong></p>

  <p>
    <a href="https://apps.microsoft.com/detail/9NJH2DT493S4"><img src="https://img.shields.io/badge/Microsoft%20Store-Available%20Now-0078d4?style=flat-square&logo=microsoftstore&logoColor=white" alt="Get from Microsoft Store" /></a>
    <a href="https://github.com/jinsu-2005/LivelyDreams/releases/tag/v1.0.1"><img src="https://img.shields.io/badge/release-v1.0.1-34D399?style=flat-square&logo=github" alt="v1.0.1" /></a>
    <img src="https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-0078d4?style=flat-square&logo=windows11&logoColor=white" alt="Windows 10 / 11 x64" />
    <img src="https://img.shields.io/badge/built%20with-Rust-f97316?style=flat-square&logo=rust&logoColor=white" alt="Built with Rust" />
    <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-blue?style=flat-square" alt="GPL-3.0" /></a>
  </p>

  <p>
    <a href="https://apps.microsoft.com/detail/9NJH2DT493S4"><strong>Microsoft Store</strong></a>
    &nbsp;&bull;&nbsp;
    <a href="https://jinsu-2005.github.io/LivelyDreams/"><strong>Website</strong></a>
    &nbsp;&bull;&nbsp;
    <a href="https://jinsu-2005.github.io/LivelyDreams-Gallery/"><strong>Discover Gallery</strong></a>
    &nbsp;&bull;&nbsp;
    <a href="https://github.com/jinsu-2005/LivelyDreams/releases/latest"><strong>Releases</strong></a>
  </p>

  <img src="docs/media/readme-demo.gif" alt="LivelyDreams live Windows 11 desktop demo" width="820" />
</div>

---

## Why LivelyDreams

- **0% GPU when hidden** — Auto-pauses on maximized apps, File Explorer, snapped split windows, fullscreen games, display off, and sleep.
- **Seamless zero-flash switching** — Persistent dark desktop curtain and dark WebView2 initialization prevent Windows 11's static wallpaper from flashing between live scenes.
- **Native Rust engine** — Hardware DXVA video decoding (D3D11 down to D3D10 for older laptops), DirectComposition overlays, and ~11 MB live RAM (~2 MB when paused).
- **Close Studio to 0 MB RAM** — Exit the UI completely while `LivelyDreamsEngine.exe` stays silent in the system tray.
- **Bring your own video** — Drop MP4, WebM, MKV, MOV, or GIF files. Match native FPS, link huge movie files with 0 MB cloned, tune speed up to `8x`, and grade colors live.
- **Universal web wallpapers** — Drop any HTML5, WebGL, Canvas, audio-reactive scene, or community ZIP/folder with 64-band WASAPI audio and auto-detected controls.
- **Built-in Discover Gallery & External Sources** — Browse and apply community wallpapers directly from [**LivelyDreams Gallery**](https://jinsu-2005.github.io/LivelyDreams-Gallery/) with live hover previews, or explore curated external wallpaper websites under *Discover → External Sources*.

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

## Download (`v1.0.1`)

- **Microsoft Store (Recommended):** [**Get LivelyDreams on Microsoft Store**](https://apps.microsoft.com/detail/9NJH2DT493S4) — Automatic updates, clean install & uninstall (`Store ID: 9NJH2DT493S4`)
- **Windows Installer:** [LivelyDreams-1.0.1-Windows-x64-Setup.exe](https://github.com/jinsu-2005/LivelyDreams/releases/download/v1.0.1/LivelyDreams-1.0.1-Windows-x64-Setup.exe)
- **Portable ZIP:** [LivelyDreams-1.0.1-Windows-x64-Portable.zip](https://github.com/jinsu-2005/LivelyDreams/releases/download/v1.0.1/LivelyDreams-1.0.1-Windows-x64-Portable.zip)
- **Standalone MSIX & Checksums:** [v1.0.1 Release Assets](https://github.com/jinsu-2005/LivelyDreams/releases/tag/v1.0.1) · Store manifest in [`packaging/msix/`](packaging/msix/) · Store media pack in [`media/ms-store/`](media/ms-store/)

---

## Community Gallery & Creator Docs

- **LivelyDreams Gallery (Web Portal):** [**jinsu-2005.github.io/LivelyDreams-Gallery**](https://jinsu-2005.github.io/LivelyDreams-Gallery/) ([Source Repo](https://github.com/jinsu-2005/LivelyDreams-Gallery))
- **Web Wallpaper Specification & Compatibility Report:** [`docs/WEB_WALLPAPER_COMPATIBILITY.md`](docs/WEB_WALLPAPER_COMPATIBILITY.md)

---

## Build from Source

Requires Windows 10/11 x64 and stable Rust (`x86_64-pc-windows-msvc`).

```powershell
cargo test --workspace
cargo build --workspace --release
.\scripts\build-release.ps1 -BuildInno -BuildMsix
```

---

## Links & Legal

- **Microsoft Store:** [apps.microsoft.com/detail/9NJH2DT493S4](https://apps.microsoft.com/detail/9NJH2DT493S4)
- **Website:** [jinsu-2005.github.io/LivelyDreams](https://jinsu-2005.github.io/LivelyDreams/)
- **Privacy · Terms · Support:** [Privacy Policy](https://jinsu-2005.github.io/LivelyDreams/privacy.html) · [Terms of Use](https://jinsu-2005.github.io/LivelyDreams/terms.html) · [Support & FAQ](https://jinsu-2005.github.io/LivelyDreams/support.html)
- **Author:** [Jinsu J](https://github.com/jinsu-2005)
- **Issues & Discussions:** [Issues](https://github.com/jinsu-2005/LivelyDreams/issues) · [Discussions](https://github.com/jinsu-2005/LivelyDreams/discussions)
- **License:** GNU GPL v3.0 ([`LICENSE`](LICENSE)) · [`CHANGELOG.md`](CHANGELOG.md)
