# Changelog

All notable changes to **LivelyDreams** are documented in this file.

## [0.4.0] - 2026-12-25

### Removed & Archived
- **Widgets Archived for Future Release:** Moved all desktop widget source code (`widget-core` crate, `engine/widgets.rs`, `studio/weather.rs`, and design assets) into [`future update plan/widget/`](future%20update%20plan/widget/). Removed the Widgets sidebar tab, badge counter, system tray "Show Widgets" action, engine loop hooks, IPC messages, startup logic, settings state, and the `taffy` dependency.

### Added
- **Cursor-Anchored Wallpaper Context Menu:** Right-clicking any wallpaper card opens an edge-clamped context menu with:
  - Apply to Display (with active monitor selection)
  - Customize / Properties
  - Pause / Resume Hover Preview
  - Add / Remove Favorite
  - Open File Location
  - Delete from Library
- **Anchored Popover Dropdowns:** Replaced center-screen modal pickers in Settings and Wallpaper Customize with trigger-anchored popovers positioned directly below (or flipped above near the bottom edge) the clicked dropdown button, matching trigger width, with click-outside-to-dismiss and full keyboard navigation (`Up` / `Down` / `Enter` / `Space` / `Esc`).
- **Installer & Microsoft Store (MSIX) Packaging:**
  - Added Inno Setup script (`packaging/LivelyDreams.iss`) alongside the native Direct2D `LivelyDreamsSetup.exe`.
  - Added Microsoft Store MSIX packaging manifest (`packaging/msix/AppxManifest.xml`), all 56 required Store logo/tile PNG scales (`packaging/msix/Assets/`), and automated `packaging/msix/build-msix.ps1`.
  - Added release automation script (`scripts/build-release.ps1`) and GitHub Actions workflow (`.github/workflows/release.yml`) for automatic release builds, tests, SHA-256 checksums, and artifact publishing on `v*` tags.

### Fixed
- **Disappearing / Unclickable Wallpaper Card Icons:** Fixed hover state handoff between the card surface and top-right action overlay (`actions-tray`) so action icons stay stably visible and clickable without flickering or unmounting when moving the cursor over buttons.
- **Smooth Hover Preview Playback:** Rewrote hover preview extraction and playback with a 160 ms hover debounce, generation-based mid-decode cancellation, continuous ~2.8 s 10 FPS Media Foundation video clip extraction (`LDA4` cache format), authentic GIF frame delay timings, and immediate frame/memory release on mouse leave or filter/search change.
- **Unified Multi-Resolution App Icon:** Embedded and applied the multi-resolution LivelyDreams icon (16×16 through 256×256) consistently across `LivelyDreams.exe`, `LivelyDreamsEngine.exe`, `LivelyDreamsWebHelper.exe`, `LivelyDreamsSetup.exe`, window title bars (`WM_SETICON`), taskbar, and system tray.

### Performance & GPU Optimizations
- **Direct DXVA Hardware Video Bypass:** Switched DXGI swapchain to opaque `DXGI_SWAP_EFFECT_FLIP_DISCARD` (`DXGI_ALPHA_MODE_IGNORE`), cached `ID3D11VideoProcessorInputView`s, removed `MF_LOW_LATENCY`, and added a fixed-function `VideoProcessorBlt` direct-to-backbuffer fast path when color grading is neutral — cutting video wallpaper GPU load dramatically without spinning the 3D shader engine.
- **Accurate FPS Throttling:** Video frame stepping now respects `Global FPS Limit` at true 1.0× playback speed without presenting duplicate frames or blocking on VSync.
- **Smart Auto-Pause by Default:** Updated default suspension policy to pause automatically when any maximized or fullscreen app (including maximized LivelyDreams Studio) covers the desktop, releasing GPU memory (`trim_gpu`) and trimming process working sets immediately.
- **WebView2 Suspension & Power Tuning:** Added real `ICoreWebView2_3::TrySuspend` on pause, CSS/WebGL pause freezes, low-power WebGL context defaults (`powerPreference: "low-power", antialias: false`), leaner Chromium flags, and graceful WebView2 shutdown before Job Object termination to prevent zombie processes or VRAM leaks.
- **Zero-Idle-Redraw Studio UI:** Eliminated continuous 120 ms polling loops in favor of event-driven `slint::invoke_from_event_loop` updates, diff-cached 2 s telemetry refreshes, and minimized-window skip (~0% GPU when idle).

### Changed
- **Windows 11 Fluent UI Overhaul:** Refined Dark and Light Slate/Mica surface hierarchy, subtle 1 px borders, consistent radii, grouped Settings cards with helper descriptions, full Accent Color propagation (6 curated swatches), polished sidebar telemetry card, and theme-matched Win11 title bar chrome (`DWMWA_CAPTION_COLOR`, `DWMWA_TEXT_COLOR`, `DWMWA_BORDER_COLOR`).

---

## [0.3.0] - Earlier Release
- Initial multi-process architecture (`LivelyDreams.exe`, `LivelyDreamsEngine.exe`, `LivelyDreamsWebHelper.exe`, `LivelyDreamsSetup.exe`) with Media Foundation video playback, WebView2 web wallpapers, and Slint Studio UI.
