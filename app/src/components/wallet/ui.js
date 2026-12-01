// Class strings the Wallet's views share, copied from the inputs and buttons elsewhere in
// Castle (SecuritySection, ContactsSection), so every form in the section looks the same.

export const INPUT =
  'expo t-hover h-11 w-full min-w-0 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none';
export const AREA =
  'expo t-hover w-full min-w-0 border border-hairline bg-white/[0.03] px-3 py-2 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none';
export const LABEL = 'micro mb-1.5 block text-text-faint';
export const BTN =
  'expo t-hover micro inline-flex h-9 shrink-0 items-center justify-center gap-2 border border-hairline px-3 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-40';
export const BTN_PRIMARY =
  'expo t-hover hud-corners micro inline-flex h-11 shrink-0 items-center justify-center gap-2 bg-chiral px-5 font-bold text-black transition-all hover:brightness-110 active:scale-[0.98] disabled:opacity-50';
export const CHIP = 'expo t-hover micro h-8 shrink-0 border px-3 transition-colors';
export const CHIP_ON = 'border-chiral/70 text-chiral';
export const CHIP_OFF = 'border-hairline text-text-dim hover:text-white';

export const ACCOUNT_KINDS = [
  ['checking', 'Checking'],
  ['savings', 'Savings'],
  ['credit', 'Credit card'],
  ['brokerage', 'Brokerage'],
  ['retirement', 'Retirement'],
  ['cash', 'Cash'],
  ['loan', 'Loan'],
  ['other', 'Other'],
];
export const KEY_KINDS = [
  ['api', 'API key'],
  ['ssh', 'SSH key'],
  ['recovery', 'Recovery phrase'],
  ['licence', 'Licence'],
  ['wifi', 'Wi-Fi'],
  ['other', 'Other'],
];
export const kindWord = (list, id) => list.find(([k]) => k === id)?.[1] || 'Other';

/** True when the box refused because this device holds no key to the person's space. */
export const isLocked = (message) => /^wallet locked/i.test(message || '');

/** Reads a picked file as text, for an import. */
export function readText(file) {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result || ''));
    reader.onerror = () => reject(new Error('That file could not be read'));
    reader.readAsText(file);
  });
}
