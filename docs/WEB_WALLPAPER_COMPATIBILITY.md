# Universal Web Wallpaper Compatibility & Packaging Report

This report documents the web wallpaper formats, ZIP layouts, configuration schemas, and JavaScript runtime bridges used across the Windows live wallpaper ecosystem — and explains how **LivelyDreams v1.0.0** achieves near-universal compatibility out of the box.

---

## 1. Ecosystem Compatibility Matrix

| Ecosystem | Manifest File | Customization Schema | JS Property Bridge | Audio Bridge | Pause Bridge | LivelyDreams Support |
|---|---|---|---|---|---|---|
| **Lively Wallpaper** | `LivelyInfo.json` | `LivelyProperties.json` | `livelyPropertyListener(k, v)` | `livelyAudioListener(arr)` | `livelyWallpaperPlaybackChanged(json)` | **Full Native** |
| **Wallpaper Engine (Web)** | `project.json` (`type: "web"`) | `project.json` → `general.properties` | `wallpaperPropertyListener.applyUserProperties(o)` | `wallpaperRegisterAudioListener(cb)` | `rAF` + CSS + Media + `TrySuspend` | **Full Native** |
| **DesktopHut WebGL** | `index.html` + `wallpaper.js` | `wallpaper.js` + `engine.js` auto-parsed | `wallpaperPropertyListener` + DOM sync | `window.dh.onAudio(cb)` | `rAF` + `TrySuspend` | **Full Native** |
| **Sucrose Wallpaper Engine** | `SucroseInfo.json` | `SucroseProperties.json` (`PropertyList`) | `SucrosePropertyListener(k, v)` | `SucroseAudioData(arr)` | `rAF` + `TrySuspend` | **Full Native (v1.0.0)** |
| **Generic HTML5 / WebGL / Canvas** | None required (`index.html`) | Optional | Pure HTML/CSS/JS | Optional | `rAF` + CSS + Media + `TrySuspend` | **Full Native** |
| **Wallpaper Engine (`scene.pkg`)** | `project.json` (`type: "scene"`) | Proprietary binary shaders | Proprietary C++ engine | — | — | Not web HTML (extractable video/assets only) |

---

## 2. Standard ZIP Package Structure

Almost every community web wallpaper ZIP follows one of two clean folder layouts. LivelyDreams safely unzips both (with zip-slip path traversal validation and automatic single-wrapper-folder unwrapping):

```text
my-wallpaper.zip
├── index.html              # Required web entry point (or declared in manifest)
├── LivelyInfo.json         # Optional metadata (or project.json / SucroseInfo.json)
├── LivelyProperties.json   # Optional settings UI (or project.json / SucroseProperties.json)
├── thumb.png               # Optional 16:9 thumbnail (auto-captured live if missing)
├── preview.gif             # Optional animated hover preview (auto-captured live if missing)
├── style.css
├── script.js
└── assets/                 # Local textures, shaders, fonts, audio, video
```

