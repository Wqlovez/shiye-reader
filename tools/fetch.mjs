// Small resumable downloader used while setting up the local build toolchain.
// Usage: NODE_USE_ENV_PROXY=1 HTTPS_PROXY=http://127.0.0.1:7890 node tools/fetch.mjs <url> <dest>
import { createWriteStream } from "node:fs";
import { rename, stat } from "node:fs/promises";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";

const [url, dest] = process.argv.slice(2);
if (!url || !dest) {
  console.error("usage: fetch.mjs <url> <dest>");
  process.exit(2);
}

let existing = 0;
try {
  existing = (await stat(`${dest}.part`)).size;
} catch {}

for (let attempt = 1; attempt <= 12; attempt++) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 90_000);
  try {
    const headers = { "user-agent": "reader-build/1.0" };
    if (existing > 0) headers.range = `bytes=${existing}-`;
    const response = await fetch(url, { headers, signal: controller.signal });
    if (response.status === 416) {
      await rename(`${dest}.part`, dest);
      console.log(`already complete: ${dest}`);
      process.exit(0);
    }
    if (response.status === 404 || response.status === 403 || response.status === 401) {
      console.error(`permanent HTTP ${response.status}: ${url}`);
      process.exit(1);
    }
    if (!(response.ok && response.body)) throw new Error(`HTTP ${response.status}`);
    if (existing > 0 && response.status !== 206) existing = 0;
    const total = Number(response.headers.get("content-length") || 0) + existing;
    await pipeline(
      Readable.fromWeb(response.body),
      createWriteStream(`${dest}.part`, { flags: existing > 0 ? "a" : "w" }),
    );
    clearTimeout(timer);
    const size = (await stat(`${dest}.part`)).size;
    if (total > 0 && size < total) throw new Error(`short body ${size}/${total}`);
    await rename(`${dest}.part`, dest);
    console.log(`downloaded ${size} bytes -> ${dest}`);
    process.exit(0);
  } catch (error) {
    clearTimeout(timer);
    try {
      existing = (await stat(`${dest}.part`)).size;
    } catch {
      existing = 0;
    }
    console.error(`attempt ${attempt}/12 failed (${existing} bytes kept): ${error.message}`);
    await new Promise((resolve) => setTimeout(resolve, 1200 * attempt));
  }
}
console.error("download failed after retries");
process.exit(1);
