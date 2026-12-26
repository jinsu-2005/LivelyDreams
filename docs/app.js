const CATALOG_URL = "https://jinsu-2005.github.io/LivelyDreams-Gallery/catalog.json";
const GALLERY_WEB = "https://jinsu-2005.github.io/LivelyDreams-Gallery/";

// Auto-update copyright year across all pages
const curYear = String(new Date().getFullYear());
document.querySelectorAll(".auto-year").forEach((el) => {
  el.textContent = curYear;
});

const FALLBACK_ITEMS = [
  { id: "aurora-silk", title: "Aurora Silk", category: "Interactive", thumb_url: "media/01-hero-desktop.jpg", preview_url: "" },
  { id: "neon-pulse-spectrum", title: "Neon Pulse Spectrum", category: "Audio Reactive", thumb_url: "media/03-interactive-webgl.jpg", preview_url: "" },
  { id: "cyber-horizon", title: "Cyber Horizon", category: "Shaders", thumb_url: "media/04-discover-gallery.jpg", preview_url: "" }
];

// Mobile nav drawer
const menuToggle = document.getElementById("menu-toggle");
const mobileDrawer = document.getElementById("mobile-drawer");
if (menuToggle && mobileDrawer) {
  menuToggle.addEventListener("click", () => {
    const open = mobileDrawer.hasAttribute("hidden");
    if (open) {
      mobileDrawer.removeAttribute("hidden");
      menuToggle.setAttribute("aria-expanded", "true");
    } else {
      mobileDrawer.setAttribute("hidden", "");
      menuToggle.setAttribute("aria-expanded", "false");
    }
  });
  mobileDrawer.querySelectorAll("a").forEach((a) => {
    a.addEventListener("click", () => {
      mobileDrawer.setAttribute("hidden", "");
      menuToggle.setAttribute("aria-expanded", "false");
    });
  });
}

// Hero video / still switcher + play/pause control
const heroVideo = document.getElementById("hero-video");
const heroImg = document.getElementById("hero-shot");
const playToggle = document.getElementById("hero-play-toggle");
const reducedMotion = window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches;

function syncHeroPlayIcon() {
  if (!playToggle || !heroVideo) return;
  const paused = heroVideo.paused;
  const pauseIcon = playToggle.querySelector(".icon-pause");
  const playIcon = playToggle.querySelector(".icon-play");
  if (pauseIcon) pauseIcon.hidden = paused;
  if (playIcon) playIcon.hidden = !paused;
  playToggle.setAttribute("aria-label", paused ? "Play demo video" : "Pause demo video");
}

if (heroVideo && reducedMotion) {
  heroVideo.pause();
  syncHeroPlayIcon();
}

if (playToggle && heroVideo) {
  playToggle.addEventListener("click", () => {
    if (heroVideo.paused) {
      heroVideo.play().catch(() => {});
    } else {
      heroVideo.pause();
    }
    syncHeroPlayIcon();
  });
  heroVideo.addEventListener("play", syncHeroPlayIcon);
  heroVideo.addEventListener("pause", syncHeroPlayIcon);
}

document.querySelectorAll(".stage-tab").forEach((btn) => {
  btn.addEventListener("click", () => {
    document.querySelectorAll(".stage-tab").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    const mode = btn.dataset.mode;
    if (mode === "still") {
      if (heroVideo) { heroVideo.pause(); heroVideo.hidden = true; }
      if (playToggle) playToggle.hidden = true;
      if (heroImg) heroImg.hidden = false;
    } else {
      if (heroImg) heroImg.hidden = true;
      if (heroVideo) {
        heroVideo.hidden = false;
        if (!reducedMotion) heroVideo.play().catch(() => {});
      }
      if (playToggle) playToggle.hidden = false;
      syncHeroPlayIcon();
    }
  });
});