### Why Some Imported ZIPs Break in Other Apps (and How LivelyDreams Handles Them)
1. **Nested root folder:** GitHub downloads and creator ZIPs often wrap everything inside `repo-main/`. LivelyDreams automatically detects and promotes single wrapper folders cleanly.
2. **Relaxed JSON syntax:** Community `LivelyProperties.json` files frequently include UTF-8 BOMs, `//` line comments, or trailing commas. `studio_core::library::sanitize_relaxed_json` cleans them before parsing.
3. **Stale or fake preview images:** When a ZIP ships without a thumbnail (or with a broken preview), LivelyDreams launches its headless WebView2 renderer (`--capture-preview`) to capture real live frames directly from the wallpaper.
4. **In-page floating gear/settings overlays:** Many DesktopHut and demo WebGL wallpapers ship a clickable settings gear in the corner. LivelyDreams injects desktop-only CSS suppression so your desktop stays clean while routing controls into the native Customize modal.
5. **External CDN dependencies:** For the [LivelyDreams Discover Gallery](https://github.com/jinsu-2005/LivelyDreams-Gallery), community packs are encouraged to bundle all scripts locally so wallpapers work 100% offline with zero tracking.

---

## 3. Configuration File Schemas

### A. Lively Wallpaper (`LivelyInfo.json` + `LivelyProperties.json`)
```json
// LivelyInfo.json
{
  "AppVersion": "1.0.0",
  "Title": "Aurora Silk",
  "Thumbnail": "thumb.png",
  "Preview": "preview.gif",
  "Desc": "Smooth interactive WebGL aurora ribbons",
  "Author": "Creator Name",
  "License": "MIT",
  "Type": 1,
  "FileName": "index.html",
  "Arguments": "--audio"
}
```
```json
// LivelyProperties.json
{
  "speed": { "type": "slider", "text": "Flow Speed", "min": 0.2, "max": 3.0, "step": 0.1, "value": 1.0 },
  "accent": { "type": "color", "text": "Primary Glow", "value": "#34D399" },
  "showStars": { "type": "checkbox", "text": "Starfield", "value": true },
  "preset": { "type": "dropdown", "text": "Palette", "value": 0, "items": ["Emerald", "Arctic", "Sunset"] }
}
```

### B. Wallpaper Engine Web (`project.json`)
```json
{
  "title": "Cyber Grid",
  "description": "Audio-reactive retro grid",
  "file": "index.html",
  "preview": "preview.jpg",
  "type": "web",
  "general": {
    "supportsaudioprocessing": true,
    "properties": {
      "schemecolor": { "order": 0, "text": "Accent", "type": "color", "value": "0.20 0.83 0.60" },
      "speed": { "order": 1, "text": "Speed", "type": "slider", "min": 0.1, "max": 4.0, "value": 1.0 },
      "glow": { "order": 2, "text": "Bloom", "type": "bool", "value": true }
    }
  }
}
```
*Note:* Wallpaper Engine represents colors as normalized `"R G B"` floats (`0.0`–`1.0`). LivelyDreams automatically converts hex (`#RRGGBB`) ↔ normalized RGB floats in both directions.

### C. Sucrose Wallpaper Engine (`SucroseInfo.json` + `SucroseProperties.json`)
```json
// SucroseInfo.json
{
  "Title": "Neon Grid",
  "Description": "Interactive shader scene",
  "Author": "Creator Name",
  "Type": "Web",
  "Source": "index.html",
  "Thumbnail": "thumb.png",
  "Preview": "preview.gif"
}
```
```json
// SucroseProperties.json
{
  "PropertyList": {
    "speed": { "type": "slider", "text": "Speed", "min": 1, "max": 10, "step": 1, "value": 4 },
    "accent": { "type": "color", "text": "Accent", "value": "#34D399" }
  }
}
```

### D. DesktopHut WebGL (`wallpaper.js` + `engine.js`)
DesktopHut web packs embed shader parameters inside JavaScript control descriptors (`wallpaper.js` + optional `engine.js` lens/clock/quality toggles) and subscribe to audio via `window.dh.onAudio(cb)`. LivelyDreams automatically parses these controls without needing a separate JSON file and provides `window.dh.onAudio`.

---

## 4. How Creators Can Build One Universal Wallpaper ZIP

To make a single web wallpaper ZIP work seamlessly across **LivelyDreams**, **Lively Wallpaper**, **Wallpaper Engine**, and **Sucrose**:

1. Keep `index.html` at the root with relative paths (`./app.js`, `./bg.webp`) and zero external CDN links.
2. Ship `LivelyInfo.json` + `LivelyProperties.json` (and optionally `project.json` for Steam Workshop).
3. Feature-detect the host runtime hooks once in your script:

```js
function applySetting(key, val) { /* update uniforms / DOM */ }

// Lively & LivelyDreams
window.livelyPropertyListener = (k, v) => applySetting(k, v);

// Sucrose & LivelyDreams
window.SucrosePropertyListener = (k, v) => applySetting(k, v);

// Wallpaper Engine & LivelyDreams
window.wallpaperPropertyListener = {
  applyUserProperties(props) {
    for (const [k, obj] of Object.entries(props)) applySetting(k, obj.value);
  }
};

// Audio-reactive (64-band stereo FFT from WASAPI loopback in LivelyDreams)
function onAudio(bands) { /* bands: Float32Array[128] in [0..1] */ }
window.livelyAudioListener = onAudio;
window.SucroseAudioData = onAudio;
if (window.wallpaperRegisterAudioListener) window.wallpaperRegisterAudioListener(onAudio);

// Optional pause callback (LivelyDreams also throttles rAF, CSS, media, and calls WebView2 TrySuspend)
window.livelyWallpaperPlaybackChanged = (raw) => {
  const { IsPaused } = typeof raw === "string" ? JSON.parse(raw) : raw;
  // pause custom WebAudio / intervals if any
};
```

4. Submit your original or CC0/MIT wallpaper to the companion [LivelyDreams-Gallery](https://github.com/jinsu-2005/LivelyDreams-Gallery) repository to publish it directly inside LivelyDreams' **Discover** tab.
