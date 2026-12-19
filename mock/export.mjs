// Export a new, isolated static site from the browser-only build. Run after make mock-build.
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

const out = mkdtempSync('tmp/mock-static-');

// Only copy the files used by the preview, even if the build directory contains other files.
for (const file of [
  'app.css', 'chart.umd.js', 'koentji.js', 'koentji_bg.wasm',
  'assets/koentji.svg', 'assets/fonts/inter-latin.woff2', 'assets/fonts/inter-LICENSE.txt',
  'assets/js/appearance.js', 'assets/js/charts.js', 'assets/js/analytics_charts.js',
]) {
  mkdirSync(join(out, dirname(file)), { recursive: true });
  copyFileSync(join('tmp/mock', file), join(out, file));
}
copyFileSync('LICENSE', join(out, 'LICENSE.txt'));
copyFileSync('tmp/mock-deps/node_modules/chart.js/LICENSE.md', join(out, 'chart-LICENSE.txt'));
copyFileSync('tmp/mock-deps/node_modules/@kurkle/color/LICENSE.md', join(out, 'color-LICENSE.txt'));

// Static hosts commonly redirect /keys to /keys/. Normalize before the router reads the URL.
const startup = `const path = location.pathname.replace(/\\/$/, '');
if (path === '/docs') {
  history.replaceState(null, '', '/quickstart?view=dto');
} else {
  history.replaceState(null, '', (path || '/dashboard') + location.search + location.hash);
}
`;
writeFileSync(join(out, 'start.js'), startup + readFileSync('tmp/mock/start.js', 'utf8')
  .replace('Run make mock-build and refresh this page.', 'Refresh this page to try again.'));

const html = readFileSync('tmp/mock/index.html', 'utf8')
  .replace('<head>', `<head>
  <meta http-equiv="Content-Security-Policy" content="default-src 'self'; img-src 'self' data:; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; form-action 'none'; base-uri 'none'">
  <meta name="referrer" content="no-referrer">`)
  .replace('Local preview', 'Dashboard demo')
  .replace('Loading the local Koentji preview…', 'Loading Koentji with fictional data…');
for (const route of ['', 'dashboard', 'keys', 'analytics', 'subscriptions', 'limits-interval',
  'login', 'quickstart', 'docs', 'about', 'terms', 'privacy']) {
  mkdirSync(join(out, route), { recursive: true });
  writeFileSync(join(out, route, 'index.html'), html);
}
console.log(out);
