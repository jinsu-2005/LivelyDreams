const CATALOG_URL = "https://jinsu-2005.github.io/LivelyDreams-Gallery/catalog.json";
const GALLERY_REPO = "https://github.com/jinsu-2005/LivelyDreams-Gallery";

const FALLBACK_ITEMS = [
  { id: "aurora-silk", title: "Aurora Silk", category: "Interactive", thumb_url: "screenshots/hero-dark.png", preview_url: "" },
  { id: "neon-pulse-spectrum", title: "Neon Pulse Spectrum", category: "Audio Reactive", thumb_url: "screenshots/discover.png", preview_url: "" },
  { id: "cyber-horizon", title: "Cyber Horizon", category: "Shaders", thumb_url: "screenshots/collapsed-rail.png", preview_url: "" }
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

// Hero preview switcher
const heroImg = document.getElementById("hero-shot");
document.querySelectorAll(".stage-tab").forEach((btn) => {
  btn.addEventListener("click", () => {
    document.querySelectorAll(".stage-tab").forEach((b) => b.classList.remove("active"));
    btn.classList.add("active");
    if (heroImg) {
      heroImg.src = btn.dataset.src;
      heroImg.alt = btn.dataset.alt || "LivelyDreams preview";
    }
  });
});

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
    gridEl.innerHTML = `<div class="dl-card" style="grid-column:1/-1;"><p>No wallpapers in this category yet. Browse all on <a class="text-link" href="${GALLERY_REPO}" target="_blank" rel="noopener">LivelyDreams-Gallery</a>.</p></div>`;
    return;
  }
  gridEl.innerHTML = "";
  filtered.forEach((item) => {
    const card = document.createElement("a");
    card.className = "wp-card";
    card.href = GALLERY_REPO;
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