// Auto-pause bento showcase videos when scrolled off-screen to keep page GPU near 0%
const autoVideos = document.querySelectorAll(".auto-video");
if ("IntersectionObserver" in window && autoVideos.length) {
  const vidIo = new IntersectionObserver(
    (entries) => {
      entries.forEach((e) => {
        const v = e.target;
        if (e.isIntersecting && !reducedMotion) {
          v.play().catch(() => {});
        } else {
          v.pause();
        }
      });
    },
    { threshold: 0.15 }
  );
  autoVideos.forEach((v) => vidIo.observe(v));
}

// Subtle scroll reveal
const revealEls = document.querySelectorAll(".reveal");
if ("IntersectionObserver" in window) {
  const io = new IntersectionObserver(
    (entries) => {
      entries.forEach((e) => {
        if (e.isIntersecting) {
          e.target.classList.add("in");
          io.unobserve(e.target);
        }
      });
    },
    { threshold: 0.1 }
  );
  revealEls.forEach((el) => io.observe(el));
} else {
  revealEls.forEach((el) => el.classList.add("in"));
}

// Live Discover Gallery feed
let allItems = [];
let activeFilter = "all";
const gridEl = document.getElementById("gallery-grid");

function matchesFilter(item, filter) {
  if (filter === "all") return true;
  const hay = `${item.category || ""} ${(item.tags || []).join(" ")} ${item.type || ""}`.toLowerCase();
  if (filter === "audio") return hay.includes("audio");
  if (filter === "interactive") return hay.includes("interactive") || hay.includes("mouse");
  if (filter === "shaders") return hay.includes("shader") || hay.includes("webgl") || hay.includes("clock");
  return true;
}

function renderGallery() {
  if (!gridEl) return;
  const filtered = allItems.filter((it) => matchesFilter(it, activeFilter)).slice(0, 9);
  if (filtered.length === 0) {
    gridEl.innerHTML = `<div class="dl-card" style="grid-column:1/-1;"><p>No wallpapers in this category yet. Browse all on <a class="text-link" href="${GALLERY_WEB}" target="_blank" rel="noopener">LivelyDreams Gallery</a>.</p></div>`;
    return;
  }
  gridEl.innerHTML = "";
  filtered.forEach((item) => {
    const card = document.createElement("a");
    card.className = "wp-card";
    card.href = GALLERY_WEB;
    card.target = "_blank";
    card.rel = "noopener";

    const thumb = item.thumb_url || item.thumbnail || "";
    const preview = item.preview_url || "";
    const tag = item.category || (item.tags && item.tags[0]) || "Web";
    const size = item.size_mb ? `${Number(item.size_mb).toFixed(1)} MB` : "Free";

    card.innerHTML = `
      <div class="wp-thumb">
        <img src="${thumb}" alt="${item.title || item.name || "Wallpaper"}" loading="lazy" />
        <span class="wp-badge">${tag}</span>
      </div>
      <div class="wp-info">
        <p class="wp-title">${item.title || item.name || "Wallpaper"}</p>
        <span class="wp-meta">${size}</span>
      </div>
    `;

    const imgEl = card.querySelector("img");
    if (preview && imgEl) {
      card.addEventListener("mouseenter", () => { imgEl.src = preview; });
      card.addEventListener("mouseleave", () => { imgEl.src = thumb; });
    }
    gridEl.appendChild(card);
  });
}

document.querySelectorAll("#discover-filters .chip").forEach((chip) => {
  chip.addEventListener("click", () => {
    document.querySelectorAll("#discover-filters .chip").forEach((c) => c.classList.remove("active"));
    chip.classList.add("active");
    activeFilter = chip.dataset.filter || "all";
    renderGallery();
  });
});

fetch(CATALOG_URL)
  .then((r) => (r.ok ? r.json() : Promise.reject(new Error("fetch failed"))))
  .then((data) => {
    const list = Array.isArray(data) ? data : (data.wallpapers || []);
    allItems = list.length ? list : FALLBACK_ITEMS;
    renderGallery();
  })
  .catch(() => {
    allItems = FALLBACK_ITEMS;
    renderGallery();
  });
