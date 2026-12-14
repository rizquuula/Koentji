// This server only knows the static preview files. No API routes or proxy.
import { readFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { extname } from 'node:path';

const port = Number(process.env.MOCK_PORT || 17431);
const pages = new Set(['/', '/dashboard', '/keys', '/analytics', '/subscriptions',
  '/limits-interval', '/login', '/quickstart', '/about', '/terms', '/privacy']);
const types = {
  '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.wasm': 'application/wasm',
  '.css': 'text/css', '.woff2': 'font/woff2', '.svg': 'image/svg+xml',
};
const files = new Map([
  'index.html', 'app.css', 'start.js', 'koentji.js', 'koentji_bg.wasm', 'chart.umd.js',
  'assets/koentji.svg', 'assets/fonts/inter-latin.woff2', 'assets/js/appearance.js',
  'assets/js/charts.js', 'assets/js/analytics_charts.js',
].map(name => ['/' + name, readFileSync(new URL(name, import.meta.url))]));

createServer((req, res) => {
  if (!['GET', 'HEAD'].includes(req.method)) return res.writeHead(405).end();
  const path = req.url.split('?')[0];
  if (path === '/docs' || path === '/docs/') {
    return res.writeHead(302, { Location: '/quickstart?view=dto' }).end();
  }
  const file = pages.has(path) ? '/index.html' : path;
  if (!files.has(file)) return res.writeHead(404).end();
  res.writeHead(200, {
    'Content-Type': types[extname(file)],
    'Cache-Control': 'no-cache',
    'Content-Security-Policy': "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; form-action 'none'; frame-ancestors 'none'",
  });
  res.end(files.get(file));
}).listen(port, '127.0.0.1', () => {
  console.log(`Koentji mock preview at http://127.0.0.1:${port}/dashboard · Press Ctrl+C to stop`);
});
