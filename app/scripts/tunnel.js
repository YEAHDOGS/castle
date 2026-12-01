// Builds the tunnel helper (castle-tunnel, Go) and puts it where the desktop app bundles it
// from: src-tauri/binaries/castle-tunnel-<target triple>[.exe]. Run before `tauri dev` or
// `tauri build`, like scripts/daemon.js. Needs Go (the version in tunnel/go.mod).
// The source is tunnel/ at the top of this repo (or in CASTLE_REPO, a checkout, if set).
// Usage: node scripts/tunnel.js
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = fileURLToPath(new URL('..', import.meta.url));
const CASTLE_REPO = resolve(process.env.CASTLE_REPO || join(ROOT, '..'));
const TUNNEL_DIR = join(CASTLE_REPO, 'tunnel');
const OUT_DIR = join(ROOT, 'src-tauri', 'binaries');
const EXE = process.platform === 'win32' ? '.exe' : '';

if (!existsSync(join(TUNNEL_DIR, 'go.mod'))) {
  throw new Error(`No tunnel source at ${TUNNEL_DIR}. Set CASTLE_REPO to a checkout that has it.`);
}

// Named for the Rust target the app is built for, which is the machine's own (as daemon.js).
const triple = /host: (\S+)/.exec(execFileSync('rustc', ['-vV'], { encoding: 'utf8' }))?.[1];
if (!triple) throw new Error('Could not read the target triple from rustc -vV');

mkdirSync(OUT_DIR, { recursive: true });
const out = join(OUT_DIR, `castle-tunnel-${triple}${EXE}`);
execFileSync('go', ['build', '-trimpath', '-buildvcs=false', '-ldflags=-s -w', '-o', out, '.'], {
  cwd: TUNNEL_DIR,
  stdio: 'inherit',
  env: { ...process.env, CGO_ENABLED: '0' },
});
console.log(`tunnel -> ${out}`);
