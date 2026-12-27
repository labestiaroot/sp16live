/* SP16:LIVE v3 — Zero-Dependency Interactive Website Controller */
(function () {
  "use strict";

  /* ---------- Mobile Navigation Toggle ---------- */
  const navToggle = document.querySelector("[data-nav-toggle]");
  const navLinks = document.querySelector("[data-nav-links]");
  if (navToggle && navLinks) {
    navToggle.addEventListener("click", function () {
      const open = navLinks.classList.toggle("open");
      navToggle.setAttribute("aria-expanded", open ? "true" : "false");
    });
  }

  /* ---------- Copy-to-Clipboard Buttons ---------- */
  document.querySelectorAll("[data-copy-target]").forEach(function (btn) {
    btn.addEventListener("click", function () {
      const targetId = btn.getAttribute("data-copy-target");
      const codeEl = targetId ? document.getElementById(targetId) : null;
      if (!codeEl) return;
      const text = codeEl.textContent || "";
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(function () {
          const orig = btn.textContent;
          btn.textContent = "Copied";
          window.setTimeout(function () {
            btn.textContent = orig;
          }, 1600);
        });
      }
    });
  });

  /* ---------- Generic Tab Groups ---------- */
  document.querySelectorAll("[data-tab-group]").forEach(function (group) {
    const buttons = group.querySelectorAll("[data-tab]");
    const panels = group.querySelectorAll("[data-tab-panel]");
    buttons.forEach(function (btn) {
      btn.addEventListener("click", function () {
        const key = btn.getAttribute("data-tab");
        buttons.forEach(function (b) {
          const active = b === btn;
          b.classList.toggle("active", active);
          b.setAttribute("aria-selected", active ? "true" : "false");
        });
        panels.forEach(function (p) {
          p.classList.toggle("active", p.getAttribute("data-tab-panel") === key);
        });
      });
    });
  });

  /* ---------- Screen Showcase Gallery (index.html) ---------- */
  const galleryRoot = document.querySelector("[data-gallery]");
  if (galleryRoot) {
    const stage = galleryRoot.querySelector("[data-lcd-stage]");
    const stageImg = galleryRoot.querySelector("[data-lcd-img]");
    const fbTitle = galleryRoot.querySelector("[data-fb-title]");
    const fbFile = galleryRoot.querySelector("[data-fb-file]");
    const infoWf = galleryRoot.querySelector("[data-info-wf]");
    const infoTitle = galleryRoot.querySelector("[data-info-title]");
    const infoDesc = galleryRoot.querySelector("[data-info-desc]");
    const infoFile = galleryRoot.querySelector("[data-info-file]");
    const encCells = galleryRoot.querySelectorAll("[data-enc-idx]");
    const filterBtns = galleryRoot.querySelectorAll("[data-filter]");
    const thumbCards = Array.from(galleryRoot.querySelectorAll("[data-screen-card]"));
    const prevBtn = galleryRoot.querySelector("[data-gallery-prev]");
    const nextBtn = galleryRoot.querySelector("[data-gallery-next]");
    const zoomBtn = galleryRoot.querySelector("[data-gallery-zoom]");

    const lightbox = document.getElementById("screen-lightbox");
    const lightboxImg = document.getElementById("lightbox-img");
    const lightboxCaption = document.getElementById("lightbox-caption");
    const lightboxClose = document.getElementById("lightbox-close");

    let activeIndex = 0;

    function wireThumbFallback(card) {
      const preview = card.querySelector(".thumb-preview");
      const img = preview ? preview.querySelector("img") : null;
      if (!preview || !img) return;
      img.addEventListener("error", function () {
        preview.classList.add("is-fallback");
      });
      if (img.complete && img.naturalWidth === 0) {
        preview.classList.add("is-fallback");
      }
    }

    thumbCards.forEach(wireThumbFallback);

    if (stageImg && stage) {
      stageImg.addEventListener("load", function () {
        stage.classList.remove("is-fallback");
      });
      stageImg.addEventListener("error", function () {
        stage.classList.add("is-fallback");
      });
    }

    function selectCard(idx) {
      if (thumbCards.length === 0) return;
      activeIndex = ((idx % thumbCards.length) + thumbCards.length) % thumbCards.length;
      const card = thumbCards[activeIndex];
      const src = card.getAttribute("data-src") || "";
      const title = card.getAttribute("data-title") || "";
      const wf = card.getAttribute("data-wf") || "";
      const desc = card.getAttribute("data-desc") || "";
      const knobs = (card.getAttribute("data-knobs") || "K1|K2|K3|K4|K5|K6").split("|");

      thumbCards.forEach(function (c, i) {
        c.classList.toggle("active", i === activeIndex);
        c.setAttribute("aria-pressed", i === activeIndex ? "true" : "false");
      });

      if (stage && stageImg) {
        stage.classList.remove("is-fallback");
        stageImg.alt = title + " (800x480 native SP16:LIVE render)";
        stageImg.src = src;
      }
      if (fbTitle) fbTitle.textContent = title;
      if (fbFile) fbFile.textContent = src;
      if (infoWf) infoWf.textContent = wf;
      if (infoTitle) infoTitle.textContent = title;
      if (infoDesc) infoDesc.textContent = desc;
      if (infoFile) infoFile.textContent = src;

      encCells.forEach(function (cell, i) {
        const span = cell.querySelector("span");
        if (span) span.textContent = knobs[i] || "--";
      });
    }

    function visibleIndices() {
      const list = [];
      thumbCards.forEach(function (c, i) {
        if (!c.classList.contains("hidden")) list.push(i);
      });
      return list;
    }

    function stepVisible(delta) {
      const vis = visibleIndices();
      if (vis.length === 0) return;
      const pos = vis.indexOf(activeIndex);
      const nextPos = pos === -1 ? 0 : (pos + delta + vis.length) % vis.length;
      selectCard(vis[nextPos]);
    }

    thumbCards.forEach(function (card, idx) {
      card.addEventListener("click", function () {
        selectCard(idx);
      });
    });

    filterBtns.forEach(function (btn) {
      btn.addEventListener("click", function () {
        const cat = btn.getAttribute("data-filter") || "all";
        filterBtns.forEach(function (b) {
          b.classList.toggle("active", b === btn);
        });
        let firstVisible = -1;
        thumbCards.forEach(function (c, i) {
          const cCat = c.getAttribute("data-cat") || "";
          const show = cat === "all" || cCat === cat;
          c.classList.toggle("hidden", !show);
          if (show && firstVisible === -1) firstVisible = i;
        });
        if (firstVisible !== -1 && thumbCards[activeIndex].classList.contains("hidden")) {
          selectCard(firstVisible);
        }
      });
    });

    if (prevBtn) prevBtn.addEventListener("click", function () { stepVisible(-1); });
    if (nextBtn) nextBtn.addEventListener("click", function () { stepVisible(1); });

    function openLightbox() {
      if (!lightbox || !lightboxImg || !stage || stage.classList.contains("is-fallback")) return;
      const card = thumbCards[activeIndex];
      lightboxImg.src = card.getAttribute("data-src") || "";
      lightboxImg.alt = card.getAttribute("data-title") || "";
      if (lightboxCaption) {
        lightboxCaption.textContent =
          (card.getAttribute("data-wf") || "") + " — " + (card.getAttribute("data-title") || "");
      }
      lightbox.classList.add("open");
    }

    function closeLightbox() {
      if (lightbox) lightbox.classList.remove("open");
    }

    if (stage) stage.addEventListener("click", openLightbox);
    if (zoomBtn) zoomBtn.addEventListener("click", openLightbox);
    if (lightboxClose) lightboxClose.addEventListener("click", closeLightbox);
    if (lightbox) {
      lightbox.addEventListener("click", function (ev) {
        if (ev.target === lightbox) closeLightbox();
      });
    }

    document.addEventListener("keydown", function (ev) {
      if (ev.key === "Escape") closeLightbox();
    });

    selectCard(0);
  }

  /* ---------- Docs TOC Scrollspy (docs.html) ---------- */
  const tocLinks = Array.from(document.querySelectorAll(".docs-toc a[href^='#']"));
  if (tocLinks.length > 0 && "IntersectionObserver" in window) {
    const sections = tocLinks
      .map(function (a) {
        const id = a.getAttribute("href").slice(1);
        return document.getElementById(id);
      })
      .filter(Boolean);

    const observer = new IntersectionObserver(
      function (entries) {
        entries.forEach(function (entry) {
          if (entry.isIntersecting) {
            const id = entry.target.id;
            tocLinks.forEach(function (a) {
              a.classList.toggle("active", a.getAttribute("href") === "#" + id);
            });
          }
        });
      },
      { rootMargin: "-20% 0px -70% 0px", threshold: 0.01 }
    );

    sections.forEach(function (sec) {
      observer.observe(sec);
    });
  }
})();
