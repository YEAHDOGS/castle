// Shared words and helpers for the Deployments screens (castled/src/deployments.rs).

import { markdown, esc } from './markdown.js';

export const TARGET_LABEL = { android: 'Android phone', pc: 'PC', box: 'This box', '': 'Nothing in particular' };
export const TARGETS = [
  { id: 'android', label: 'An Android phone docked to the box' },
  { id: 'pc', label: 'A PC' },
  { id: 'box', label: 'This box' },
  { id: '', label: 'Nothing in particular' },
];
export const KIND_LABEL = { person: 'YOU', action: 'THE BOX', check: 'CHECK' };

export const STEP_LABEL = { waiting: 'WAITING', running: 'RUNNING', done: 'DONE', failed: 'FAILED', skipped: 'SKIPPED', interrupted: 'INTERRUPTED' };
export const STEP_TONE = {
  waiting: 'text-text-faint',
  running: 'text-chiral',
  done: 'text-live',
  failed: 'text-chiral',
  skipped: 'text-text-dim',
  interrupted: 'text-bridge',
};
export const RUN_LABEL = { active: 'IN PROGRESS', done: 'FINISHED', stopped: 'STOPPED' };
export const RUN_TONE = { active: 'text-chiral', done: 'text-live', stopped: 'text-text-faint' };

/** The catalog's own rule (deployments.rs, careful_by_catalog): these always need their own press. */
export function carefulByCatalog(action, params = {}) {
  if (action === 'android.uninstall' || action === 'android.disable') return true;
  if (action === 'android.reboot') return (params.to || 'system') !== 'system';
  return false;
}

export const isCareful = (step) => step.kind !== 'person' && (!!step.careful || carefulByCatalog(step.action, step.params));

/** A step's instructions as HTML. Links to the web open in a new tab; castle:section?view=x
    links are marked for the page to open that section itself. Anything else is plain text. */
export function stepHtml(text) {
  return markdown(text || '', {
    link({ href, inner }) {
      if (/^https:\/\//.test(href)) return `<a href="${esc(href)}" target="_blank" rel="noreferrer noopener">${inner}</a>`;
      const inApp = /^castle:([a-z]+)(?:\?view=([a-z-]+))?$/.exec(href);
      if (inApp) return `<a href="#" data-section="${esc(inApp[1])}" data-view="${esc(inApp[2] || '')}">${inner}</a>`;
      return inner;
    },
  });
}

/** Classes for Markdown from stepHtml, in the app's look. */
export const PROSE =
  'text-[14px] leading-relaxed text-text-dim [&_a]:text-bridge [&_a]:underline [&_code]:font-mono [&_code]:text-[12.5px] [&_code]:text-white [&_li]:mt-1 [&_ol]:list-decimal [&_ol]:pl-5 [&_p+p]:mt-2 [&_p+ul]:mt-2 [&_p+ol]:mt-2 [&_ul+p]:mt-2 [&_ol+p]:mt-2 [&_strong]:font-semibold [&_strong]:text-white [&_ul]:list-disc [&_ul]:pl-5 [&_pre]:my-2 [&_pre]:overflow-x-auto [&_pre]:border [&_pre]:border-hairline [&_pre]:bg-black/40 [&_pre]:p-3 [&_pre_code]:text-[12px]';

/** "3 min ago", "2 h ago", or a date. */
export function ago(ms) {
  if (!ms) return '';
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 60) return 'just now';
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  if (s < 86400) return `${Math.floor(s / 3600)} h ago`;
  return new Date(ms).toLocaleDateString();
}

/** A step's parameters in words, for the timeline: "com.a, com.b (+3)", "into the bootloader". */
export function paramWords(step, catalog) {
  const entry = catalog?.actions?.find((a) => a.id === step.action);
  const parts = [];
  for (const [name, value] of Object.entries(step.params || {})) {
    const p = entry?.params.find((x) => x.name === name);
    if (Array.isArray(value)) parts.push(value.length > 3 ? `${value.slice(0, 3).join(', ')} and ${value.length - 3} more` : value.join(', '));
    else if (p?.kind === 'choice') parts.push(`${p.label.toLowerCase()}: ${(p.choices.find((c) => c[0] === value) || [value, value])[1].toLowerCase()}`);
    else if (p?.kind === 'bool') parts.push(value ? p.label.toLowerCase() : `not ${p.label.toLowerCase()}`);
    else parts.push(`${p?.label.toLowerCase() || name}: ${value}`);
  }
  return parts.join(' · ');
}
