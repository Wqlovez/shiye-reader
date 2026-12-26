// Headless Chromium end-to-end smoke test for the Leptos UI using a mock of
// the Tauri command contract. Run after `trunk build --release --config ui/Trunk.toml`:
//   node tools/e2e_ui.mjs
import http from "node:http";
import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { createHash } from "node:crypto";

const ROOT = process.cwd();
const DIST = path.join(ROOT, "ui", "dist");
const SHOTS = path.join(ROOT, "tests", "screenshots");
fs.mkdirSync(SHOTS, { recursive: true });
const PORT = 18080;
const DEBUG_PORT = 9333;
const MIME = {
  ".html": "text/html; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".wasm": "application/wasm",
  ".png": "image/png",
  ".json": "application/json",
  ".svg": "image/svg+xml",
};
// Mirror the CSP Tauri applies to the bundled index. Tauri appends SHA-256
// hashes for inline scripts (Trunk emits one module loader); the browser test
// computes the same hashes so CSP regressions fail here instead of on-device.
const builtIndex = fs.readFileSync(path.join(DIST, "index.html"), "utf8");
const inlineHashes = [...builtIndex.matchAll(/<script(?![^>]*\bsrc=)[^>]*>([\s\S]*?)<\/script>/g)]
  .filter((match) => match[1].length > 0)
  .map((match) => `'sha256-${createHash("sha256").update(match[1], "utf8").digest("base64")}'`);
const tauriConfig = JSON.parse(fs.readFileSync(path.join(ROOT, "src-tauri", "tauri.conf.json"), "utf8"));
const APP_CSP = tauriConfig.app.security.csp.replace(
  /script-src[^;]*/,
  (directive) => `${directive} ${inlineHashes.join(" ")}`,
);

let failures = 0;
const checks = [];
function check(condition, label, extra = "") {
  checks.push({ label, ok: !!condition, extra });
  if (!condition) {
    failures++;
    console.error(`FAIL ${label} ${extra}`);
  } else {
    console.log(`ok   ${label}`);
  }
}

const server = http.createServer((req, res) => {
  try {
    const url = new URL(req.url, `http://127.0.0.1:${PORT}`);
    if (url.pathname === "/__mock_image.png") {
      const bytes = fs.readFileSync(path.join(ROOT, "tests", "fixtures", "md", "images", "route.png"));
      res.writeHead(200, { "content-type": "image/png", "content-length": bytes.length });
      res.end(bytes);
      return;
    }
    let relative = decodeURIComponent(url.pathname);
    if (relative === "/") relative = "/index.html";
    const file = path.normalize(path.join(DIST, relative));
    if (!file.startsWith(DIST) || !fs.existsSync(file) || !fs.statSync(file).isFile()) {
      res.writeHead(404, { "content-type": "text/plain" });
      res.end("not found");
      return;
    }
    const bytes = fs.readFileSync(file);
    const headers = {
      "content-type": MIME[path.extname(file)] || "application/octet-stream",
      "content-length": bytes.length,
      "cache-control": "no-store",
    };
    if (path.extname(file) === ".html") {
      headers["content-security-policy"] = APP_CSP;
    }
    res.writeHead(200, headers);
    res.end(bytes);
  } catch (error) {
    res.writeHead(500);
    res.end(String(error));
  }
});
await new Promise((resolve) => server.listen(PORT, "127.0.0.1", resolve));

const profile = fs.mkdtempSync(path.join(os.tmpdir(), "shiye-e2e-chrome-"));
const chromePath = "C:/Program Files/Google/Chrome/Application/chrome.exe";
const chrome = spawn(
  chromePath,
  [
    "--headless=new",
    "--disable-gpu",
    "--no-sandbox",
    "--disable-dev-shm-usage",
    "--no-proxy-server",
    "--disable-extensions",
    "--hide-scrollbars",
    `--remote-debugging-port=${DEBUG_PORT}`,
    `--user-data-dir=${profile}`,
    "--window-size=390,844",
    "about:blank",
  ],
  { stdio: "ignore" },
);

async function waitForHttp(url, timeoutMs = 15000) {
  const started = Date.now();
  while (Date.now() - started < timeoutMs) {
    try {
      const response = await fetch(url);
      if (response.ok) return response;
    } catch {}
    await sleep(180);
  }
  throw new Error(`timeout waiting for ${url}`);
}

class Cdp {
  constructor(socket) {
    this.socket = socket;
    this.nextId = 1;
    this.pending = new Map();
    this.events = [];
    socket.addEventListener("message", (event) => {
      const message = JSON.parse(event.data);
      if (message.id && this.pending.has(message.id)) {
        const { resolve, reject } = this.pending.get(message.id);
        this.pending.delete(message.id);
        if (message.error) reject(new Error(JSON.stringify(message.error)));
        else resolve(message.result);
      } else if (message.method) {
        this.events.push(message);
      }
    });
  }
  send(method, params = {}) {
    return new Promise((resolve, reject) => {
      const id = this.nextId++;
      this.pending.set(id, { resolve, reject });
      this.socket.send(JSON.stringify({ id, method, params }));
    });
  }
  async eval(expression) {
    const result = await this.send("Runtime.evaluate", {
      expression,
      awaitPromise: true,
      returnByValue: true,
      userGesture: true,
    });
    if (result.exceptionDetails) {
      throw new Error(
        `evaluate failed: ${result.exceptionDetails.text} ${JSON.stringify(result.exceptionDetails.exception?.description || "")} :: ${expression.slice(0, 160)}`,
      );
    }
    return result.result.value;
  }
  async waitFor(expression, timeoutMs = 7000, label = expression) {
    const started = Date.now();
    let last;
    while (Date.now() - started < timeoutMs) {
      try {
        last = await this.eval(expression);
        if (last) return last;
      } catch (error) {
        last = String(error);
      }
      await sleep(90);
    }
    throw new Error(`waitFor timeout: ${label} (last=${JSON.stringify(last)})`);
  }
  async click(selector) {
    const found = await this.waitFor(
      `(() => { const el = document.querySelector(${JSON.stringify(selector)}); if (!el) return false; el.click(); return true; })()`,
      5000,
      `click ${selector}`,
    );
    return found;
  }
  // Start sampling in the click task. A waitFor followed by a screenshot
  // would miss a chapter start painted for just one or two frames.
  async reopenFrames() {
    return this.eval(`new Promise((resolve, reject) => {
      const frames = [];
      const timeout = setTimeout(() => reject(new Error("reader never became visible")), 10000);
      function sample() {
        const content = document.querySelector("#reader-content");
        if (content?.querySelector("[data-block]") &&
            content.checkVisibility({ visibilityProperty: true, opacityProperty: true })) {
          const paged = !!content.closest(".is-paged");
          const anchor = paged ? window.readerBridge.pagedAnchor() : window.readerBridge.captureAnchor();
          frames.push([anchor?.blockNo, anchor?.offsetUtf16]);
        }
        if (frames.length < 8) return requestAnimationFrame(sample);
        clearTimeout(timeout);
        resolve(frames);
      }
      document.querySelector(".book-row .book-row-main").click();
      requestAnimationFrame(sample);
    })`);
  }
  async shot(name) {
    const { data } = await this.send("Page.captureScreenshot", {
      format: "png",
      fromSurface: true,
      captureBeyondViewport: false,
    });
    fs.writeFileSync(path.join(SHOTS, name), Buffer.from(data, "base64"));
    console.log(`shot ${name}`);
  }
  async typeInto(selector, value) {
    await this.eval(`(() => {
      const input = document.querySelector(${JSON.stringify(selector)});
      input.focus();
      input.select();
    })()`);
    await this.send("Input.insertText", { text: value });
  }
}

