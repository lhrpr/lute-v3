"use strict";

/**
 * Reflowing reader: screen-sized pages instead of fixed stored pages.
 *
 * A book is still stored as fixed pages ("chunks" here) of about 250
 * words, and everything server-side -- read dates, stats, bookmarks,
 * the current page, sync -- still keys on them.  This module only
 * changes how they are shown:
 *
 * - Chunks are fetched with ?chunk=1 (see read/routes.py) and appended
 *   to one flow inside #thetext, so text runs on across chunk ends.
 * - The flow is laid out in CSS columns of a fixed height, and one
 *   "screen" (one or two columns, per the column setting) is shown at a
 *   time by translating the flow sideways.  Screens are recomputed
 *   whenever the window, pane split, font or column setting changes.
 * - The "current chunk" is the one holding the first word on screen.
 *   Moving forward past a chunk marks it read (as "next page" did);
 *   arriving at a chunk starts reading it (sets the book's current page).
 *
 * Public surface: window.LuteReflow, used from read/index.html and
 * lute.js.  Everything else is private to this file.
 */
const LuteReflow = (function() {

  const STORAGE_KEY = "lute-reflow";

  // How many screens to keep loaded beyond the current one.
  const SCREENS_AHEAD = 2;

  let active = false;
  let bookId = null;
  let chunkCount = 0;
  let trackOpen = true;
  let rtl = false;

  let theText = null;   // #thetext: the clipping viewport.
  let flow = null;      // #reflow-flow: the multicol flow of chunks.

  let lo = 0;           // First loaded chunk.
  let hi = 0;           // Last loaded chunk.
  let screen = 0;       // Index of the screen shown.
  let step = 1;         // Width of one screen, including the gap, in px.
  let currentChunk = 0;
  let appliedColumnCount = null;

  const markedRead = new Set();
  const stale = new Set();

  // Serialize everything that changes the flow, so a flip requested while
  // a chunk is loading waits for it rather than racing it.
  let queue = Promise.resolve();
  function enqueue(fn) {
    queue = queue.then(fn).catch((e) => console.error("reflow:", e));
    return queue;
  }


  /* Settings ================================================== */

  function enabled() {
    return localStorage.getItem(STORAGE_KEY) !== "false";
  }

  function setEnabled(on) {
    localStorage.setItem(STORAGE_KEY, on ? "true" : "false");
    location.reload();
  }


  /* Geometry ================================================== */

  function columnsPerScreen() {
    const c = parseInt(theText.style.columnCount || localStorage.getItem("columnCount") || "1");
    return (c === 2) ? 2 : 1;
  }

  /** Space left for the text: from its top to the bottom of the
   * window, less the footer's navigation row. */
  function availableHeight() {
    const top = theText.getBoundingClientRect().top + window.scrollY;
    const footerNav = document.querySelector("#reading-footer p");
    const footerH = footerNav ? footerNav.offsetHeight + 8 : 40;
    const player = document.querySelector("div.audio-player-container");
    let playerH = 0;
    if (player && $(player).is(":visible")) {
      const pos = window.getComputedStyle(player).position;
      if (pos === "fixed" || pos === "sticky")
        playerH = player.offsetHeight;
    }
    return Math.max(200, Math.floor(window.innerHeight - top - footerH - playerH));
  }

  /** Lay out the flow and keep `anchor` (an element) on screen. */
  function layout(anchor = null) {
    if (!active)
      return;
    anchor = anchor || firstVisible();

    const cs = window.getComputedStyle(theText);
    const padL = parseFloat(cs.paddingLeft);
    const padR = parseFloat(cs.paddingRight);
    // The gap between screens has to be at least the side padding, or
    // the next screen's first column would show in the right padding.
    const gap = Math.max(24, padL + padR);
    const height = availableHeight();

    theText.style.height = `${height}px`;
    flow.style.height = `${height}px`;
    appliedColumnCount = theText.style.columnCount;
    flow.style.columnCount = columnsPerScreen();
    flow.style.columnGap = `${gap}px`;

    const width = flow.getBoundingClientRect().width;
    step = width + gap;

    screen = anchor ? screenOf(anchor) : 0;
    applyTransform();
  }

  function applyTransform() {
    const x = (rtl ? 1 : -1) * screen * step;
    flow.style.transform = `translateX(${x}px)`;
  }

  /** Index of the screen holding element el. */
  function screenOf(el) {
    const fr = flow.getBoundingClientRect();
    const er = el.getBoundingClientRect();
    const offset = rtl ? (fr.right - er.right) : (er.left - fr.left);
    return Math.max(0, Math.floor((offset + 1) / step));
  }

  function orderedItems() {
    return flow.querySelectorAll("span.textitem[data-order]");
  }

  /** First index in items whose screen is >= s (binary search: screens
   * increase with document order). */
  function firstIndexAtScreen(items, s) {
    let a = 0, b = items.length;
    while (a < b) {
      const m = (a + b) >> 1;
      if (screenOf(items[m]) < s) a = m + 1;
      else b = m;
    }
    return a;
  }

  function firstVisible() {
    if (!flow) return null;
    const items = orderedItems();
    const i = firstIndexAtScreen(items, screen);
    return (i < items.length) ? items[i] : null;
  }

  /** All the text items on the screen shown. */
  function visibleTextItems() {
    const items = orderedItems();
    const a = firstIndexAtScreen(items, screen);
    const b = firstIndexAtScreen(items, screen + 1);
    return Array.prototype.slice.call(items, a, b);
  }

  function lastScreen() {
    const items = orderedItems();
    return items.length ? screenOf(items[items.length - 1]) : 0;
  }

  function chunkOf(el) {
    const sec = el && el.closest("section.lute-chunk");
    return sec ? parseInt(sec.dataset.page) : currentChunk;
  }

  function sectionFor(page) {
    return flow.querySelector(`section.lute-chunk[data-page="${page}"]`);
  }


  /* Loading chunks ============================================ */

  function fetchChunk(page, track) {
    const action = (track && trackOpen) ? "start_reading" : "refresh_page";
    return $.get(`/read/${action}/${bookId}/${page}?chunk=1`);
  }

  /** Insert the rendered chunk html, replacing that chunk if loaded. */
  function insertChunk(page, html) {
    const existing = sectionFor(page);
    if (existing) {
      $(existing).replaceWith(html);
    }
    else if (page < lo) {
      $(flow).prepend(html);
    }
    else {
      $(flow).append(html);
    }
    stale.delete(page);
    addChunkGap(sectionFor(page));
    add_status_classes();
  }

  /** Pages are stored trimmed, so the blank line that separated the
   * paragraphs either side of a page break is lost, and the paragraphs
   * would touch.  If the text separates paragraphs with blank lines
   * (rendered as paragraphs holding only a zero-width space), put one
   * back at the start of the chunk.  CSS hides it on the first chunk. */
  function addChunkGap(section) {
    if (!section) return;
    const isBlank = (para) => para.textContent.replace(/[\u200B\s]/g, "") === "";
    const paras = Array.from(section.children).filter((el) => el.tagName === "P");
    if (!paras.some(isBlank)) return;
    const gap = document.createElement("p");
    gap.className = "lute-chunk-gap";
    gap.innerHTML = '<span class="textitem">&ZeroWidthSpace;</span>';
    section.prepend(gap);
  }

  async function appendNext() {
    const html = await fetchChunk(hi + 1, false);
    insertChunk(hi + 1, html);
    hi += 1;
    await nextFrame();
    layout(firstVisible());
  }

  async function prependPrevious() {
    const html = await fetchChunk(lo - 1, false);
    insertChunk(lo - 1, html);
    lo -= 1;
  }

  /** Keep SCREENS_AHEAD screens loaded past the current one. */
  async function ensureAhead() {
    while (hi < chunkCount && lastScreen() - screen < SCREENS_AHEAD) {
      await appendNext();
    }
  }

  /** Re-render chunks whose term statuses may be out of date.  Only the
   * chunks on or next to the screen are fetched now; the rest are
   * re-rendered when they come into view. */
  async function refreshStaleNearby() {
    const items = visibleTextItems();
    if (items.length === 0) return;
    const first = chunkOf(items[0]) - 1;
    const last = chunkOf(items[items.length - 1]) + 1;
    const anchor = firstVisible();
    const anchorId = anchor ? anchor.id : null;
    let changed = false;
    for (let p = Math.max(first, lo); p <= Math.min(last, hi); p++) {
      if (!stale.has(p)) continue;
      insertChunk(p, await fetchChunk(p, false));
      changed = true;
    }
    if (changed) {
      await nextFrame();
      layout(anchorId ? document.getElementById(anchorId) : null);
    }
  }

  function nextFrame() {
    return new Promise((resolve) => requestAnimationFrame(() => resolve()));
  }


  /* Progress ================================================== */

  function postPageDone(page, restknown) {
    if (!trackOpen) return Promise.resolve();
    markedRead.add(page);
    return $.ajax({
      type: "post",
      url: "/read/page_done",
      data: JSON.stringify({ bookid: bookId, pagenum: page, restknown: restknown }),
      contentType: "application/json; charset=utf-8",
    });
  }

  /** Called after every move: work out the current chunk, and record
   * progress if it changed. */
  function afterMove() {
    const first = firstVisible();
    const newChunk = chunkOf(first);
    if (first)
      localStorage.setItem(`reflowPos-book${bookId}`, `${newChunk}:${first.dataset.order}`);

    if (newChunk !== currentChunk) {
      const old = currentChunk;
      currentChunk = newChunk;
      $("#page_num").val(newChunk);

      // Passing a chunk counts as reading it, as "next page" used to.
      for (let p = old; p < newChunk; p++) {
        if (!markedRead.has(p)) postPageDone(p, false);
      }
      if (trackOpen) {
        // Sets the book's current page, so it reopens here.
        $.get(`/read/start_reading/${bookId}/${newChunk}`);
      }
      document.dispatchEvent(
        new CustomEvent("lute-page-changed", { detail: { page: newChunk } })
      );
    }
    updateControls();
  }

  function updateControls() {
    const atStart = (screen === 0 && lo <= 1);
    const atEnd = (hi >= chunkCount && screen >= lastScreen());

    $("#navPrev").toggleClass("read_page_disabled", atStart);
    $("#navNext").toggleClass("read_page_disabled", atEnd);

    // Rough position in the book: whole chunks before this one, plus how
    // far into this chunk the screen starts.
    const first = firstVisible();
    let within = 0;
    if (first) {
      const sec = first.closest("section.lute-chunk");
      const items = sec.querySelectorAll("span.textitem[data-order]");
      const idx = Array.prototype.indexOf.call(items, first);
      within = items.length ? idx / items.length : 0;
    }
    const pct = Math.floor(100 * (currentChunk - 1 + within) / chunkCount);
    $("#page_indicator")
      .text(`${pct}%`)
      .attr("title", `Page ${currentChunk} of ${chunkCount} (stored pages)`);
    if (typeof updateReadSlider === "function")
      updateReadSlider(currentChunk);

    $("#final_page_controls").toggleClass("hide", !atEnd);
    $("#footerMarkRestAsKnownNextPage, #footerNextPage").toggleClass("hide", atEnd);
  }


  /* Navigation ================================================ */

  /** Move by delta screens (+1 next, -1 previous). */
  function flip(delta) {
    return enqueue(async () => {
      if (delta > 0) {
        await ensureAhead();
        if (screen < lastScreen()) {
          screen += 1;
          applyTransform();
        }
        await ensureAhead();
      }
      else if (delta < 0) {
        if (screen === 0 && lo > 1) {
          // Load the previous chunk in front.  Columns are laid out from
          // the start of the flow, so the screens re-flow: show the one
          // holding the word just before what was first on screen.  That
          // screen can repeat a few lines, but never skips any.
          const fv = firstVisible();
          await prependPrevious();
          await nextFrame();
          layout(fv);
          const items = orderedItems();
          const i = Array.prototype.indexOf.call(items, fv);
          screen = (i > 0) ? screenOf(items[i - 1]) : 0;
          applyTransform();
        }
        else if (screen > 0) {
          screen -= 1;
          applyTransform();
        }
      }
      afterMove();
      await refreshStaleNearby();
    });
  }

  /** Show the screen holding el, if it isn't the one shown. */
  function reveal(el) {
    if (!active || !el) return;
    const s = screenOf(el);
    if (s === screen) return;
    screen = s;
    applyTransform();
    enqueue(async () => {
      afterMove();
      await ensureAhead();
      await refreshStaleNearby();
    });
  }

  /** Start over at the given chunk (initial load, or the slider). */
  function openAt(page, restoreOrder = null) {
    return enqueue(async () => {
      if (flow.firstChild) $(flow).empty();
      stale.clear();
      lo = hi = page;
      screen = 0;
      currentChunk = page;
      $("#page_num").val(page);
      insertChunk(page, await fetchChunk(page, true));
      await nextFrame();
      let anchor = null;
      if (restoreOrder != null)
        anchor = flow.querySelector(`span.textitem[data-order="${restoreOrder}"]`);
      layout(anchor);
      await ensureAhead();
      afterMove();
      document.dispatchEvent(
        new CustomEvent("lute-page-changed", { detail: { page: page } })
      );
    });
  }

  /** The footer's ✔ and ›: optionally set this screen's unknown words
   * to Well Known, then go on a screen.  On the last screen of the book,
   * mark the remaining chunks read instead. */
  function done(restKnown, nextRelative) {
    return enqueue(async () => {
      if (restKnown) {
        const termids = visibleTextItems()
          .filter((el) => el.classList.contains("word") && el.dataset.statusClass === "status0" && el.dataset.wid)
          .map((el) => parseInt(el.dataset.wid));
        if (termids.length > 0) {
          await $.ajax({
            url: "/term/bulk_update_status",
            type: "post",
            data: JSON.stringify({ updates: [{ new_status: 99, termids: termids }] }),
            dataType: "JSON",
            contentType: "application/json",
          });
          markAllStale();
        }
      }

      const atEnd = (hi >= chunkCount && screen >= lastScreen());
      if (atEnd || nextRelative === 0) {
        for (let p = lo; p <= hi; p++) {
          if (!markedRead.has(p)) await postPageDone(p, false);
        }
      }
    }).then(() => {
      if (nextRelative !== 0) return flip(nextRelative);
      return enqueue(() => refreshStaleNearby());
    });
  }

  function markAllStale() {
    for (let p = lo; p <= hi; p++) stale.add(p);
  }

  /** Terms changed (term form posted, status hotkeys): re-render what's
   * on screen now, the rest later.  then() runs after the re-render. */
  function refresh(then = null) {
    return enqueue(async () => {
      markAllStale();
      await refreshStaleNearby();
      if (then) then();
    });
  }


  /* Input ===================================================== */

  function addGestures() {
    // Horizontal swipe flips screens.  lute.js treats a moving touch
    // as a scroll, not a tap, so words aren't selected by a swipe.
    let sx = null, sy = null;
    theText.addEventListener("touchstart", (e) => {
      sx = e.touches[0].clientX;
      sy = e.touches[0].clientY;
    }, { passive: true });
    theText.addEventListener("touchend", (e) => {
      if (sx == null) return;
      const t = e.changedTouches[0];
      const dx = t.clientX - sx, dy = t.clientY - sy;
      sx = sy = null;
      if (Math.abs(dx) < 50 || Math.abs(dx) < 1.5 * Math.abs(dy)) return;
      const forward = rtl ? (dx > 0) : (dx < 0);
      flip(forward ? 1 : -1);
    });

    // Mouse wheel / trackpad scroll flips screens, once per gesture.
    let wheelLock = false, wheelTimer = null;
    theText.addEventListener("wheel", (e) => {
      e.preventDefault();
      clearTimeout(wheelTimer);
      wheelTimer = setTimeout(() => { wheelLock = false; }, 250);
      if (wheelLock) return;
      const d = Math.abs(e.deltaY) > Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
      if (Math.abs(d) < 15) return;
      wheelLock = true;
      flip(d > 0 ? 1 : -1);
    }, { passive: false });
  }

  function addRelayoutTriggers() {
    let pending = false;
    const relayout = () => {
      if (pending) return;
      pending = true;
      requestAnimationFrame(() => {
        pending = false;
        layout(firstVisible());
        updateControls();
      });
    };
    window.addEventListener("resize", relayout);
    new ResizeObserver(relayout).observe(theText.parentElement);
    // Font size, line height and column settings are applied as inline
    // styles by text-options.js.
    // Ignore this file's own writes (the flow's transform and size, the
    // viewport's height), or each layout would trigger another.
    new MutationObserver((mutations) => {
      const external = mutations.some((m) =>
        (m.target !== flow && m.target !== theText) ||
        (m.target === theText && theText.style.columnCount !== appliedColumnCount));
      if (external) relayout();
    }).observe(theText, {
      attributes: true, attributeFilter: ["style"], subtree: true,
    });
  }


  /* Start ===================================================== */

  function init() {
    active = true;
    bookId = $("#book_id").val();
    chunkCount = parseInt($("#page_count").val());
    trackOpen = ($("#track_page_open").val() !== "false");
    rtl = ($("#lang_is_rtl").val().toLowerCase() === "true");

    theText = document.getElementById("thetext");
    theText.classList.add("reflow");
    theText.innerHTML = '<div id="reflow-flow"></div>';
    flow = document.getElementById("reflow-flow");
    $("#thetexttitle").addClass("hide");
    $("#headertexttitle").removeClass("hide");
    window.scrollTo(0, 0);

    const page = parseInt($("#page_num").val());
    let restore = null;
    const saved = (localStorage.getItem(`reflowPos-book${bookId}`) || "").split(":");
    if (parseInt(saved[0]) === page) restore = saved[1];

    addGestures();
    addRelayoutTriggers();
    return openAt(page, restore);
  }

  return {
    enabled, setEnabled, init, flip, reveal, done, refresh, visibleTextItems,
    jumpTo: (page) => openAt(page),
    get active() { return active; },
  };
})();
