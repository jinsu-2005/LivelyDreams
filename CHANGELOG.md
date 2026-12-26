# Changelog

All notable changes to **LivelyDreams** are documented here.

## [1.0.1] - 2026-12-26

### Engine & Seamless Transitions
- **Zero-Flash Wallpaper Switching:** Added a persistent 0-VRAM opaque dark backdrop curtain (`#0B0D12`) between the active live renderer and Explorer's `WorkerW` layer, set dark WebView2 `DefaultBackgroundColor`, and opened incoming Media Foundation video players before clearing the previous texture—eliminating the Windows 11 static desktop wallpaper flash when switching wallpapers.

### Library, Huge Movies & UX Polish
- **Zero-Clone Huge Video / Movie Mode:** Videos over 250 MB or 5 minutes automatically default to **Link Original (0 MB cloned)** with a pre-flight free disk-space check, chunked copy progress when copying manually, safe metadata-only removal (never deletes external movies), and a single-pass keyframe-snapped preview GIF pipeline with a 6-second time budget and Windows Shell thumbnail fallback.
- **External Sources in Discover:** Added an understated *Discover → External Sources* tab with a 3-step Download → Import → Apply workflow and direct links to popular live wallpaper websites, plus clickable live links to **LivelyDreams Gallery**.
- **Streamlined About, Monthly Updates & Crisp `ⓘ` Icon:** Added a pixel-crisp Windows 11 Fluent `ⓘ` About icon, removed raw changelog text and System Diagnostics clutter from About, and enabled silent 30-day GitHub update checks on standalone builds (Microsoft Store builds stay Store-managed).
- **Playlist Empty-State & Storage Cleanup:** Removed the redundant `+ Link Watch Folder` UI (while keeping silent auto-sync on the Managed Library), defaulted Auto-Cycling Playlist to OFF, displayed an inline empty-playlist message when a source has 0 items, and hid `Next Wallpaper` everywhere unless enabled with 1+ wallpapers.

---

## [1.0.0] - 2026-12-26

First stable **v1.0.0** open-source release (GPL-3.0) with Microsoft Store (MSIX) readiness, live Discover Gallery integration, and full UI/engine polish.

### Engine, Performance & Power
- **Fixed Desktop Occlusion & File Explorer Pause:** Removed `explorer.exe` from the overlay ignore list so maximized File Explorer (`CabinetWClass`) windows pause the engine to `0% GPU`, added `DWMWA_EXTENDED_FRAME_BOUNDS` checks, and implemented a zero-allocation 16×10 union occlusion bitmask that pauses whenever two or more snapped/tiled windows cover ≥ 95% of the desktop.
- **Zero-Copy DXVA Hardware Decode + Legacy Laptop Support:** Uses DXVA NV12/P010 hardware decode (`IDXGIDecodeSwapChain` MPO overlay + DirectComposition) and supports Direct3D feature levels `11_1` down to `10_0` so older laptops stay hardware-accelerated.
- **Native Video FPS Detection & `Native` FPS Cap:** Probes actual video resolution and frame rate via Windows Media Foundation, displays exact FPS in Customize, and adds `Native (Original FPS)` alongside `15 / 24 / 30 / 60 FPS` caps (with automatic 15 FPS battery throttling).
- **Accurate Engine Status Indication:** Separated manual pause (`Paused`), automatic suspension (`Auto-Paused` with reason), `Idle`, and `Engine Active`, and fixed status polling when Resource Stats are hidden.
- **Display-Off / Sleep & 4K High-Speed Safety:** Suspends cleanly on monitor off, sleep, and session lock; bounds 4K fast-forward decode budgets and flushes DXVA pools on loop.
- **Start with Windows On by Default:** Enabled by default across first-run Studio, silent & GUI `LivelyDreamsSetup.exe`, Inno Setup, and Microsoft Store MSIX `StartupTask`.

### Interface, Navigation & Single-Instance
- **Collapsible Hamburger Icon Rail:** Removed duplicate top-left branding and added a `☰` toggle that smoothly condenses the sidebar (`220px` ↔ `60px`) with centered icons, inline Settings sub-icons, right-aligned hover tooltips, and bottom-pinned Engine Status + About.
- **Single-Instance Window Enforcement:** Re-launching LivelyDreams or clicking the tray restores and focuses the existing Studio window instead of spawning duplicates.
- **Theme-Synced Controls & Slim Scrollbars:** Replaced stock `std-widgets` with custom `ThemedTextInput` and `FluentScrollArea`, compact 4-column Themes Studio, 6 custom app icons, and a custom Direct2D Fluent tray menu with consistent `Set Wallpaper` / `Remove Wallpaper` states.
- **Clean Import & Per-Wallpaper Customize:** Dynamic-height Import modal with concise `Choose File(s)` vs `Import Folder` help, drag-and-drop, native 1080p H.264 video optimizer, and live Explorer file highlight (`SHOpenFolderAndSelectItems`).

### Universal Web Wallpapers & Discover Gallery
- **4-Ecosystem Web Compatibility:** Supports **Lively Wallpaper** (`LivelyInfo.json`, `LivelyProperties.json`, `livelyPropertyListener`, `livelyAudioListener`, `livelyWallpaperPlaybackChanged`), **Wallpaper Engine Web** (`project.json`, `wallpaperPropertyListener`, `wallpaperRegisterAudioListener`), **DesktopHut** (`wallpaper.js`/`engine.js`, `window.dh.onAudio`), and **Sucrose** (`SucroseInfo.json`, `SucroseProperties.json`, `SucrosePropertyListener`, `SucroseAudioData`), backed by a real 64-band stereo WASAPI loopback audio bridge.
- **Live Discover Gallery:** Connected to [`jinsu-2005/LivelyDreams-Gallery`](https://github.com/jinsu-2005/LivelyDreams-Gallery) with HTTP ETag caching, animated `preview.gif` hover previews, SHA-256 verification, and 1-click theme & wallpaper installs.

---

## [0.4.0] - 2026-12-25
- Zero-copy DXVA MPO overlays, Windows 11 Themes Studio, custom Fluent Direct2D tray menu, async library migration, live `ReadDirectoryChangesW` watcher, and 5 bundled interactive starter wallpapers.

## [0.3.0] - Earlier Release
- Initial Rust multi-process architecture (`LivelyDreams.exe`, `LivelyDreamsEngine.exe`, `LivelyDreamsWebHelper.exe`, `LivelyDreamsSetup.exe`).
