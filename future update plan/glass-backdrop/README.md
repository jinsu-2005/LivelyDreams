# Glass Backdrop & Surface Opacity (Deferred Feature Archive)

## Status
Deferred from active UI in `LivelyDreams v0.4.1` so that the Studio ships with crisp, consistent solid Windows 11 Fluent palettes across every renderer (`winit-software` 0% GPU default and hardware).

## Why It Was Deferred
- `LivelyDreams` defaults to Slint's `winit-software` renderer (`SLINT_BACKEND=winit-software`) to guarantee **0% GPU idle usage** and ~45 MB lower RAM than OpenGL/Skia.
- Under `winit-software`, the window's client framebuffer is presented opaque to DWM, which occludes `DWMWA_SYSTEMBACKDROP_TYPE` (Mica / Acrylic / Tabbed / Mica Alt) even when Slint surface colors use `with-alpha(...)` unless the underlying `Window` surface is rendered as true premultiplied-alpha per-pixel transparency (via `UpdateLayeredWindow` / DirectComposition + DXGI swapchain with `DXGI_ALPHA_MODE_PREMULTIPLIED` or Slint FemtoVG/Skia WGL transparent buffer).

## Preserved Win32 DWM Snippet
When a future version migrates Studio rendering to a lightweight transparent DXGI/FemtoVG surface (with verified 0% idle GPU redraws), restore these calls inside `apply_win11_window_chrome` in `crates/studio/src/main.rs`:

```rust
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWINDOWATTRIBUTE,
    DWMWA_SYSTEMBACKDROP_TYPE,
};
use windows::Win32::UI::Controls::MARGINS;

// DWM_SYSTEMBACKDROP_TYPE values:
// 1 = DWMSBT_NONE (Solid)
// 2 = DWMSBT_MAINWINDOW (Mica)
// 3 = DWMSBT_TRANSIENTWINDOW (Acrylic)
// 4 = DWMSBT_TABBEDWINDOW (Mica Alt / Tabbed)
let backdrop_val: i32 = match mode {
    WindowBackdropMode::Mica => 2,
    WindowBackdropMode::Acrylic => 3,
    WindowBackdropMode::Tabbed => 4,
    WindowBackdropMode::Solid => 1,
};
let _ = DwmSetWindowAttribute(
    hwnd,
    DWMWA_SYSTEMBACKDROP_TYPE,
    &backdrop_val as *const i32 as *const c_void,
    4,
);
if mode != WindowBackdropMode::Solid {
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
}
```

## Preserved Slint Alpha Formula
Previously in `crates/studio/ui/app.slint`:
- `in-out property <float> surface-alpha: 0.92;`
- `bg-rail: base.with-alpha(clamp(surface-alpha + 0.04, 0.76, 1.0))`
- `bg-surface: base.with-alpha(clamp(surface-alpha, 0.72, 1.0))`
- `bg-elevated: base.with-alpha(clamp(surface-alpha + 0.03, 0.78, 1.0))`
- Window background must be `transparent` when `backdrop_mode != Solid` for DWM Mica/Acrylic to show through.

## Restoration Checklist
1. Ensure the Slint window backend supports true client-area alpha with zero continuous redraws.
2. Restore `backdrop-mode-index` and `surface-opacity-pct` controls in Themes Studio.
3. Verify on Windows 11 24H2+/26H2 that Mica, Acrylic, Tabbed, and Solid visibly differ against both bright and dark wallpapers while remaining at ~0% idle GPU.
4. Confirm text contrast stays >= 4.5:1 across all built-in and installed JSON themes at 70% opacity.
