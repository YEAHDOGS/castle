// Themes: Castle's colours, picked from a few ready-made sets and then changed one by one,
// as T3 Code does it. Kept on this device (prefs), and applied by setting the colour
// tokens app.css defines (@theme) on the page itself, so every part of the app follows:
// a button, a ring, a glow, the corners of a panel.
//
// A theme names four colours:
//   accent  the voice: buttons, the selected thing, warnings      (--color-chiral)
//   second  the data: links, the box, live readings                (--color-bridge)
//   ground  the canvas behind everything                           (--color-void)
//   panel   solid panels, menus, bars                              (--color-panel-solid)
// Text stays white: every theme is a dark one.

import { prefs } from './prefs.svelte.js';

const THEME_KEY = 'look.theme';
const COLORS_KEY = 'look.themeColors';
export const DEFAULT_THEME = 'castle';
export const COLOR_PARTS = [
  { id: 'accent', label: 'Accent', help: 'Buttons, what is picked, warnings' },
  { id: 'second', label: 'Second colour', help: 'Links, the box, live readings' },
  { id: 'ground', label: 'Background', help: 'Behind everything' },
  { id: 'panel', label: 'Panels', help: 'Menus, bars and solid panels' },
];

export const THEMES = [
  { id: 'castle', name: 'Castle', colors: { accent: '#ff6a00', second: '#00d7ff', ground: '#050508', panel: '#0b0d11' } },
  { id: 'midnight', name: 'Midnight', colors: { accent: '#8b93ff', second: '#3fe0c5', ground: '#04060f', panel: '#0a0e1c' } },
  { id: 'forest', name: 'Forest', colors: { accent: '#9be15d', second: '#ffc857', ground: '#040805', panel: '#0a110b' } },
  { id: 'ember', name: 'Ember', colors: { accent: '#ff4040', second: '#ffb000', ground: '#0a0404', panel: '#140a0a' } },
  { id: 'rose', name: 'Rose', colors: { accent: '#ff5fa2', second: '#b28dff', ground: '#0a0508', panel: '#140b11' } },
  { id: 'ocean', name: 'Ocean', colors: { accent: '#19b8ff', second: '#28f0a8', ground: '#020a10', panel: '#06121b' } },
  { id: 'mono', name: 'Mono', colors: { accent: '#e6e6e6', second: '#9aa4b2', ground: '#050505', panel: '#0e0e0e' } },
];

const HEX = /^#[0-9a-f]{6}$/i;

/** The ready-made theme picked on this device. */
export function currentTheme() {
  return THEMES.find((t) => t.id === prefs.get(THEME_KEY)) || THEMES[0];
}

/** The colours changed by hand on top of it: { accent?, second?, ground?, panel? }. */
export function customColors() {
  const saved = prefs.get(COLORS_KEY);
  if (!saved || typeof saved !== 'object') return {};
  return Object.fromEntries(Object.entries(saved).filter(([k, v]) => COLOR_PARTS.some((p) => p.id === k) && HEX.test(v)));
}

/** The four colours in use now. */
export function themeColors() {
  return { ...currentTheme().colors, ...customColors() };
}

/** Picks a ready-made theme. Colours changed by hand are dropped with the old one. */
export function pickTheme(id) {
  if (!THEMES.some((t) => t.id === id)) return;
  prefs.set(COLORS_KEY, {});
  prefs.set(THEME_KEY, id);
  applyTheme();
}

/** Changes one colour; `null` puts the theme's own back. */
export function setColor(part, value) {
  const next = { ...customColors() };
  if (value && HEX.test(value)) next[part] = value.toLowerCase();
  else delete next[part];
  prefs.set(COLORS_KEY, next);
  applyTheme();
}

/** Puts the colours on the page. */
export function applyTheme() {
  if (typeof document === 'undefined') return;
  const c = themeColors();
  const root = document.documentElement.style;
  root.setProperty('--color-chiral', c.accent);
  root.setProperty('--color-bridge', c.second);
  root.setProperty('--color-void', c.ground);
  root.setProperty('--color-panel-solid', c.panel);
  root.setProperty('--color-panel', `color-mix(in srgb, ${c.panel} 72%, transparent)`);
  // The phone's own bars and the browser's address bar take the background.
  let meta = document.querySelector('meta[name="theme-color"]');
  if (!meta) {
    meta = document.createElement('meta');
    meta.name = 'theme-color';
    document.head.appendChild(meta);
  }
  meta.content = c.ground;
}
