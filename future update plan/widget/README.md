# LivelyDreams — Future Update Plan: Desktop Widgets

This directory archives the desktop widget subsystem removed from active builds in **LivelyDreams v0.4.0** so it can be revived cleanly in a future release.

## Archived Contents
- `crates/widget-core/` — Native Direct2D + DirectWrite + `taffy` Flexbox software widget painter (`D2dWidgetPainter`, `WidgetDataSnapshot`).
- `engine/widgets.rs` — Win32 floating acrylic/mica desktop widget host (`WidgetManager`, edit HUD, drag-and-drop positioning, click-through, and isolated WebView2 widget windows).
- `studio/weather.rs` — WinHTTP Open-Meteo / IP geolocation weather fetcher used by `WeatherGlass`.
- `assets/03_widget_studio.png` — Original Widget Studio design mockup.

## Notes for Re-Integration
1. Add `"crates/widget-core"` back to root `Cargo.toml` workspace members and `taffy = "0.7"` to `[workspace.dependencies]`.
2. Restore `WidgetKind`, `GlassMaterial`, `WidgetTheme`, `WeatherInfo`, `WidgetInstance`, `LauncherItem`, and `widgets`/`widgets_visible` config fields in `crates/core/src/lib.rs`.
3. Restore `SetWidgetsVisible`, `UpdateWidget`, and `SetDesktopEditMode` commands in `crates/ipc/src/lib.rs`.
4. Re-wire `mod widgets;` in `crates/engine/src/main.rs`, `"Show Widgets"` in `crates/engine/src/tray.rs`, and `--widget` mode in `crates/web-helper/src/main.rs`.
5. Re-add the Widgets navigation item and inspector view in `crates/studio/ui/app.slint` and `crates/studio/src/main.rs`.
