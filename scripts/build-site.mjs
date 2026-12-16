#!/usr/bin/env node
// Builds castle.dogs.red in one folder: the landing page (landing/) at the top, the public,
// read-only demo of the app (app/, `npm run build:showcase`) under demo/, and the app itself
// (`npm run build`) under static/shell/, the page self-hosted castles open with
// (accounts/lib/shell.js: a box that hosts itself never sends castle.dogs.red a page).
//
//   node scripts/build-site.mjs              build the demo and the app, then put the site together
//   node scripts/build-site.mjs --no-build   reuse app/dist-showcase and app/dist as they are
//
// The result is site-dist/ (not committed), to look at before you push. Nothing uploads it by
// hand: the Cloudflare Pages project "castle" is connected to the repo and runs this same build
// on every push, so a push to master is the deploy and other branches get preview addresses.

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, existsSync, rmSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { signingWorker } from '../accounts/lib/worker-build.js';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const app = join(root, 'app');
const landing = join(root, 'landing');
const showcase = join(app, 'dist-showcase');
const shell = join(app, 'dist');
const out = join(root, 'site-dist');

function fail(message) {
  console.error(`build-site: ${message}`);
  process.exit(1);
}

if (!process.argv.includes('--no-build')) {
  if (!existsSync(join(app, 'node_modules'))) fail('run `npm install` in app/ first');
  // npm is npm.cmd on Windows, which only a shell can start.
  const built = spawnSync('npm', ['run', 'build:showcase'], { cwd: app, stdio: 'inherit', shell: process.platform === 'win32' });
  if (built.status !== 0) fail('the showcase build failed');
  const plain = spawnSync('npm', ['run', 'build'], { cwd: app, stdio: 'inherit', shell: process.platform === 'win32' });
  if (plain.status !== 0) fail('the app build failed');
}
if (!existsSync(join(showcase, 'index.html'))) fail('app/dist-showcase is missing: build it first');
// A demo built without --mode showcase would look for its files at / and show a blank page.
if (!readFileSync(join(showcase, 'index.html'), 'utf8').includes('/demo/assets/')) fail('app/dist-showcase was not built for /demo/');
if (!existsSync(join(shell, 'index.html'))) fail('app/dist is missing: build it first');
if (!readFileSync(join(shell, 'index.html'), 'utf8').includes('"./assets/')) fail('app/dist was not built with relative paths');

rmSync(out, { recursive: true, force: true });
mkdirSync(out, { recursive: true });
cpSync(landing, out, { recursive: true });
cpSync(showcase, join(out, 'demo'), { recursive: true });
cpSync(shell, join(out, 'static', 'shell'), { recursive: true });
// What a browser signs in at a castle's door with (notes/zero-trust.md, "Devices"): this
// device's key, the entry page's script, and the worker that signs an app page's calls. The
// worker is one plain script: the key module with its `export`s taken off, then the worker.
const deviceKey = readFileSync(join(app, 'src', 'lib', 'device-key.js'), 'utf8');
writeFileSync(join(out, 'static', 'device-key.js'), deviceKey);
cpSync(join(root, 'accounts', 'lib', 'door-entry.js'), join(out, 'static', 'door-entry.js'));
cpSync(join(root, 'accounts', 'lib', 'door-next.js'), join(out, 'static', 'door-next.js'));
try {
  writeFileSync(join(out, 'static', 'device-worker.js'), signingWorker(deviceKey, readFileSync(join(root, 'accounts', 'lib', 'device-worker.js'), 'utf8')));
} catch (error) {
  fail(error.message);
}
// The self-host installer, at castle.dogs.red/install.sh (notes/self-host.md).
cpSync(join(root, 'scripts', 'install-castle.sh'), join(out, 'install.sh'));

// Browsers keep the landing page's own CSS and JS for hours (Cloudflare sends max-age=14400),
// so a deploy could pair new HTML with yesterday's stylesheet. Each page asks for them as
// name?v=<content hash> instead: a new file is a new address, an unchanged one stays cached.
for (const page of readdirSync(out).filter((f) => f.endsWith('.html'))) {
  const path = join(out, page);
  const html = readFileSync(path, 'utf8').replace(/(href|src)="\.\/([\w.-]+\.(?:css|js))"/g, (whole, attr, file) => {
    if (!existsSync(join(out, file))) return whole;
    const hash = createHash('sha256').update(readFileSync(join(out, file))).digest('hex').slice(0, 10);
    return `${attr}="./${file}?v=${hash}"`;
  });
  writeFileSync(path, html);
}

// Which addresses run the Pages Functions (functions/):
// Dynamic cloud routes (/account, /u/*, /sso-callback, /link, /claim, /pair, /new, /api/door/*, and
// /<castle>/*) are served by Pages Functions via `include: ['/*']`.
// The landing page (/), the static demo (/demo/*), and top-level static files stay excluded
// so they are served straight from Cloudflare's static edge with zero function invocations.
const ROUTE_RULES_MAX = 100;
const DYNAMIC_PREFIXES = new Set(['/account', '/u', '/sso-callback', '/link', '/claim', '/pair', '/new', '/api']);
const excluded = ['/'];
for (const entry of readdirSync(out, { withFileTypes: true })) {
  const base = `/${entry.name}`;
  if (DYNAMIC_PREFIXES.has(base)) fail(`static asset ${base} collides with a dynamic Pages Function route`);
  if (entry.isDirectory()) {
    excluded.push(base, `${base}/*`);
  } else {
    excluded.push(base);
    // Pages also serves page.html at /page.
    if (entry.name.endsWith('.html') && entry.name !== 'index.html') {
      const bare = `/${entry.name.slice(0, -5)}`;
      if (!DYNAMIC_PREFIXES.has(bare)) excluded.push(bare);
    }
  }
}
if (excluded.length + 3 > ROUTE_RULES_MAX) fail('too many top-level files for _routes.json');
writeFileSync(join(out, '_routes.json'), JSON.stringify({ version: 1, include: ['/*'], exclude: excluded }, null, 2));

console.log(`build-site: ${out} is ready (landing at /, the demo at /demo/)`);
console.log('deploy:     push to master (Cloudflare Pages builds it from git)');
