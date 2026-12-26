// A tiny localhost crates.io mirror for build hosts where Cargo's native TLS
// backend cannot access HTTPS directly. Cargo talks plain HTTP to this process;
// this process downloads from crates.io through Node's proxy-aware fetch.
//
// Run: NODE_USE_ENV_PROXY=1 HTTPS_PROXY=http://127.0.0.1:7890 \
//      node tools/crates-proxy.mjs
import http from "node:http";
import { createHash } from "node:crypto";
import { mkdir, readFile, rename, stat, writeFile } from "node:fs/promises";
import path from "node:path";

const port = Number(process.env.CRATES_PROXY_PORT || 18765);
const cacheRoot = path.resolve(process.cwd(), ".cache", "crates-mirror");
const indexCache = path.join(cacheRoot, "index");
const crateCache = path.join(cacheRoot, "crates");
await mkdir(indexCache, { recursive: true });
await mkdir(crateCache, { recursive: true });

const log = (...args) => console.error(new Date().toISOString(), ...args);
const pending = new Map();

function cacheName(value) {
  return createHash("sha1").update(value).digest("hex");
}

async function cachedFetch(cachePath, upstream) {
  try {
    return await readFile(cachePath);
  } catch {}
  if (pending.has(cachePath)) return pending.get(cachePath);
  const job = (async () => {
    let lastError;
    for (let attempt = 1; attempt <= 8; attempt++) {
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), 60_000);
      try {
        const response = await fetch(upstream, {
          signal: controller.signal,
          headers: { "user-agent": "reader-cargo-mirror/1.0" },
        });
        clearTimeout(timer);
        if (response.status === 404 || response.status === 410) {
          const error = new Error(`upstream ${response.status} for ${upstream}`);
          error.permanent = true;
          throw error;
        }
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        const bytes = Buffer.from(await response.arrayBuffer());
        const temporary = `${cachePath}.${process.pid}.${Date.now()}.tmp`;
        await writeFile(temporary, bytes);
        await rename(temporary, cachePath);
        return bytes;
      } catch (error) {
        clearTimeout(timer);
        if (error.permanent) throw error;
        lastError = error;
        log(`retry ${attempt}/8 ${upstream}: ${error.message}`);
        await new Promise((resolve) => setTimeout(resolve, 500 * attempt));
      }
    }
    throw lastError;
  })();
  pending.set(cachePath, job);
  try {
    return await job;
  } finally {
    pending.delete(cachePath);
  }
}

const server = http.createServer(async (request, response) => {
  try {
    const url = new URL(request.url, `http://127.0.0.1:${port}`);
    if (url.pathname === "/health") {
      response.writeHead(200, { "content-type": "text/plain" });
      response.end("ok");
      return;
    }
    if (url.pathname === "/index/config.json") {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(
        JSON.stringify({
          dl: `http://127.0.0.1:${port}/api/v1/crates/{crate}/{version}/download`,
          api: `http://127.0.0.1:${port}`,
        }),
      );
      return;
    }
    const download = url.pathname.match(/^\/api\/v1\/crates\/([^/]+)\/([^/]+)\/download$/);
    if (download) {
      const crateName = decodeURIComponent(download[1]);
      const version = decodeURIComponent(download[2]);
      const file = `${crateName}-${version}.crate`;
      const cachePath = path.join(crateCache, file);
      const upstream = `https://static.crates.io/crates/${encodeURIComponent(crateName)}/${encodeURIComponent(file)}`;
      const bytes = await cachedFetch(cachePath, upstream);
      response.writeHead(200, {
        "content-type": "application/octet-stream",
        "content-length": String(bytes.length),
      });
      response.end(bytes);
      return;
    }
    if (/^\/index\/[0-9a-z_-]+\/[0-9a-z_-]+(?:\/[0-9a-z_-]+)?$/.test(url.pathname) || url.pathname === "/index/config.json") {
      const relative = url.pathname.slice("/index/".length);
      const cachePath = path.join(indexCache, cacheName(relative));
      const upstream = `https://index.crates.io/${relative}`;
      const bytes = await cachedFetch(cachePath, upstream);
      response.writeHead(200, { "content-type": "text/plain; charset=utf-8" });
      response.end(bytes);
      return;
    }
    response.writeHead(404, { "content-type": "text/plain" });
    response.end("not found");
  } catch (error) {
    log(`error ${request.url}: ${error.message}`);
    response.writeHead(502, { "content-type": "text/plain" });
    response.end(String(error.message));
  }
});

server.listen(port, "127.0.0.1", () => {
  log(`crates mirror listening on http://127.0.0.1:${port}/index/ (cache: ${cacheRoot})`);
});
