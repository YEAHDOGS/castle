// Builds the box daemon (castled) and puts it where the desktop app bundles it from:
// src-tauri/binaries/castled-<target triple>[.exe]. Run before `tauri dev` or `tauri build`.
// The daemon's source is castled/ at the top of this repo (or in CASTLE_REPO, a checkout, if set).
// It also stages Castle's clonewars folder in src-tauri/binaries/clonewars, which the Windows and
// Linux builds ship for Automation Stable on the computer itself: only the files git tracks, so
// a .env or a program dropped into the folder on this computer never ends up in an installer.
// Usage: node scripts/daemon.js
import { execFileSync } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, rmSync } from 'node:fs';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = fileURLToPath(new URL('..', import.meta.url));
const CASTLE_REPO = resolve(process.env.CASTLE_REPO || join(ROOT, '..'));
const DAEMON_DIR = join(CASTLE_REPO, 'castled');
const OUT_DIR = join(ROOT, 'src-tauri', 'binaries');
const EXE = process.platform === 'win32' ? '.exe' : '';

if (!existsSync(join(DAEMON_DIR, 'Cargo.toml'))) {
  throw new Error(`No castled source at ${DAEMON_DIR}. Set CASTLE_REPO to a checkout that has it.`);
}

const triple = /host: (\S+)/.exec(execFileSync('rustc', ['-vV'], { encoding: 'utf8' }))?.[1];
if (!triple) throw new Error('Could not read the target triple from rustc -vV');

execFileSync('cargo', ['build', '--release'], { cwd: DAEMON_DIR, stdio: 'inherit' });
mkdirSync(OUT_DIR, { recursive: true });
const out = join(OUT_DIR, `castled-${triple}${EXE}`);
copyFileSync(join(DAEMON_DIR, 'target', 'release', `castled${EXE}`), out);
console.log(`daemon -> ${out}`);

const CLONEWARS = 'app/clonewars';
const CLONEWARS_OUT = join(OUT_DIR, 'clonewars');
const tracked = execFileSync('git', ['-C', CASTLE_REPO, 'ls-files', '-z', '--', CLONEWARS], { encoding: 'utf8' })
  .split('\0')
  .filter((file) => file && !file.startsWith(`${CLONEWARS}/scripts/wine-apps/`));
if (!tracked.some((file) => file === `${CLONEWARS}/start.ps1`)) throw new Error(`No clonewars folder tracked in ${CASTLE_REPO}`);
rmSync(CLONEWARS_OUT, { recursive: true, force: true });
for (const file of tracked) {
  const to = join(CLONEWARS_OUT, file.slice(CLONEWARS.length + 1));
  mkdirSync(dirname(to), { recursive: true });
  copyFileSync(join(CASTLE_REPO, file), to);
}
console.log(`clonewars (${tracked.length} files) -> ${CLONEWARS_OUT}`);
