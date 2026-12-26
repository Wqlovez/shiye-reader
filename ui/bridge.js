/*
 * Shiye UI bridge.
 * All book content is rendered as text nodes by Rust/Leptos. This file only
 * talks to Tauri IPC, applies theme CSS variables, measures stable anchors in
 * the DOM and creates blob URLs for validated local images.
 */
(function () {
  "use strict";
  const bridge = (window.readerBridge = window.readerBridge || {});
  const graphemeSegmenter =
    typeof Intl !== "undefined" && Intl.Segmenter
      ? new Intl.Segmenter("zh", { granularity: "grapheme" })
      : null;

  function graphemes(text) {
    if (!text) return [];
    if (graphemeSegmenter) {
      return Array.from(graphemeSegmenter.segment(text), (part) => part.segment);
    }
    return Array.from(text);
  }

  bridge.invoke = async function (cmd, args) {
    const core = window.__TAURI__ && window.__TAURI__.core;
    if (!core || typeof core.invoke !== "function") {
      throw {
        code: "INTERNAL",
        phase: "bridge",
        retryable: false,
        detail: "Tauri bridge is not ready",
      };
    }
    return await core.invoke(cmd, args || {});
  };

  bridge.listen = async function (event, callback) {
    const eventApi = window.__TAURI__ && window.__TAURI__.event;
    if (!eventApi || typeof eventApi.listen !== "function") return null;
    return await eventApi.listen(event, callback);
  };

  bridge.systemPrefersDark = function () {
    try {
      return window.matchMedia("(prefers-color-scheme: dark)").matches;
    } catch (_) {
      return false;
    }
  };

  const THEME_META = { day: "#FAFAF8", paper: "#F5EEDC", night: "#161918" };

  bridge.applyAppearance = function (opts) {
    const root = document.documentElement;
    const theme = ["day", "paper", "night"].includes(opts.theme) ? opts.theme : "day";
    root.dataset.theme = theme;
    root.dataset.font = opts.font === "serif" ? "serif" : "system";
    root.style.setProperty("--font-size", `${Number(opts.fontSize) || 19}px`);
    root.style.setProperty("--line-height", `${Number(opts.lineHeight) || 1.75}`);
    root.style.setProperty("--page-margin", `${Number(opts.margin) || 24}px`);
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute("content", THEME_META[theme]);
  };

  bridge.focusById = function (id) {
    const element = document.getElementById(id);
    if (element && typeof element.focus === "function") {
      element.focus({ preventScroll: true });
    }
  };

  bridge.blurActive = function () {
    const active = document.activeElement;
    if (active && typeof active.blur === "function") active.blur();
  };

  bridge.focusIfOutside = function (containerId, id) {
    const container = document.getElementById(containerId);
    const active = document.activeElement;
    if (container && active && container.contains(active)) return;
    bridge.focusById(id);
  };

  bridge.centerElement = function (id) {
    const element = document.getElementById(id);
    if (element && typeof element.scrollIntoView === "function") {
      element.scrollIntoView({ block: "center", inline: "nearest", behavior: "auto" });
    }
  };

  bridge.hasSelection = function () {
    try {
      const selection = window.getSelection();
      return !!selection && !selection.isCollapsed && String(selection).length > 0;
    } catch (_) {
      return false;
    }
  };

  bridge.copyText = async function (text) {
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch (_) {
      // fall through to the legacy path
    }
    try {
      const area = document.createElement("textarea");
      area.value = text;
      area.setAttribute("readonly", "true");
      area.style.position = "fixed";
      area.style.left = "-9999px";
      document.body.appendChild(area);
      area.select();
      const ok = document.execCommand("copy");
      area.remove();
      return ok;
    } catch (_) {
      return false;
    }
  };

  bridge.makeBlobUrl = function (bytes, mime) {
    const copy = bytes instanceof Uint8Array ? bytes : new Uint8Array(bytes);
    return URL.createObjectURL(new Blob([copy], { type: mime || "application/octet-stream" }));
  };

  bridge.revokeBlobUrl = function (url) {
    if (url) {
      try {
        URL.revokeObjectURL(url);
      } catch (_) {}
    }
  };

  function readerContent() {
    return document.getElementById("reader-content");
  }

  function isLowSurrogate(code) {
    return code >= 0xdc00 && code <= 0xdfff;
  }

  /** Finds the first visible character at/after the reference line. */
  bridge.captureAnchor = function () {
    const content = readerContent();
    if (!content) return null;
    const blocks = Array.from(content.querySelectorAll("[data-block]"));
    if (!blocks.length) return null;
    const viewport = window.innerHeight || 800;
    const referenceY = 24;
    let chosen = null;
    for (const block of blocks) {
      const rect = block.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0) continue;
      if (rect.bottom > referenceY && rect.top < viewport - 6) {
        chosen = block;
        break;
      }
    }
    const atBottom =
      window.scrollY + viewport >= document.documentElement.scrollHeight - 2;
    if (!chosen) {
      chosen = atBottom ? blocks[blocks.length - 1] : blocks[0];
    }
    const blockNo = Number(chosen.dataset.block);
    const spans = Array.from(chosen.querySelectorAll("[data-offset]"));
    let offset = 0;
    let located = false;
    for (const span of spans) {
      const start = Number(span.dataset.offset) || 0;
      const rect = span.getBoundingClientRect();
      if (rect.width <= 0 || rect.height <= 0 || rect.bottom <= referenceY) continue;
      const textNode = Array.from(span.childNodes).find(
        (node) => node.nodeType === Node.TEXT_NODE,
      );
      if (!textNode || !textNode.nodeValue || !textNode.nodeValue.trim()) {
        offset = start;
        located = true;
        break;
      }
      if (rect.top >= referenceY) {
        offset = start;
        located = true;
        break;
      }
      const text = textNode.nodeValue;
      const len = text.length;
      const range = document.createRange();
      const charBottom = (index) => {
        let end = index + 1;
        if (end < len && isLowSurrogate(text.charCodeAt(end))) end += 1;
        range.setStart(textNode, index);
        range.setEnd(textNode, Math.min(len, end));
        const charRect = range.getBoundingClientRect();
        return charRect.bottom;
      };
      let lo = 0;
      let hi = len;
      while (lo < hi) {
        let mid = (lo + hi) >> 1;
        if (mid > 0 && isLowSurrogate(text.charCodeAt(mid))) mid -= 1;
        if (mid < lo) mid = lo;
        if (mid >= len) {
          hi = lo;
          break;
        }
        const bottom = charBottom(mid);
        if (bottom > referenceY) {
          hi = mid;
        } else {
          const step = mid + 1 < len && isLowSurrogate(text.charCodeAt(mid + 1)) ? 2 : 1;
          lo = Math.min(len, mid + step);
        }
      }
      offset = start + Math.min(lo, len);
      located = true;
      break;
    }
    if (!located) {
      const visual = chosen.querySelector("[data-offset]");
      offset = visual ? Number(visual.dataset.offset) || 0 : 0;
    }
    // Build a short quote of at most 32 graphemes from consecutive spans.
    let quote = "";
    let remaining = 32;
    for (const span of spans) {
      if (remaining <= 0) break;
      const start = Number(span.dataset.offset) || 0;
      const text = span.textContent || "";
      const end = start + text.length;
      if (end <= offset) continue;
      const from = Math.max(0, offset - start);
      for (const grapheme of graphemes(text.slice(from))) {
        if (remaining <= 0) break;
        quote += grapheme;
        remaining -= 1;
      }
    }
    if (!quote && chosen.querySelector("img, .inline-image")) {
      quote = "\uFFFC";
    }
    return {
      blockNo,
      offsetUtf16: offset,
      quote,
      endReached: atBottom,
    };
  };

  bridge.scrollToAnchor = function (blockNo, offset, mode) {
    const content = readerContent();
    if (!content) return false;
    const block = content.querySelector(`[data-block="${Number(blockNo)}"]`);
    if (!block) return false;
    let top = block.getBoundingClientRect().top;
    let used = false;
    let targetOffset = Number(offset) || 0;
    if (targetOffset > 0) {
      for (const span of block.querySelectorAll("[data-offset]")) {
        const start = Number(span.dataset.offset) || 0;
        const textNode = Array.from(span.childNodes).find(
          (node) => node.nodeType === Node.TEXT_NODE,
        );
        const length = textNode ? textNode.nodeValue.length : 0;
        if (targetOffset < start || targetOffset > start + length) continue;
        const local = Math.max(0, Math.min(length, targetOffset - start));
        if (textNode && length > 0) {
          const range = document.createRange();
          const startIndex = Math.min(local, length - 1);
          let endIndex = startIndex + 1;
          if (endIndex < length && isLowSurrogate(textNode.nodeValue.charCodeAt(endIndex))) {
            endIndex += 1;
          }
          range.setStart(textNode, startIndex);
          range.setEnd(textNode, Math.min(length, endIndex));
          const rect = range.getBoundingClientRect();
          if (rect.height > 0 || rect.width > 0) {
            top = rect.top;
            used = true;
          }
        }
        break;
      }
    }
    if (!used) top = block.getBoundingClientRect().top;
    const viewport = window.innerHeight || 800;
    const margin = mode === "center" ? Math.round(viewport * 0.3) : 20;
    const targetY = Math.max(0, top + window.scrollY - margin);
    window.scrollTo({ top: targetY, behavior: "auto" });
    return true;
  };

  /** Scrolls by an existing rendered block offset for link jumps. */
  bridge.scrollIntoViewAfterPaint = function (blockNo, offset, mode) {
    return new Promise((resolve) => {
      requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          resolve(bridge.scrollToAnchor(blockNo, offset, mode));
        });
      });
    });
  };

  // ------------------------------------------------------------------
  // Paged (left/right) reading
  //
  // Paged mode uses real CSS columns over the same BlockView DOM. One
  // column is one page; Chunk stays a transport unit, so a paragraph can
  // continue across columns and a page can straddle two chunks. The
  // functions below only measure real line boxes and move scrollLeft.
  // ------------------------------------------------------------------

  function pagedMetrics() {
    const scroll = document.getElementById("reader-scroll");
    const content = readerContent();
    if (!scroll || !content) return null;
    const rootStyle = getComputedStyle(document.documentElement);
    const margin = parseFloat(rootStyle.getPropertyValue("--page-margin")) || 24;
    const fontSize = parseFloat(rootStyle.getPropertyValue("--font-size")) || 19;
    const gap = 28;
    // .prose is limited to 40em in scroll mode; keep the same measure.
    const outer = Math.min(scroll.clientWidth, Math.max(240, 40 * fontSize));
    const width = Math.max(120, outer - 2 * margin);
    scroll.style.setProperty("--page-width", `${width}px`);
    scroll.style.setProperty("--page-gap", `${gap}px`);
    return { scroll, content, width, gap, margin, step: width + gap };
  }

  function pagedGeometry() {
    const m = pagedMetrics();
    if (!m) return null;
    const rect = m.content.getBoundingClientRect();
    const contentOriginLeft = rect.left + m.scroll.scrollLeft;
    const pageCount = Math.max(
      1,
      Math.round((m.content.scrollWidth + m.gap) / m.step),
    );
    // CSS multicol's overflow columns do not include the page's trailing
    // margin in scrollWidth. On the last column that clamped scrollLeft to
    // (pages - 1) * step - left origin: a 24px strip of the previous column
    // stayed visible while the current page was shifted/clipped to the right.
    // Put a zero-height sentinel just beyond the last column so the final
    // page can align at the exact same x as every earlier page. Its width is
    // the measured left origin (which also covers centered tablets).
    const spacer = document.getElementById("paged-right-margin");
    if (spacer) {
      const left = `${contentOriginLeft + m.content.scrollWidth}px`;
      const width = `${contentOriginLeft}px`;
      if (spacer.style.left !== left) spacer.style.left = left;
      if (spacer.style.width !== width) spacer.style.width = width;
    }
    const pageIndex = Math.max(
      0,
      Math.min(pageCount - 1, Math.round(m.scroll.scrollLeft / m.step)),
    );
    return {
      ...m,
      // Left edge of column zero in scroll-content coordinates. When the
      // container is aligned to a page, the current page's column starts at
      // this same viewport x. (rect.left alone slides left as scrollLeft grows.)
      articleLeft: rect.left + m.scroll.scrollLeft,
      articleTop: rect.top,
      articleHeight: rect.height,
      contentOriginLeft,
      pageCount,
      pageIndex,
    };
  }

  function charRectAt(textNode, index) {
    const text = textNode.nodeValue || "";
    const len = text.length;
    if (!len) return null;
    let start = Math.max(0, Math.min(len - 1, index));
    let end = start + 1;
    if (end < len && isLowSurrogate(text.charCodeAt(end))) end += 1;
    const range = document.createRange();
    range.setStart(textNode, start);
    range.setEnd(textNode, end);
    const rects = range.getClientRects();
    const rect = rects.length ? rects[0] : range.getBoundingClientRect();
    return { index: start, rect };
  }

  function excludedTextNode(node) {
    const parent = node.parentElement;
    if (!parent) return true;
    return !!parent.closest(
      '[aria-hidden="true"], .list-marker, .task-box, .code-lang, .sr-only, .image-placeholder, .reader-menu-a11y',
    );
  }

  function isVisibleOnPage(rect, g) {
    const pageLeft = g.articleLeft;
    const pageRight = pageLeft + g.width;
    const pageTop = g.articleTop;
    const pageBottom = pageTop + g.articleHeight;
    return (
      rect &&
      rect.width > 0.5 &&
      rect.height > 0.5 &&
      rect.right > pageLeft + 0.5 &&
      rect.left < pageRight - 0.5 &&
      rect.bottom > pageTop + 0.5 &&
      rect.top < pageBottom - 0.5
    );
  }

  function firstCharOnPage(textNode, g) {
    const text = textNode.nodeValue || "";
    if (!text) return -1;
    const pageLeft = g.articleLeft;
    const pageRight = pageLeft + g.width;
    const pageBottom = g.articleTop + g.articleHeight;
    let lo = 0;
    let hi = text.length - 1;
    let answer = -1;
    // Columns only move to the right as the string advances.
    while (lo <= hi) {
      const mid = (lo + hi) >> 1;
      const candidate = charRectAt(textNode, mid);
      if (!candidate) break;
      const rect = candidate.rect;
      if (rect.right > pageLeft + 0.5 && rect.left < pageRight - 0.5) {
        answer = candidate.index;
        hi = candidate.index - 1;
      } else if (rect.left >= pageRight - 0.5) {
        hi = candidate.index - 1;
      } else {
        lo = candidate.index + 1;
      }
    }
    // Skip zero-width line-break characters at the column boundary.
    let guard = 0;
    while (answer >= 0 && answer < text.length && guard < 8) {
      const candidate = charRectAt(textNode, answer);
      if (!candidate) break;
      const rect = candidate.rect;
      if (
        rect.width > 0.5 &&
        rect.height > 0.5 &&
        rect.right > pageLeft + 0.5 &&
        rect.left < pageRight - 0.5 &&
        rect.top < pageBottom - 0.5
      ) {
        return answer;
      }
      answer += 1;
      guard += 1;
    }
    return -1;
  }

  /** Full DOM scan; accurate but expensive on long loaded chapters. */
  function pagedAnchorFull() {
    const g = pagedGeometry();
    if (!g) return null;
    let best = null;
    const walker = document.createTreeWalker(g.content, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      if (!node.nodeValue || !node.nodeValue.length || excludedTextNode(node)) continue;
      const fullRange = document.createRange();
      fullRange.selectNodeContents(node);
      let hasCandidate = false;
      for (const rect of fullRange.getClientRects()) {
        if (isVisibleOnPage(rect, g)) {
          hasCandidate = true;
          break;
        }
      }
      if (!hasCandidate) continue;
      const index = firstCharOnPage(node, g);
      if (index < 0) continue;
      const candidate = charRectAt(node, index);
      if (!candidate) continue;
      const block = node.parentElement.closest("[data-block]");
      if (!block || !g.content.contains(block)) continue;
      const span = node.parentElement.closest("[data-offset]");
      const base = span && block.contains(span) ? Number(span.dataset.offset) || 0 : 0;
      const rect = candidate.rect;
      if (
        !best ||
        rect.top < best.top - 0.25 ||
        (Math.abs(rect.top - best.top) <= 0.25 && rect.left < best.left - 0.25)
      ) {
        best = {
          blockNo: Number(block.dataset.block),
          offsetUtf16: base + candidate.index,
          top: rect.top,
          left: rect.left,
        };
      }
    }
    if (best) {
      return { blockNo: best.blockNo, offsetUtf16: best.offsetUtf16, quote: "", endReached: false };
    }
    // A page can begin with an image or a decorative block and contain no
    // text at all. Treat its block start as the anchor in that case.
    let fallback = null;
    for (const element of g.content.querySelectorAll("img, .image-placeholder, .thematic-break")) {
      const rect = element.getBoundingClientRect();
      if (!isVisibleOnPage(rect, g)) continue;
      const block = element.closest("[data-block]");
      if (!block) continue;
      if (
        !fallback ||
        rect.top < fallback.top - 0.25 ||
        (Math.abs(rect.top - fallback.top) <= 0.25 && rect.left < fallback.left - 0.25)
      ) {
        fallback = { blockNo: Number(block.dataset.block), top: rect.top, left: rect.left };
      }
    }
    if (fallback) {
      return { blockNo: fallback.blockNo, offsetUtf16: 0, quote: "", endReached: false };
    }
    for (const block of g.content.querySelectorAll("[data-block]")) {
      let visible = null;
      for (const rect of block.getClientRects()) {
        if (isVisibleOnPage(rect, g)) {
          if (!visible || rect.top < visible.top) visible = rect;
        }
      }
      if (!visible) continue;
      if (!fallback || visible.top < fallback.top - 0.25) {
        fallback = { blockNo: Number(block.dataset.block), top: visible.top, left: visible.left };
      }
    }
    return fallback
      ? { blockNo: fallback.blockNo, offsetUtf16: 0, quote: "", endReached: false }
      : null;
  }

  // Fast path for page turns. A caret probe just inside the top-left of the
  // current column finds the first visual line without walking every text
  // node of every loaded chunk with Range.getClientRects (which was the main
  // pause on long EPUB chapters). It validates the hit and returns null on
  // any unusual layout so the full scan above remains the safety net.
  function pagedAnchorFast(g) {
    if (typeof document.caretRangeFromPoint !== "function") return null;
    const probeX = g.articleLeft + Math.min(10, g.width * 0.15);
    const probeY = g.articleTop + Math.min(18, g.articleHeight * 0.03);
    const range = document.caretRangeFromPoint(probeX, probeY);
    if (!range || !range.startContainer) return null;
    const node = range.startContainer;
    if (node.nodeType !== Node.TEXT_NODE) return null;
    if (!g.content.contains(node) || excludedTextNode(node)) return null;
    const block = node.parentElement.closest("[data-block]");
    if (!block || !g.content.contains(block)) return null;
    const start = firstCharOnPage(node, g);
    if (start < 0) return null;
    const first = charRectAt(node, start);
    if (!first || !isVisibleOnPage(first.rect, g)) return null;
    // The probe can land on a later inline span of the first line. Find the
    // left-most visible character on that same line within the same block.
    const lineTop = first.rect.top;
    let best = null;
    for (const run of pagedTextRuns(block)) {
      const index = firstCharOnPage(run.node, g);
      if (index < 0) continue;
      const candidate = charRectAt(run.node, index);
      if (!candidate || !isVisibleOnPage(candidate.rect, g)) continue;
      if (Math.abs(candidate.rect.top - lineTop) > 2) continue;
      const offset = run.base + index;
      if (!best || candidate.rect.left < best.left) {
        best = { left: candidate.rect.left, offset };
      }
    }
    if (!best) {
      const span = node.parentElement.closest("[data-offset]");
      const base = span && block.contains(span) ? Number(span.dataset.offset) || 0 : 0;
      best = { left: first.rect.left, offset: base + start };
    }
    return {
      blockNo: Number(block.dataset.block),
      offsetUtf16: best.offset,
      quote: "",
      endReached: false,
    };
  }

  bridge.pagedAnchor = function () {
    const g = pagedGeometry();
    if (!g) return null;
    return pagedAnchorFast(g) || pagedAnchorFull();
  };

  // Kept only for the browser regression to cross-check the fast caret path
  // against the original exhaustive DOM scan.
  bridge._pagedAnchorFull = pagedAnchorFull;

  function pagedTextRuns(block) {
    const runs = [];
    const spans = Array.from(block.querySelectorAll("[data-offset]"));
    if (spans.length) {
      for (const span of spans) {
        const textNode = Array.from(span.childNodes).find(
          (node) => node.nodeType === Node.TEXT_NODE,
        );
        if (!textNode || !textNode.nodeValue) continue;
        runs.push({ node: textNode, base: Number(span.dataset.offset) || 0 });
      }
      return runs;
    }
    // Code blocks and a few generated nodes do not get data-offset spans;
    // their text starts at canonical offset zero inside the block.
    const walker = document.createTreeWalker(block, NodeFilter.SHOW_TEXT);
    let node;
    while ((node = walker.nextNode())) {
      if (!node.nodeValue || !node.nodeValue.trim()) continue;
      if (excludedTextNode(node)) continue;
      runs.push({ node, base: 0 });
    }
    return runs;
  }

  function pagedAnchorRect(blockNo, offset) {
    const content = readerContent();
    if (!content) return null;
    const block = content.querySelector(`[data-block="${Number(blockNo)}"]`);
    if (!block) return null;
    const target = Number(offset) || 0;
    const runs = pagedTextRuns(block);
    let chosen = null;
    let last = null;
    for (const run of runs) {
      const length = run.node.nodeValue.length;
      if (length === 0) continue;
      last = { run, index: length - 1 };
      if (target >= run.base && target < run.base + length) {
        chosen = { run, index: target - run.base };
        break;
      }
    }
    if (!chosen) chosen = last;
    if (chosen) {
      const candidate = charRectAt(chosen.run.node, chosen.index);
      if (candidate && (candidate.rect.width > 0 || candidate.rect.height > 0)) {
        return candidate.rect;
      }
    }
    return block.getBoundingClientRect();
  }

  /** Apply measured paged metrics and show the page containing blockNo/offset. */
  bridge.pagedRestore = function (blockNo, offset) {
    const g = pagedGeometry();
    if (!g) return null;
    const rect = pagedAnchorRect(blockNo, offset);
    if (!rect) return null;
    // Compare two viewport rectangles: the article border box itself does not
    // include overflow columns, so a target column's offset is measured from
    // the article box's current viewport left edge.
    const relative = rect.left - g.content.getBoundingClientRect().left;
    const column = Math.max(0, Math.min(g.pageCount - 1, Math.floor((relative + 0.5) / g.step)));
    g.scroll.scrollLeft = column * g.step;
    return bridge.pagedAnchor();
  };

  /**
   * Move exactly one page. Returns {moved,boundary,anchor}; never wraps.
   *
   * The page switch is an atomic scrollLeft snap, not a native smooth scroll:
   * smooth scrolling showed intermediate columns for 300-420 ms (felt slow)
   * and the scrollend fallback could measure the anchor mid-flight. An atomic
   * column change plus the fast caret anchor keeps the next page immediate
   * and completely still; no animation frames can move it afterwards.
   */
  bridge.pagedGo = function (direction, animated) {
    void animated;
    const g = pagedGeometry();
    if (!g) return Promise.resolve(null);
    const target = g.pageIndex + (direction > 0 ? 1 : -1);
    if (target < 0 || target >= g.pageCount) {
      return Promise.resolve({
        moved: false,
        boundary: target < 0 ? "start" : "end",
        anchor: null,
      });
    }
    g.scroll.scrollLeft = target * g.step;
    return Promise.resolve({
      moved: true,
      boundary: null,
      anchor: bridge.pagedAnchor(),
    });
  };

  bridge.pagedState = function () {
    const g = pagedGeometry();
    return g ? { pageIndex: g.pageIndex, pageCount: g.pageCount } : null;
  };

  bridge.pagedContentWidth = function () {
    const m = pagedMetrics();
    return m ? m.width : 0;
  };

  bridge.scrollToTop = function () {
    window.scrollTo(0, 0);
  };

  bridge.scrollToBottom = function () {
    window.scrollTo(0, document.documentElement.scrollHeight);
  };

  bridge.isAtBottom = function () {
    return (
      window.scrollY + (window.innerHeight || 800) >=
      document.documentElement.scrollHeight - 2
    );
  };

  bridge.nearBottom = function (distance) {
    return (
      window.scrollY + (window.innerHeight || 800) >=
      document.documentElement.scrollHeight - (Number(distance) || 0)
    );
  };

  bridge.nearTop = function (distance) {
    return window.scrollY <= (Number(distance) || 0);
  };

  bridge.viewportHeight = function () {
    return window.innerHeight || 800;
  };

  bridge.documentHeight = function () {
    return document.documentElement.scrollHeight;
  };

  // Native hardware back invokes this hook (see MainActivity.kt). Returning
  // true means the UI dismissed a panel/dialog or returned to the shelf.
  bridge.setBackHandler = function (handler) {
    bridge._backHandler = handler;
  };

  bridge.onBackPressed = function () {
    try {
      if (typeof bridge._backHandler === "function") {
        return bridge._backHandler() === true;
      }
    } catch (error) {
      if (window.console) console.error("back handler failed", error);
    }
    return false;
  };

  bridge.reload = function () {
    window.location.reload();
  };
})();