let cdp;
let exitCode = 0;
try {
  await waitForHttp(`http://127.0.0.1:${DEBUG_PORT}/json/version`);
  const targetResponse = await fetch(`http://127.0.0.1:${DEBUG_PORT}/json/new?about:blank`, { method: "PUT" });
  const target = await targetResponse.json();
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    ws.addEventListener("open", resolve, { once: true });
    ws.addEventListener("error", reject, { once: true });
  });
  cdp = new Cdp(ws);
  await cdp.send("Page.enable");
  await cdp.send("Runtime.enable");
  await cdp.send("Log.enable");
  await cdp.send("Emulation.setDeviceMetricsOverride", {
    width: 390,
    height: 844,
    deviceScaleFactor: 2,
    mobile: true,
    screenWidth: 390,
    screenHeight: 844,
  });
  const mockSource = fs.readFileSync(path.join(ROOT, "tools", "mock", "mock-tauri.js"), "utf8");
  await cdp.send("Page.addScriptToEvaluateOnNewDocument", { source: mockSource });
  await cdp.send("Page.navigate", { url: `http://127.0.0.1:${PORT}/` });
  await cdp.waitFor("!!document.querySelector('.library-view') && document.querySelectorAll('.book-row').length === 3", 12000, "library rendered");
  await sleep(300);
  const libraryText = await cdp.eval("document.querySelector('.library-main').innerText");
  check(libraryText.includes("江南日记"), "library shows book titles");
  check(libraryText.includes("Rust 学习笔记"), "library shows second title");
  check((await cdp.eval("document.querySelector('.library-title').textContent.trim()")) === "书架", "shelf header is 书架");
  await cdp.shot("01-library.png");

  // Search filters through the Rust command contract; clearing restores list.
  await cdp.click(".header-icon-btn");
  await cdp.waitFor("!!document.querySelector('#library-search-input')");
  await sleep(160);
  await cdp.typeInto("#library-search-input", "rust");
  await cdp.waitFor("document.querySelectorAll('.book-row').length === 1 && document.querySelector('.book-title').textContent.includes('Rust')", 5000, "search filtered");
  await cdp.shot("02-library-search.png");
  await cdp.typeInto("#library-search-input", "不存在的书");
  await cdp.waitFor("document.querySelector('.search-empty') !== null", 5000, "no results state");
  check((await cdp.eval("document.querySelector('.search-empty').innerText")).includes("没有找到这本书"), "search empty copy");
  await cdp.shot("03-library-search-empty.png");
  await cdp.click(".search-cancel");
  await cdp.waitFor("document.querySelectorAll('.book-row').length === 3 && !document.querySelector('#library-search-input')", 5000, "search closed");

  // Open the first book and wait for the reader first screen.
  await cdp.click(".book-row .book-row-main");
  await cdp.waitFor("!!document.querySelector('#reader-content [data-block]') && !document.querySelector('.reader-booting')", 10000, "reader loaded");
  await sleep(450);
  const readerBlocks = await cdp.eval("document.querySelectorAll('#reader-content [data-block]').length");
  check(readerBlocks >= 10, "reader renders blocks", `blocks=${readerBlocks}`);
  check(!(await cdp.eval("!!document.querySelector('.reader-topbar')")), "toolbars hidden on open");
  check((await cdp.eval("document.querySelector('#reader-content [data-block=\"8\"] .image-placeholder-note')?.textContent || ''")).includes("远程图片未加载"), "remote image is an offline placeholder");
  await cdp.shot("04-reader-open.png");

  // Tap plain body to show tools and check single progress indicator.
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('.reader-topbar') && !!document.querySelector('.reader-bottombar')");
  await sleep(250);
  check((await cdp.eval("document.querySelector('.reader-title').textContent.trim()")) === "江南日记", "reader toolbar title");
  const initialPercent = await cdp.eval("document.querySelector('.reader-progress-center').textContent.trim()");
  check(/^\d+%$/.test(initialPercent), "toolbar percent is a single value", initialPercent);
  await cdp.shot("05-reader-tools.png");

  // Layout panel: live preview, font size change, persistence, restore default.
  await cdp.click("#reader-layout-button");
  await cdp.waitFor("!!document.querySelector('.layout-sheet')");
  check(await cdp.eval("!!document.querySelector('.layout-preview-text')"), "layout has real text preview");
  await sleep(220);
  await cdp.shot("06-layout-panel.png");
  await cdp.eval("Array.from(document.querySelectorAll('.theme-option')).find(el => el.textContent.trim() === '夜间').click()");
  await cdp.waitFor("document.documentElement.dataset.theme === 'night'", 3000, "night theme applies");
  check((await cdp.eval("getComputedStyle(document.body).backgroundColor")) === "rgb(22, 25, 24)", "night theme background applies");
  await sleep(260);
  await cdp.shot("06b-layout-night.png");
  await cdp.eval("Array.from(document.querySelectorAll('.theme-option')).find(el => el.textContent.trim() === '跟随').click()");
  await cdp.waitFor("document.documentElement.dataset.theme !== 'night'", 3000, "system theme restored");
  await sleep(160);
  await cdp.click('.step-btn[aria-label="增大字号"]');
  await sleep(260);
  await cdp.click('.step-btn[aria-label="增大字号"]');
  await sleep(420);
  check((await cdp.eval("getComputedStyle(document.documentElement).getPropertyValue('--font-size').trim()")) === "21px", "font size applies live");
  check((await cdp.eval("JSON.parse(localStorage.getItem('shiye_mock_prefs')).fontSize")) === 21, "font size persisted through save_settings");
  check(await cdp.eval("!!document.querySelector('.layout-sheet')"), "layout panel remains open after changes");
  await cdp.shot("07-layout-changed.png");
  await cdp.click(".layout-footer .btn-primary");
  await cdp.waitFor("!document.querySelector('.layout-sheet')");
  check(await cdp.eval("document.querySelector('#reader-toc-button') !== null"), "tools remain visible after closing sheet");

  // TOC: loaded lazily, active item highlighted, jump closes panel.
  await cdp.click("#reader-toc-button");
  await cdp.waitFor("document.querySelectorAll('.toc-item').length === 5", 6000, "toc items loaded");
  await sleep(230);
  const tocTitles = await cdp.eval("Array.from(document.querySelectorAll('.toc-item-title')).map(e => e.textContent)");
  check(tocTitles.join("|") === "第一章 清晨|间章 桥头的灯|第二章 雨后的石桥|第三章 归途|附注 小船", "toc titles and order", tocTitles.join("|"));
  const activeBefore = await cdp.eval("document.querySelector('.toc-item.active .toc-item-title')?.textContent || ''");
  check(activeBefore === "第一章 清晨", "current toc entry is highlighted", activeBefore);
  await cdp.shot("08-toc-panel.png");
  await cdp.eval("Array.from(document.querySelectorAll('.toc-item')).find(el => el.textContent.includes('第二章 雨后的石桥')).click()");
  await cdp.waitFor("!document.querySelector('.toc-sheet') && !!document.querySelector('#reader-content [data-block=\"24\"]')", 7000, "toc jump");
  await sleep(550);
  const afterJump = await cdp.eval(`(() => {
    const block = document.querySelector('#reader-content [data-block="24"]');
    const rect = block.getBoundingClientRect();
    return { top: rect.top, text: block.textContent, percent: document.querySelector('.reader-progress-center')?.textContent };
  })()`);
  check(afterJump.top > -40 && afterJump.top < 200, "toc target is near reading top", JSON.stringify(afterJump));
  check(afterJump.text.includes("第二章 雨后的石桥"), "toc jump landed on chapter heading");
  check(!(await cdp.eval("!!document.querySelector('.reader-topbar')")), "tools hide after toc jump");
  await sleep(800);
  await cdp.shot("09-after-toc-jump.png");

  // Prefetched image resource from the current chunk.
  await cdp.waitFor("!!document.querySelector('#reader-content [data-block=\"28\"] img.reader-image')", 5000, "chunk image rendered");
  await sleep(350);
  const imgInfo = await cdp.eval(`(() => { const img = document.querySelector('#reader-content [data-block="28"] img.reader-image'); return img ? { complete: img.complete, width: img.naturalWidth, src: img.src.slice(0,5) } : null; })()`);
  check(imgInfo && imgInfo.complete && imgInfo.width > 0 && imgInfo.src === "blob:", "validated image renders via blob URL", JSON.stringify(imgInfo));

  // Scroll to load the next chunks and later click a link to test return point.
  for (let i = 0; i < 4; i++) {
    await cdp.eval("window.scrollTo(0, document.documentElement.scrollHeight)");
    await sleep(420);
  }
  const loadedBlocks = await cdp.eval("document.querySelectorAll('#reader-content [data-block]').length");
  check(loadedBlocks > 24, "continuous scroll loads adjacent chunks", `blocks=${loadedBlocks}`);
  await cdp.eval("window.scrollTo(0, 0)");
  await sleep(380);
  const anchorBeforeLink = await cdp.eval(`(() => {
    const visible = Array.from(document.querySelectorAll('#reader-content [data-block]')).find(el => el.getBoundingClientRect().top >= 0);
    return visible ? { blockNo: Number(visible.dataset.block), top: Math.round(visible.getBoundingClientRect().top) } : null;
  })()`);
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-content .inline-link')", 5000, "tools visible and link rendered");
  await cdp.eval("document.querySelector('#reader-content .inline-link').click()");
  await cdp.waitFor("!!document.querySelector('.return-pill')", 7000, "return point saved and jump finished");
  await cdp
    .waitFor(`(() => { const b = document.querySelector('#reader-content [data-block="24"]'); if (!b) return false; const t = b.getBoundingClientRect().top; return t > -40 && t < 200; })()`, 5000, "inline link target settles near reading top")
    .catch(() => false);
  await sleep(250);
  const jumpedAgain = await cdp.eval(`(() => { const b = document.querySelector('#reader-content [data-block="24"]'); const r = b.getBoundingClientRect(); return { top: r.top, pill: document.querySelector('.return-pill')?.textContent.trim() }; })()`);
  if (!(jumpedAgain.top > -40 && jumpedAgain.top < 200)) {
    console.log("inline jump diagnostic:", await cdp.eval(`JSON.stringify({
      scrollY: Math.round(scrollY),
      height: document.documentElement.scrollHeight,
      tops: [12, 24, 36].map(n => [n, document.querySelector('#reader-content [data-block="' + n + '"]')?.getBoundingClientRect().top ?? null]),
      chunks: Array.from(document.querySelectorAll('#reader-content .chunk')).map(el => el.dataset.chunk),
      calls: (window.__mockCalls || []).slice(-10).map(c => ({ cmd: c.cmd, chunk: c.args?.chunkNo, block: c.args?.locator?.blockNo, offset: c.args?.locator?.offsetUtf16, seq: c.args?.sequence }))
    })`));
  }
  check(jumpedAgain.top > -40 && jumpedAgain.top < 200, "inline link jump relocated target", JSON.stringify(jumpedAgain));
  check(jumpedAgain.pill === "回到刚才", "return pill is available", jumpedAgain.pill);
  await cdp.shot("10-return-point.png");
  await cdp.click(".return-pill");
  await cdp.waitFor("!document.querySelector('.return-pill')", 6000, "returned to previous position");
  await sleep(1000);
  const returnedAnchor = await cdp.eval(`(() => {
    const visible = Array.from(document.querySelectorAll('#reader-content [data-block]')).find(el => el.getBoundingClientRect().top >= 0);
    return visible ? { blockNo: Number(visible.dataset.block), top: Math.round(visible.getBoundingClientRect().top) } : null;
  })()`);
  check(anchorBeforeLink && returnedAnchor && returnedAnchor.blockNo === anchorBeforeLink.blockNo && returnedAnchor.top >= 0 && returnedAnchor.top < 200, "return restores the previous visible block", `${JSON.stringify(anchorBeforeLink)} -> ${JSON.stringify(returnedAnchor)}`);

  // Back to shelf; reading progress should survive and update the row.
  await sleep(800);
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-back-button')");
  await cdp.click("#reader-back-button");
  await cdp.waitFor("!!document.querySelector('.library-view') && document.querySelectorAll('.book-row').length === 3", 7000, "back to shelf");
  await sleep(420);
  const firstRow = await cdp.eval("document.querySelector('.book-row').innerText");
  check(firstRow.includes("江南日记"), "shelf row still first after reading");
  check(firstRow.includes("第一章 清晨") || firstRow.includes("第二章 雨后的石桥"), "shelf row shows saved chapter", firstRow.replace(/\n/g, " / "));
  check(await cdp.eval("!!document.querySelector('.book-row .progress-track')"), "read book keeps its progress bar");
  await cdp.shot("11-library-after-reading.png");
  console.log("position calls before reopen:", await cdp.eval(`JSON.stringify((window.__mockCalls || []).filter(c => ["save_position", "close_book", "open_book"].includes(c.cmd)).slice(-10).map(c => ({ cmd: c.cmd, block: c.args.locator?.blockNo ?? c.args.finalPosition?.blockNo ?? null })))`));

  // Re-open the same book: the saved sentence must be restored, not chapter 1.
  await cdp.click(".book-row .book-row-main");
  await cdp.waitFor("!!document.querySelector('#reader-content [data-block]') && !document.querySelector('.reader-booting')", 10000, "reopened reader loaded");
  await sleep(900);
  const reopened = await cdp.eval(`(() => {
    const visible = Array.from(document.querySelectorAll('#reader-content [data-block]')).find(el => el.getBoundingClientRect().top >= 0);
    return visible ? { blockNo: Number(visible.dataset.block), top: Math.round(visible.getBoundingClientRect().top) } : null;
  })()`);
  check(reopened && reopened.blockNo === 12 && reopened.top >= 0 && reopened.top < 200, "reopening restores the saved reading position", JSON.stringify(reopened));
  await cdp.shot("11b-reopened-reader.png");
  // The last paragraph of a chunk needs the following chunk for enough
  // scroll range to place the saved line at the top.
  const savedLine = await cdp.eval(`(() => {
    window.readerBridge.scrollToAnchor(23, 19, "top");
    return window.readerBridge.captureAnchor();
  })()`);
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-back-button')");
  await cdp.click("#reader-back-button");
  await cdp.waitFor("!!document.querySelector('.library-view') && document.querySelectorAll('.book-row').length === 3", 7000, "back to shelf after reopen");
  await sleep(300);

  // ---------- 1.1 Reading modes: EPUB paged layout, buttons, swipes ----------
  const scrollFrames = await cdp.reopenFrames();
  check(savedLine.blockNo === 23 && savedLine.offsetUtf16 > 0 &&
    scrollFrames.every(([block, offset]) => block === savedLine.blockNo && offset === savedLine.offsetUtf16),
    "scroll resume shows the saved line from the first visible frame", JSON.stringify({ savedLine, scrollFrames }));
  await cdp.eval('window.readerBridge.scrollToAnchor(12, 0, "top")');
  await sleep(500);
  const scrollAnchorBeforeMode = await cdp.eval("window.readerBridge.captureAnchor()");
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-layout-button')");
  await cdp.click("#reader-layout-button");
  await cdp.waitFor("!!document.querySelector('.layout-sheet')");
  check(await cdp.eval("!!document.querySelector('#reading-mode-scroll') && !!document.querySelector('#reading-mode-paged')"), "EPUB layout exposes reading mode choices");
  check((await cdp.eval("document.querySelector('#reading-mode-scroll').getAttribute('aria-pressed')")) === "true", "continuous scroll is the default reading mode");
  await sleep(180);
  await cdp.shot("22-layout-reading-mode.png");
  await cdp.click("#reading-mode-paged");
  await cdp.waitFor("!!document.querySelector('#reader-view.is-paged')", 5000, "paged layout applied");
  await cdp.waitFor("(() => { const s = window.readerBridge.pagedState(); return s && s.pageCount > 1; })()", 5000, "paged columns measured");
  await sleep(520);
  check((await cdp.eval("document.querySelector('#reading-mode-paged').getAttribute('aria-pressed')")) === "true", "paged mode selection updates in the open layout panel");
  check(await cdp.eval("!!document.querySelector('.layout-sheet')"), "layout panel stays open while switching reading mode");
  const pagedMetrics = await cdp.eval(`(() => {
    const content = document.querySelector('#reader-content');
    const scroll = document.querySelector('#reader-scroll');
    const cs = getComputedStyle(content);
    return { state: window.readerBridge.pagedState(), columnWidth: parseFloat(cs.columnWidth), scrollLeft: scroll.scrollLeft, scrollWidth: scroll.scrollWidth };
  })()`);
  check(pagedMetrics.columnWidth > 120 && pagedMetrics.scrollWidth > pagedMetrics.columnWidth, "CSS columns produce multiple real pages", JSON.stringify(pagedMetrics));
  const anchorKeptVisible = await cdp.eval(`(() => {
    const block = document.querySelector('#reader-content [data-block="${scrollAnchorBeforeMode.blockNo}"]');
    if (!block) return false;
    return Array.from(block.getClientRects()).some(r => r.right > 0 && r.left < innerWidth && r.bottom > 0 && r.top < innerHeight);
  })()`);
  check(anchorKeptVisible, "switching to paged keeps the previously read sentence visible");
  const pagedAnchor0 = await cdp.eval("window.readerBridge.pagedAnchor()");
  check(!!pagedAnchor0 && typeof pagedAnchor0.blockNo === "number", "paged page has a logical start anchor", JSON.stringify(pagedAnchor0));
  await cdp.shot("23-paged-with-layout.png");
  await cdp.click(".layout-footer .btn-primary");
  await cdp.waitFor("!document.querySelector('.layout-sheet')");
  await sleep(250);
  await cdp.shot("24-paged-reader.png");

  const beforeNext = await cdp.eval("window.readerBridge.pagedState()");
  check(await cdp.eval("!!document.querySelector('#reader-next-page') && !!document.querySelector('#reader-prev-page')"), "paged toolbar exposes previous and next page buttons");
  const nextLatency = await cdp.eval(`new Promise((resolve) => {
    const before = window.readerBridge.pagedState().pageIndex;
    const t0 = performance.now();
    document.querySelector('#reader-next-page').click();
    Promise.resolve().then(() => resolve({ before, after: window.readerBridge.pagedState().pageIndex, elapsed: performance.now() - t0 }));
  })`);
  console.log("page switch latency:", JSON.stringify(nextLatency));
  check(nextLatency && nextLatency.after === nextLatency.before + 1, "page switch is immediate (one microtask), without a 300-420 ms scroll animation", JSON.stringify(nextLatency));
  await cdp.waitFor(`(() => { const s = window.readerBridge.pagedState(); return s && s.pageIndex === ${beforeNext.pageIndex + 1}; })()`, 4000, "next page button turns one column");
  await sleep(500);
  const afterNextAnchor = await cdp.eval("window.readerBridge.pagedAnchor()");
  const anchorParity = await cdp.eval(`(() => {
    const fast = window.readerBridge.pagedAnchor();
    const slow = window.readerBridge._pagedAnchorFull();
    const t0 = performance.now();
    for (let i = 0; i < 10; i++) window.readerBridge.pagedAnchor();
    const fastAvg = (performance.now() - t0) / 10;
    const t1 = performance.now();
    window.readerBridge._pagedAnchorFull();
    const slowOnce = performance.now() - t1;
    return { fast, slow, fastAvg, slowOnce };
  })()`);
  console.log("anchor timing (ms):", JSON.stringify({ fastAvg: anchorParity.fastAvg, slowOnce: anchorParity.slowOnce }));
  check(anchorParity.fast.blockNo === anchorParity.slow.blockNo && anchorParity.fast.offsetUtf16 === anchorParity.slow.offsetUtf16, "fast caret anchor matches the exhaustive DOM scan", JSON.stringify(anchorParity));
  check(afterNextAnchor && (afterNextAnchor.blockNo !== pagedAnchor0.blockNo || afterNextAnchor.offsetUtf16 !== pagedAnchor0.offsetUtf16), "next page advances the logical anchor", JSON.stringify(afterNextAnchor));
  check((await cdp.eval("document.querySelectorAll('.reader-progress-center').length")) === 1, "paged toolbar still shows one book percentage");
  await cdp.shot("25-paged-next-page.png");
  await cdp.click("#reader-prev-page");
  await cdp.waitFor(`(() => { const s = window.readerBridge.pagedState(); return s && s.pageIndex === ${beforeNext.pageIndex}; })()`, 4000, "previous page button goes back one column");
  await sleep(500);
  const afterPrevAnchor = await cdp.eval("window.readerBridge.pagedAnchor()");
  check(afterPrevAnchor && afterPrevAnchor.blockNo === pagedAnchor0.blockNo && afterPrevAnchor.offsetUtf16 === pagedAnchor0.offsetUtf16, "left then right returns to the same page anchor", JSON.stringify(afterPrevAnchor));

  // Swipe left / right with synthetic pointer events. Only body text is a valid drag source.
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!document.querySelector('.reader-topbar')", 2000, "toolbars hidden before swipe");
  await sleep(160);
  async function swipe(dx) {
    return cdp.eval(`(() => {
      const target = Array.from(document.querySelectorAll('#reader-content .paragraph [data-offset]')).find(el => !el.closest('button, .inline-link, .footnote-ref'));
      if (!target) return false;
      const x = Math.round(innerWidth / 2);
      const y = Math.round(innerHeight / 2);
      const make = (type, px, py, buttons) => new PointerEvent(type, { bubbles: true, cancelable: true, pointerId: 71, pointerType: 'touch', isPrimary: true, button: 0, buttons, clientX: px, clientY: py });
      target.dispatchEvent(make('pointerdown', x, y, 1));
      target.dispatchEvent(make('pointermove', x + Math.round(${dx} * 0.55), y + 3, 1));
      target.dispatchEvent(make('pointerup', x + ${dx}, y + 5, 0));
      return true;
    })()`);
  }
  const beforeSwipe = await cdp.eval("window.readerBridge.pagedState()");
  check(await swipe(-180), "swipe gesture dispatched on body text");
  await cdp.waitFor(`(() => { const s = window.readerBridge.pagedState(); return s && s.pageIndex === ${beforeSwipe.pageIndex + 1}; })()`, 4000, "left swipe turns to next page");
  await sleep(650);
  check(!(await cdp.eval("!!document.querySelector('.reader-topbar')")), "confirmed swipe suppresses the synthetic click and keeps toolbars hidden");
  // Synthetic PointerEvents do not create a native click. Deliver the click
  // the browser would synthesize after the swipe and make sure it is eaten.
  check(await cdp.eval("(document.querySelector('#reader-scroll').click(), !document.querySelector('.reader-topbar'))"), "synthetic click after swipe is consumed without flashing tools");
  const afterSwipeAnchor = await cdp.eval("window.readerBridge.pagedAnchor()");
  check(afterSwipeAnchor && (afterSwipeAnchor.blockNo !== pagedAnchor0.blockNo || afterSwipeAnchor.offsetUtf16 !== pagedAnchor0.offsetUtf16), "swipe advances the page anchor", JSON.stringify(afterSwipeAnchor));
  await cdp.shot("26-paged-after-swipe.png");
  await swipe(180);
  await cdp.waitFor(`(() => { const s = window.readerBridge.pagedState(); return s && s.pageIndex === ${beforeSwipe.pageIndex}; })()`, 4000, "right swipe turns to previous page");
  await sleep(500);
  check(!(await cdp.eval("!!document.querySelector('.reader-topbar')")), "swipe keeps the toolbar hidden");
  check(await cdp.eval("(document.querySelector('#reader-scroll').click(), !document.querySelector('.reader-topbar'))"), "synthetic click after reverse swipe is consumed");
  console.log("paged anchor0:", JSON.stringify(pagedAnchor0), "after next:", JSON.stringify(afterNextAnchor), "percent:", await cdp.eval("document.querySelector('.reader-progress-center')?.textContent"));

  // Leave in paged mode and reopen: global mode and the page anchor must both persist.
  const pagedAnchorBeforeLeave = await cdp.eval("window.readerBridge.pagedAnchor()");
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-back-button')");
  await cdp.click("#reader-back-button");
  await cdp.waitFor("!!document.querySelector('.library-view') && document.querySelectorAll('.book-row').length === 3", 7000, "library after paged exit");
  await sleep(300);
  await cdp.click(".book-row .book-row-main");
  await cdp.waitFor("!!document.querySelector('#reader-content [data-block]') && !document.querySelector('.reader-booting')", 10000, "reopened reader loads in paged mode");
  await cdp.waitFor("!!document.querySelector('#reader-view.is-paged')", 5000, "reopened EPUB restores paged mode");
  await cdp.waitFor("(() => { const s = window.readerBridge.pagedState(); return s && s.pageCount > 1; })()", 5000, "reopened paged layout measured");
  await sleep(700);
  const reopenedPagedAnchor = await cdp.eval("window.readerBridge.pagedAnchor()");
  check(reopenedPagedAnchor && reopenedPagedAnchor.blockNo === pagedAnchorBeforeLeave.blockNo && reopenedPagedAnchor.offsetUtf16 === pagedAnchorBeforeLeave.offsetUtf16, "reopening restores the exact paged anchor", `${JSON.stringify(pagedAnchorBeforeLeave)} -> ${JSON.stringify(reopenedPagedAnchor)}`);
  await cdp.shot("27-paged-reopened.png");

  // Fresh paged open only has the anchor chunk loaded. Turning past its last
  // page must fetch the next main chunk exactly at the boundary and continue.
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-next-page')", 3000, "paged toolbar after reopen");
  let crossedChunkBoundary = false;
  for (let attempt = 0; attempt < 12; attempt++) {
    const pageBefore = await cdp.eval("window.readerBridge.pagedState()");
    await cdp.click("#reader-next-page");
    const advanced = await cdp
      .waitFor(`(() => { const s = window.readerBridge.pagedState(); return s && s.pageIndex === ${pageBefore.pageIndex + 1}; })()`, 4000, "paged page advances while seeking chunk boundary")
      .then(() => true)
      .catch(() => false);
    if (!advanced) break;
    await sleep(300);
    if ((await cdp.eval("document.querySelectorAll('#reader-content .chunk').length")) > 1) {
      crossedChunkBoundary = true;
      break;
    }
  }
  check(crossedChunkBoundary, "turning past the last loaded page fetches the next in-scope chunk");
  check(await cdp.eval("!!document.querySelector('#reader-content [data-block=\"24\"]')"), "cross-chunk paged content includes the next chapter blocks");
  await sleep(500);
  await cdp.shot("28-paged-cross-chunk.png");
  // Block 30 is a very long paragraph. Some page must start inside it at a
  // real line boundary rather than at a block boundary.
  let midParagraphAnchor = null;
  for (let attempt = 0; attempt < 12; attempt++) {
    const pageBeforeMid = await cdp.eval("window.readerBridge.pagedState()");
    await cdp.click("#reader-next-page");
    const advancedMid = await cdp
      .waitFor(`(() => { const s = window.readerBridge.pagedState(); return s && s.pageIndex === ${pageBeforeMid.pageIndex + 1}; })()`, 4000, "paged page advances into long paragraph")
      .then(() => true)
      .catch(() => false);
    if (!advancedMid) break;
    await sleep(280);
    const candidate = await cdp.eval("window.readerBridge.pagedAnchor()");
    if (candidate && candidate.blockNo === 30 && candidate.offsetUtf16 > 0) {
      midParagraphAnchor = candidate;
      break;
    }
  }
  check(!!midParagraphAnchor, "a page boundary splits a long paragraph inside the block", JSON.stringify(midParagraphAnchor));
  if (midParagraphAnchor) {
    const slowMid = await cdp.eval("window.readerBridge._pagedAnchorFull()");
    check(midParagraphAnchor.blockNo === slowMid.blockNo && midParagraphAnchor.offsetUtf16 === slowMid.offsetUtf16, "fast caret anchor matches full scan inside a split paragraph", `${JSON.stringify(midParagraphAnchor)} vs ${JSON.stringify(slowMid)}`);
  }
  if (midParagraphAnchor) await cdp.shot("29-paged-mid-paragraph.png");
  await sleep(400);

  // ---------- Chapter-heading pages must align and survive reopen ----------
  if (!(await cdp.eval("!!document.querySelector('#reader-toc-button')"))) await cdp.click("#reader-scroll");
  await cdp.click("#reader-toc-button");
  await cdp.waitFor("document.querySelectorAll('.toc-item').length === 5", 5000, "TOC opened from paged reading");
  await cdp.eval("Array.from(document.querySelectorAll('.toc-item')).find(el => el.textContent.includes('间章 桥头的灯')).click()");
  await cdp.waitFor("!document.querySelector('.toc-sheet') && !!document.querySelector('#reader-content [data-block=\"19\"]')", 6000, "paged TOC jump to mid-chunk chapter heading");
  await sleep(550);
  await cdp.waitFor("document.querySelectorAll('#reader-content .chunk').length > 1", 5000, "lookahead fills chapter heading page with the next chunk");
  async function pagedHeadingGeometry() {
    return cdp.eval(`(() => {
      const scroll = document.querySelector('#reader-scroll');
      const content = document.querySelector('#reader-content');
      const heading = content.querySelector('[data-block="19"]');
      const s = window.readerBridge.pagedState();
      const width = window.readerBridge.pagedContentWidth();
      const gap = parseFloat(getComputedStyle(scroll).getPropertyValue('--page-gap')) || 28;
      const step = width + gap;
      const expectedLeft = (scroll.clientWidth - width) / 2;
      const r = heading ? heading.getBoundingClientRect() : null;
      return { scrollLeft: scroll.scrollLeft, pageIndex: s ? s.pageIndex : null, pageCount: s ? s.pageCount : null, width, gap, step, expectedLeft, headingLeft: r ? r.left : null, headingTop: r ? r.top : null, headingRight: r ? r.right : null, headingBottom: r ? r.bottom : null, clientWidth: scroll.clientWidth, scrollWidth: scroll.scrollWidth, contentScrollWidth: content.scrollWidth };
    })()`);
  }
  async function checkHeadingGeometry(label, geometry) {
    console.log(label, JSON.stringify(geometry));
    check(geometry.pageIndex !== null && Math.abs(geometry.scrollLeft - geometry.pageIndex * geometry.step) < 1.2, `${label}: scrollLeft is an exact page multiple`, JSON.stringify(geometry));
    check(geometry.headingLeft !== null && Math.abs(geometry.headingLeft - geometry.expectedLeft) < 2, `${label}: heading starts at the page's left text edge (no previous-column sliver)`, JSON.stringify(geometry));
    check(geometry.headingTop !== null && geometry.headingTop > 0 && geometry.headingBottom < geometry.clientWidth + 600, `${label}: heading is visible in the page`, JSON.stringify(geometry));
  }
  const headingGeometry1 = await pagedHeadingGeometry();
  check(headingGeometry1.headingLeft !== null && headingGeometry1.headingTop >= 40 && headingGeometry1.headingTop < 200, "paged TOC jump places the chapter heading at the top of the page", JSON.stringify(headingGeometry1));
  await checkHeadingGeometry("heading page after TOC", headingGeometry1);
  const headingTail1 = await cdp.eval(`(() => { const b = document.querySelector('#reader-content [data-block="24"]'); if (!b) return null; const r = b.getBoundingClientRect(); return { top: r.top, bottom: r.bottom, visible: r.bottom > 0 && r.top < innerHeight && r.right > 0 && r.left < innerWidth }; })()`);
  check(!!headingTail1 && headingTail1.visible, "next-chunk chapter heading is already painted in the blank tail, without another page turn", JSON.stringify(headingTail1));
  await cdp.shot("30-paged-chapter-heading.png");

  // Save at the heading, return to the shelf, reopen: alignment must be identical.
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-back-button')", 3000, "toolbar visible at heading page");
  await cdp.click("#reader-back-button");
  await cdp.waitFor("!!document.querySelector('.library-view') && document.querySelectorAll('.book-row').length === 3", 7000, "library after heading page exit");
  await sleep(300);
  const headingFrames = await cdp.reopenFrames();
  check(headingFrames.every(([block, offset]) => block === 19 && offset === 0),
    "paged resume shows the saved column from the first visible frame", JSON.stringify(headingFrames));
  await cdp.waitFor("!!document.querySelector('#reader-view.is-paged')", 5000, "reopen heading page stays paged");
  await cdp.waitFor("(() => { const s = window.readerBridge.pagedState(); return s && s.pageCount > 0; })()", 5000, "reopen heading page measured");
  await sleep(700);
  await cdp.waitFor("document.querySelectorAll('#reader-content .chunk').length > 1", 5000, "lookahead fills reopened chapter heading page");
  const headingGeometry2 = await pagedHeadingGeometry();
  check(headingGeometry2.headingLeft !== null && headingGeometry2.headingTop >= 40 && headingGeometry2.headingTop < 200, "reopening at a chapter heading lands at the top of that page", JSON.stringify(headingGeometry2));
  await checkHeadingGeometry("heading page after reopen", headingGeometry2);
  const headingTail2 = await cdp.eval(`(() => { const b = document.querySelector('#reader-content [data-block="24"]'); if (!b) return null; const r = b.getBoundingClientRect(); return { top: r.top, bottom: r.bottom, visible: r.bottom > 0 && r.top < innerHeight && r.right > 0 && r.left < innerWidth }; })()`);
  check(!!headingTail2 && headingTail2.visible, "reopened chapter heading page is filled by the next chunk without another turn", JSON.stringify(headingTail2));
  await cdp.shot("31-paged-chapter-heading-reopened.png");
  const anchorBeforeSwitchBack = await cdp.eval("window.readerBridge.pagedAnchor()");

  // Switch back to scroll: the same sentence must remain in view, layout panel stays open.
  if (!(await cdp.eval("!!document.querySelector('#reader-layout-button')"))) await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-layout-button')");
  await cdp.click("#reader-layout-button");
  await cdp.waitFor("!!document.querySelector('.layout-sheet')");
  await cdp.click("#reading-mode-scroll");
  await cdp.waitFor("!document.querySelector('#reader-view.is-paged')", 5000, "scroll layout restored");
  await sleep(450);
  check(await cdp.eval("!!document.querySelector('.layout-sheet')"), "layout panel stays open when switching back to scroll");
  const scrollAgainVisible = await cdp.eval(`(() => {
    const block = document.querySelector('#reader-content [data-block="${anchorBeforeSwitchBack.blockNo}"]');
    if (!block) return false;
    const r = block.getBoundingClientRect();
    return r.bottom > 0 && r.top < innerHeight;
  })()`);
  check(scrollAgainVisible, "switching back to scroll keeps the previous paged sentence visible");
  await cdp.click(".layout-footer .btn-primary");
  await cdp.waitFor("!document.querySelector('.layout-sheet')");
  if (!(await cdp.eval("!!document.querySelector('#reader-back-button')"))) {
    await cdp.click("#reader-scroll");
  }
  await cdp.waitFor("!!document.querySelector('#reader-back-button')");
  await cdp.click("#reader-back-button");
  await cdp.waitFor("!!document.querySelector('.library-view') && document.querySelectorAll('.book-row').length === 3", 7000, "library after paged round trip");
  await sleep(300);

  // ---------- TXT shares paged mode; Markdown stays scroll and reset keeps it ----------
  await cdp.eval(`(() => { const row = Array.from(document.querySelectorAll('.book-row')).find(el => el.innerText.includes('山中来信')); row.querySelector('.book-row-main').click(); return true; })()`);
  await cdp.waitFor("!!document.querySelector('#reader-content [data-block]') && !document.querySelector('.reader-booting')", 10000, "TXT reader opened");
  await sleep(420);
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-layout-button')");
  await cdp.click("#reader-layout-button");
  await cdp.waitFor("!!document.querySelector('.layout-sheet')");
  check(await cdp.eval("!!document.querySelector('#reading-mode-paged')"), "TXT layout exposes reading mode choices");
  await cdp.click("#reading-mode-paged");
  await cdp.waitFor("!!document.querySelector('#reader-view.is-paged')", 5000, "TXT uses paged layout");
  await cdp.waitFor("(() => { const s = window.readerBridge.pagedState(); return s && s.pageCount > 1; })()", 5000, "TXT paged columns measured");
  await sleep(420);
  await cdp.click(".layout-footer .btn-primary");
  await cdp.waitFor("!document.querySelector('.layout-sheet')");
  await sleep(200);
  const txtBefore = await cdp.eval("window.readerBridge.pagedState()");
  const txtAnchor0 = await cdp.eval("window.readerBridge.pagedAnchor()");
  await cdp.click("#reader-next-page");
  await cdp.waitFor(`(() => { const s = window.readerBridge.pagedState(); return s && s.pageIndex === ${txtBefore.pageIndex + 1}; })()`, 4000, "TXT next page button works");
  await sleep(450);
  const txtAnchor1 = await cdp.eval("window.readerBridge.pagedAnchor()");
  check(txtAnchor1 && (txtAnchor1.blockNo !== txtAnchor0.blockNo || txtAnchor1.offsetUtf16 !== txtAnchor0.offsetUtf16), "TXT paged anchor advances with page turn", JSON.stringify(txtAnchor1));
  check((await cdp.eval("JSON.parse(localStorage.getItem('shiye_mock_prefs')).readingMode")) === "paged", "readingMode paged is persisted through save_settings");

  // Return from TXT in paged mode (toolbar still visible after the button turn).
  await cdp.click("#reader-back-button");
  await cdp.waitFor("!!document.querySelector('.library-view') && document.querySelectorAll('.book-row').length === 3", 7000, "library after TXT paged");
  await sleep(280);
  // Markdown must ignore the shared paged preference.
  await cdp.eval(`(() => { const row = Array.from(document.querySelectorAll('.book-row')).find(el => el.innerText.includes('Rust 学习笔记')); row.querySelector('.book-row-main').click(); return true; })()`);
  await cdp.waitFor("!!document.querySelector('#reader-content [data-block]') && !document.querySelector('.reader-booting')", 10000, "Markdown reader opened under paged global preference");
  await sleep(480);
  check(!(await cdp.eval("!!document.querySelector('#reader-view.is-paged')")), "Markdown stays in scroll layout even when the global preference is paged");
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-layout-button')");
  await cdp.click("#reader-layout-button");
  await cdp.waitFor("!!document.querySelector('.layout-sheet')");
  check(!(await cdp.eval("!!document.querySelector('#reading-mode-scroll') || !!document.querySelector('#reading-mode-paged')")), "Markdown layout hides the reading mode selector");
  await cdp.click(".layout-sheet .font-serif");
  await sleep(320);
  await cdp.click(".layout-footer .btn-secondary");
  await sleep(380);
  check((await cdp.eval("JSON.parse(localStorage.getItem('shiye_mock_prefs')).readingMode")) === "paged", "resetting Markdown typography preserves the shared paged mode");
  check((await cdp.eval("JSON.parse(localStorage.getItem('shiye_mock_prefs')).font")) === "system", "resetting Markdown typography restores its font default");
  check(await cdp.eval("!!document.querySelector('.layout-sheet')"), "layout panel stays open after Markdown reset");
  await cdp.click(".layout-footer .btn-primary");
  await cdp.waitFor("!document.querySelector('.layout-sheet')");
  if (!(await cdp.eval("!!document.querySelector('#reader-back-button')"))) await cdp.click("#reader-scroll");
  await cdp.click("#reader-back-button");
  await cdp.waitFor("!!document.querySelector('.library-view') && document.querySelectorAll('.book-row').length === 3", 7000, "library after Markdown override check");
  await sleep(280);
  // TXT still uses the untouched paged preference; then put the shared mode back to scroll for the import flow.
  await cdp.eval(`(() => { const row = Array.from(document.querySelectorAll('.book-row')).find(el => el.innerText.includes('山中来信')); row.querySelector('.book-row-main').click(); return true; })()`);
  await cdp.waitFor("!!document.querySelector('#reader-content [data-block]') && !document.querySelector('.reader-booting')", 10000, "TXT reopened to confirm shared mode");
  await cdp.waitFor("!!document.querySelector('#reader-view.is-paged')", 5000, "TXT still uses paged after Markdown reset");
  await sleep(500);
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-layout-button')");
  await cdp.click("#reader-layout-button");
  await cdp.waitFor("!!document.querySelector('.layout-sheet')");
  await cdp.click("#reading-mode-scroll");
  await cdp.waitFor("!document.querySelector('#reader-view.is-paged')", 5000, "TXT switched back to scroll");
  await sleep(360);
  await cdp.click(".layout-footer .btn-primary");
  await cdp.waitFor("!document.querySelector('.layout-sheet')");
  if (!(await cdp.eval("!!document.querySelector('#reader-back-button')"))) await cdp.click("#reader-scroll");
  await cdp.click("#reader-back-button");
  await cdp.waitFor("!!document.querySelector('.library-view') && document.querySelectorAll('.book-row').length === 3", 7000, "library before import flow");
  await sleep(300);

  // Import flow: preview dialog, encoding switch, progress, automatic open.
  await cdp.click("#library-import-btn");
  await cdp.waitFor("!!document.querySelector('.import-progress-card')", 5000, "import progress overlay");
  await sleep(350);
  await cdp.shot("12-import-progress.png");
  await cdp.waitFor("!!document.querySelector('.encoding-modal')", 5000, "encoding preview appears");
  await cdp.waitFor("!!document.querySelector('.preview-snippet-text') && !document.querySelector('.preview-loading')", 5000, "encoding snippet loaded");
  await sleep(280);
  const previewText = await cdp.eval("document.querySelector('.encoding-modal').innerText");
  check(previewText.includes("这段文字显示正常吗"), "encoding dialog title");
  check(previewText.includes("山城旧事"), "gb18030 preview displays readable Chinese", previewText.slice(0, 90));
  await cdp.shot("13-encoding-preview.png");
  await cdp.eval("Array.from(document.querySelectorAll('.chip')).find(el => el.textContent.trim() === 'UTF-8').click()");
  await cdp.waitFor("!document.querySelector('.preview-loading') && document.querySelector('.preview-snippet-text')?.textContent.includes('绗')", 5000, "utf-8 garbled preview");
  await sleep(220);
  await cdp.shot("14-encoding-switch.png");
  await cdp.eval("Array.from(document.querySelectorAll('.chip')).find(el => el.textContent.trim() === 'GB18030').click()");
  await cdp.waitFor("!document.querySelector('.preview-loading') && document.querySelector('.preview-snippet-text')?.textContent.includes('山城旧事')", 5000, "gb18030 selected again");
  await cdp.click("#encoding-confirm");
  await cdp.waitFor("!!document.querySelector('.import-progress-card')", 4000, "indexing progress shown");
  await sleep(450);
  await cdp.shot("15-import-indexing.png");
  await cdp.waitFor("!document.querySelector('.encoding-modal') && !document.querySelector('.import-progress-card') && document.querySelector('#reader-content [data-block]') && document.querySelector('#reader-content').innerText.includes('山城旧事')", 8000, "imported book opened automatically");
  await sleep(450);
  await cdp.shot("16-imported-reader.png");
  // Back to library and verify only the new book was added.
  await cdp.click("#reader-scroll");
  await cdp.waitFor("!!document.querySelector('#reader-back-button')");
  await cdp.click("#reader-back-button");
  await cdp.waitFor("!!document.querySelector('.library-view') && Array.from(document.querySelectorAll('.book-title')).some(el => el.textContent === '山城旧事')", 7000, "imported book on shelf");
  check((await cdp.eval("document.querySelectorAll('.book-row').length")) === 4, "import adds exactly one book");
  await sleep(300);
  await cdp.shot("17-library-imported.png");

  // Remove dialog defaults to cancel; remove only removes the private copy.
  const importedMore = await cdp.eval(`(() => {
    const row = Array.from(document.querySelectorAll('.book-row')).find(el => el.innerText.includes('山城旧事'));
    row.querySelector('.row-more').click();
    return true;
  })()`);
  await cdp.waitFor("!!document.querySelector('.menu-sheet')", 4000, "book menu opens");
  await sleep(220);
  await cdp.shot("18-book-menu.png");
  await cdp.click("#book-remove-action");
  await cdp.waitFor("!!document.querySelector('#remove-title')", 4000, "remove confirm opens");
  check((await cdp.eval("document.querySelector('#remove-copy').textContent")).includes("会删除本机副本和阅读进度，原文件保留"), "remove dialog uses exact warning copy");
  await sleep(160);
  check((await cdp.eval("document.activeElement?.id")) === "dialog-default", "remove dialog defaults focus to cancel");
  await sleep(220);
  await cdp.shot("19-remove-confirm.png");
  await cdp.click("#dialog-default");
  await cdp.waitFor("!document.querySelector('#remove-title')", 3000, "cancel closes dialog");
  check((await cdp.eval("document.querySelectorAll('.book-row').length")) === 4, "cancel keeps book");
  await cdp.eval(`(() => {
    const row = Array.from(document.querySelectorAll('.book-row')).find(el => el.innerText.includes('山城旧事'));
    row.querySelector('.row-more').click();
  })()`);
  await cdp.waitFor("!!document.querySelector('.menu-sheet')");
  await cdp.click("#book-remove-action");
  await cdp.waitFor("!!document.querySelector('#remove-title')");
  await cdp.click(".modal-layer .btn-danger");
  await cdp.waitFor("!document.querySelector('#remove-title') && document.querySelectorAll('.book-row').length === 3", 5000, "book removed");
  check(!(await cdp.eval("Array.from(document.querySelectorAll('.book-title')).some(el => el.textContent === '山城旧事')")), "removed book disappears from shelf");
  await sleep(350);
  await cdp.shot("20-library-after-remove.png");

  // Empty shelf uses a local illustration copied by Trunk (regression for 404).
  await cdp.send("Page.navigate", { url: `http://127.0.0.1:${PORT}/?empty=1` });
  await cdp.waitFor("!!document.querySelector('.empty-state') && document.querySelectorAll('.book-row').length === 0", 10000, "empty shelf rendered");
  await sleep(350);
  const emptyArt = await cdp.eval(`(() => { const img = document.querySelector('.empty-art'); return img ? { complete: img.complete, width: img.naturalWidth, height: img.naturalHeight } : null; })()`);
  check(emptyArt && emptyArt.complete && emptyArt.width > 0, "empty shelf illustration loads", JSON.stringify(emptyArt));
  check((await cdp.eval("document.querySelector('.empty-title').textContent")).includes("还没有书。导入一本，随时接着读。"), "empty shelf explains how to start");
  await cdp.shot("21-empty-shelf.png");

  const pageErrors = cdp.events.filter(
    (event) =>
      event.method === "Runtime.exceptionThrown" ||
      (event.method === "Runtime.consoleAPICalled" && event.params.type === "error") ||
      (event.method === "Log.entryAdded" && event.params.entry.level === "error" && !String(event.params.entry.url || "").includes("favicon")),
  );
  if (pageErrors.length) {
    console.error("BROWSER ERRORS:", JSON.stringify(pageErrors.slice(0, 5), null, 2).slice(0, 4000));
  }
  check(pageErrors.length === 0, "no uncaught browser errors during E2E", `count=${pageErrors.length}`);
  fs.writeFileSync(
    path.join(SHOTS, "e2e-report.json"),
    JSON.stringify({ when: new Date().toISOString(), checks, passed: checks.filter((c) => c.ok).length, failed: failures }, null, 2),
  );
  console.log(`\nE2E RESULT: ${checks.length - failures}/${checks.length} checks passed`);
  exitCode = failures ? 1 : 0;
} catch (error) {
  console.error("E2E CRASH:", error);
  try {
    if (cdp) await cdp.shot("e2e-crash.png");
    if (cdp) {
      try {
        const calls = await cdp.eval("JSON.stringify((window.__mockCalls || []).slice(-18).map(c => ({cmd:c.cmd,args:c.args,t:c.t})))");
        console.error("mock calls:", calls);
        if (await cdp.eval("!!document.querySelector('.search-clear')")) {
          await cdp.eval("document.querySelector('.search-clear').click()");
          await sleep(650);
          console.error("after clear click calls:", await cdp.eval("JSON.stringify((window.__mockCalls || []).slice(-8))"));
          console.error("after clear click input:", await cdp.eval("document.querySelector('#library-search-input')?.value"));
        }
        const queryState = await cdp.eval("JSON.stringify({rows: document.querySelectorAll('.book-row').length, input: document.querySelector('#library-search-input')?.value, text: document.querySelector('.library-main')?.innerText.slice(0,160)})");
        console.error("dom state:", queryState);
        console.error("trusted input events observed by plain listener:", await cdp.eval("window.__trustedInputSeen"));
      } catch (diagError) {
        console.error("diag failed:", String(diagError));
      }
      const errs = cdp.events.filter((e) => e.method === "Runtime.exceptionThrown" || e.method === "Runtime.consoleAPICalled");
      console.error("browser events:", JSON.stringify(errs.slice(-6), null, 2).slice(0, 4500));
    }
  } catch {}
  exitCode = 2;
} finally {
  try {
    chrome.kill();
  } catch {}
  server.close();
  await sleep(250);
  try {
    fs.rmSync(profile, { recursive: true, force: true });
  } catch {}
}
process.exit(exitCode);
