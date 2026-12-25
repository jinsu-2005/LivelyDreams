# LivelyDreams — DESIGN.md (v0.4.0)

> **Brand Name:** `LivelyDreams` · **Tagline:** `Native Windows 11 Live Wallpaper Studio`

## Visual & Interaction Principles
**Windows 11 Fluent Precision & Quiet Power** — an ultra-lightweight, open-source native Windows 11/10 live wallpaper engine built in Rust.
- **Native Titlebar Discipline:** Theme-matched Windows 11 DWM title bar (`DWMWA_CAPTION_COLOR`, `DWMWA_TEXT_COLOR`, `DWMWA_BORDER_COLOR`) paired with the unified multi-resolution LivelyDreams `.ico` (`WM_SETICON` small + large).
- **Anchored Popovers, Never Center-Screen Dropdown Modals:** Every dropdown opens directly beneath its trigger button (or flips upward near the bottom viewport edge), matching trigger width, with transparent click-outside dismissal and keyboard navigation (`Up`/`Down`/`Enter`/`Esc`).
- **Reliable Card Actions & Context Menus:** Wallpaper card hover overlays keep hover active across the action tray so icons never flicker or unmount; every card also supports a cursor-anchored right-click context menu.

## Color System (Windows 11 Slate / Mica Hierarchy)

### Dark Theme
- **Canvas Background:** `#0C101A`
- **Sidebar / Rail Surface:** `#111624`
- **Card / Panel Surface:** `#161D2E`
- **Elevated / Hover Surface:** `#1E273C` / `#26324B`
- **Popover / Context Menu:** `#192235`
- **Hairline Borders:** `#FFFFFF12` (subtle `#FFFFFF0A`, strong `#FFFFFF24`)
- **Primary Text:** `#F1F5F9` · **Secondary:** `#94A3B8` · **Muted:** `#64748B`

### Light Theme
- **Canvas Background:** `#F3F5F9`
- **Sidebar / Rail Surface:** `#EAEFF6`
- **Card / Panel Surface:** `#FFFFFF`
- **Elevated / Hover Surface:** `#F7F9FC` / `#E7EDF6`
- **Hairline Borders:** `#0F172A14` (subtle `#0F172A0C`, strong `#0F172A24`)
- **Primary Text:** `#0F172A` · **Secondary:** `#475569` · **Muted:** `#64748B`

### Accent Palette (6 Curated Swatches)
Selected Accent Color drives active sidebar pills, active tabs, toggles, sliders, focus rings, primary buttons, and active wallpaper borders:
- Glacier Cyan `#38BDF8`, Emerald `#34D399`, Indigo `#818CF8`, Violet `#A78BFA`, Amber `#FBBF24`, Rose `#FB7185` (automatically darkened for WCAG AA contrast on Light surfaces).

## Core Views
1. **Wallpapers:** Filterable 16:9 gallery (`All`, `Favorites`, `Video`, `Web`, `Interactive`), debounced continuous hover previews, persistent hover action bar, cursor-anchored right-click context menu, drag-and-drop import, and per-wallpaper Customize drawer.
2. **Settings:** 4 segmented tabs (`General`, `Performance`, `Wallpaper`, `Display & Storage`) with grouped cards, helper descriptions, trigger-anchored dropdowns, and Live Resource Monitor.
3. **About:** App identity, install & library paths, GitHub Releases updater, and Runtime Diagnostics export.

> **Archived Feature:** Desktop Widgets design & implementation are preserved under [`future update plan/widget/`](../future%20update%20plan/widget/).
