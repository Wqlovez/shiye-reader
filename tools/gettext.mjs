// Fetch a documentation page and print a compact text rendering.
const url = process.argv[2];
const needle = process.argv[3] || "";
const response = await fetch(url, { headers: { "user-agent": "Mozilla/5.0" } });
if (!response.ok) throw new Error(`HTTP ${response.status}`);
const html = await response.text();
const text = html
  .replace(/<script[\s\S]*?<\/script>/g, " ")
  .replace(/<style[\s\S]*?<\/style>/g, " ")
  .replace(/<pre[^>]*>/g, "\n```\n")
  .replace(/<\/pre>/g, "\n```\n")
  .replace(/<\/(p|h[1-6]|li|div|section)>/g, "\n")
  .replace(/<[^>]+>/g, " ")
  .replace(/&quot;/g, '"')
  .replace(/&#x27;|&#39;/g, "'")
  .replace(/&lt;/g, "<")
  .replace(/&gt;/g, ">")
  .replace(/&amp;/g, "&")
  .replace(/[ \t]+/g, " ")
  .replace(/\n\s*\n+/g, "\n");
const start = needle ? Math.max(0, text.indexOf(needle)) : 0;
console.log(text.slice(start, start + 18000));
