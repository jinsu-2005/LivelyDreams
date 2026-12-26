# LivelyDreams — Microsoft Store Submission Media Pack

All screenshots in this folder are exact **1920×1080 (16:9)** PNGs ready for **Microsoft Partner Center → Store listings → Screenshots (Desktop)**.

| Order | File | Suggested Store Caption |
| :---: | :--- | :--- |
| 1 | `01-desktop-hero-yor-forger.png` | Live interactive WebGL wallpaper running behind LivelyDreams at 11.8 MB RAM and 0.0% GPU |
| 2 | `02-video-library-4k-earth.png` | Hardware-accelerated 4K DXVA video wallpapers with instant switching |
| 3 | `03-video-library-4k-scenic.png` | Bring your own MP4, WebM, MKV, MOV, or GIF live wallpapers |
| 4 | `04-interactive-webgl-spiderman.png` | Interactive HTML5 & WebGL desktop scenes with live clock & audio reactivity |
| 5 | `05-discover-live-gallery.png` | Built-in Discover Gallery with live hover previews and one-click apply |
| 6 | `06-smart-auto-pause-power.png` | Zero-waste automatic pause for fullscreen games, maximized apps, and battery power |
| 7 | `07-full-desktop-zero-studio-ram.png` | Close Studio to 0 MB RAM while the native background engine keeps your desktop alive |
| 8 | `08-native-fps-video-tuning.png` | Per-wallpaper native FPS lock, playback speed (0.5x–8x), and live color tuning |
| 9 | `09-import-your-own-video.png` | One-click lossless video import straight onto your Windows 11 desktop |

## Store Required URLs (Live on GitHub Pages)
- **Website:** `https://jinsu-2005.github.io/LivelyDreams/`
- **Privacy Policy URL:** `https://jinsu-2005.github.io/LivelyDreams/privacy.html`
- **Terms of Use URL:** `https://jinsu-2005.github.io/LivelyDreams/terms.html`
- **Support URL:** `https://jinsu-2005.github.io/LivelyDreams/support.html`
- **Community Gallery:** `https://jinsu-2005.github.io/LivelyDreams-Gallery/`

## Promotional Video
- `store-trailer-1080p.mp4` — 17.5-second 1080p 30 FPS H.264 showcase reel (muted, smooth crossfades) ready for Microsoft Store trailer upload or social launch posts.

## MSIX Package Build Command
```powershell
.\packaging\msix\build-msix.ps1 `
  -Version "1.0.1.0" `
  -IdentityName "<YourPartnerCenterIdentityName>" `
  -Publisher "<YourPartnerCenterPublisherCN>" `
  -PublisherDisplayName "Jinsu J"
```
