# Changelog

All notable changes to **LivelyDreams** are documented in this file.

## [0.4.0] - 2026-12-25

### Critical Engine & GPU Optimizations
- **Zero-Copy DXVA Hardware Decode MPO Overlay:** Replaced the leaky `VideoProcessorBlt` + `vp_direct_in_views` surface cache (which pinned up to 24 DXVA surfaces and spiked Intel Iris Xe GPU usage to 63%–75%) with `IDXGIFactoryMedia::CreateDecodeSwapChainForCompositionSurfaceHandle` + DirectComposition MPO overlays (~0% 3D & VPE GPU for neutral video wallpapers), keeping a clean single-pass `ps_nv12` fallback when custom color grading is enabled.
- **Bounded Low-Latency Decoder & Pause Teardown:** Re-enabled `MF_LOW_LATENCY`, fixed non-bursty `Global FPS Limit` frame pacing, and added `freeze_to_swapchain()` so manual pause and sustained occlusion freeze a sharp desktop frame while releasing `IMFSourceReader` (~100 MB RAM & ~30 MF threads freed, 0% GPU).
- **WebView2 Power & Cleanup:** Added `ICoreWebView2_3::TrySuspend` on pause, low-power WebGL context defaults, CSS/JS suppression for stray in-page wallpaper settings overlays, and graceful Job Object shutdown.
- **Task Manager Grouping:** Applied `SetCurrentProcessExplicitAppUserModelID("LivelyDreams.App")` across Studio, Engine, WebHelper, and Setup alongside Job Object containment for clean Windows Task Manager grouping.

### Windows 11 Fluent UI, Themes Studio & Custom Tray Menu
- **Left-Sidebar Expandable Settings Tree:** Replaced top horizontal Settings tabs with a collapsible left-sidebar tree (*General*, *Performance*, *Playback*, *Displays & Storage*) and concise, zero-caption icon rows.
- **Themes Studio (`Themes` section below Settings):**
  - Added **True Windows 11 Dark** (neutral charcoal `#1C1C1C` / `#272727`) and **Clean Light** as default system themes.
  - Added **5 Curated Additional Themes**: *Midnight Blue*, *OLED Pitch Black*, *Nord Frost*, *Synthwave Glass*, and *Emerald Slate* — automatically hiding the top-right Light/Dark quick-switcher icon whenever an Additional Theme is active.
  - Added native Windows 11 `DWMWA_SYSTEMBACKDROP_TYPE` (*Mica*, *Acrylic Glass*, *Mica Alt*, *Solid*) + **Surface Opacity** slider (`70%–100%`) + 7 accent swatches.
  - Added **Custom App Icon Picker** with 6 colorful multi-resolution `.ico` packs (*Aurora*, *Ocean*, *Emerald*, *Sunset*, *Synthwave*, *Obsidian*) updating the window, taskbar, and system tray live.
- **Custom Fluent Windows 11 System Tray Menu:** Replaced the legacy Win32 `TrackPopupMenu` with a custom-painted rounded-corner Direct2D popup menu matching the active theme and accent, featuring live telemetry, vector icons, Pause/Resume, Clear Wallpaper, Profile switcher, Trim Memory, Open Studio, and Exit.
- **Anchored Popover Dropdowns & Card Context Menu:** Replaced center-screen modals with trigger-anchored popover dropdowns (edge-flipped, keyboard navigation `Up`/`Down`/`Enter`/`Esc`) and added a cursor-anchored right-click context menu on every wallpaper card.

### Workflow & Bug Fixes
- **Auto-Dismissing Toast Notifications:** Replaced persistent header status pills with non-blocking bottom-right toasts that auto-dismiss after ~3.6 seconds (pause on hover + manual dismiss `×`).
- **Fixed "Open File Location" Bug:** Replaced quoted `explorer.exe /select` calls (which fell back to Documents) with native Win32 `ILCreateFromPathW` + `SHOpenFolderAndSelectItems` to highlight the exact wallpaper file in Explorer.
- **Async Library Migration (Zero Freeze):** Refactored `Move Library...` / `Reset` onto a background thread with pre-flight disk space & write checks, automatic engine handle release, verified copy + rollback on error, and a top-of-window animated progress banner.
- **Native Live Library Watcher & Streamlined Import:** Added event-driven `ReadDirectoryChangesW` folder watching (`0%` idle CPU), iconified header/gallery controls with tooltips, removed the broken *Choose Folder / Collection* button, and added a validated **Import Web Wallpaper Folder** picker.
- **Reliable Card Action Icons & Smooth Hover Previews:** Fixed hover state handoff across card and action tray plus 160 ms debounced, generation-cancellable animated hover previews with immediate RAM release on leave.

### Web Wallpapers Standardization & Starter Pack
- **Dual Web Wallpaper Schema Support:** Added full parsing and live property dispatch for both **Lively Wallpaper** (`LivelyInfo.json`, `LivelyProperties.json`, `livelyPropertyListener`) and **Wallpaper Engine** (`project.json`, `general.properties`, `wallpaperPropertyListener.applyUserProperties`).
- **5 Bundled Original Wallpapers:** Added 5 lightweight, copyright-free (GPL-3.0 / CC0) interactive wallpapers in `assets/bundled-wallpapers/` (*Aurora Silk*, *Fluid Velvet*, *Minimal Glass Clock*, *Cyber Horizon*, *Midnight Rain*) with live-captured `thumb.png` + `preview.gif` previews.

### About, Licensing & Distribution
- **GNU GPL v3.0 & Complete About Page:** Added full `LICENSE` (GPL-3.0-only), clickable Author (**Jinsu J** → `https://github.com/jinsu-2005`), Repository, Report an Issue, Discussions, Project Website, License links, copyable diagnostics, and **Store-aware Updates** (`GetCurrentPackageFullName` redirects Microsoft Store installs to Store PDP and suppresses background auto-checks).
- **Professional Packaging & CI/CD:** Updated native `LivelyDreamsSetup.exe`, Inno Setup (`packaging/LivelyDreams.iss` with GPL-3.0 license screen + bundled wallpapers), MSIX Store packaging (`packaging/msix/` with 56 Store assets + bundled wallpapers), `scripts/build-release.ps1`, and `.github/workflows/release.yml`.
- **Widgets Archived:** Moved experimental desktop widgets cleanly into [`future update plan/widget/`](future%20update%20plan/widget/).

---

## [0.3.0] - Earlier Release
- Initial multi-process architecture (`LivelyDreams.exe`, `LivelyDreamsEngine.exe`, `LivelyDreamsWebHelper.exe`, `LivelyDreamsSetup.exe`) with Media Foundation video playback, WebView2 web wallpapers, and Slint Studio UI.
