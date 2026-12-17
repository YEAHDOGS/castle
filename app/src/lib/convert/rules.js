// Convert, in a file's menu: what a file may become, where that is made, and what to say
// about it first. Plain rules, no page and no box (rules.test.js).
//
// Two sides can do the work. This device does what a browser does well and at once: pictures,
// short sounds, documents, and with the codecs Castle brings along also MP3 and OGG (encode.js)
// and HEIC photos (heic.js). The castle does the rest with ffmpeg (castled/src/convert.rs):
// video, long sounds, and formats nothing here writes. The box says what it can make of a file
// (`look`); this side adds what it can make itself and picks one for each format, so the menu
// is one list whoever does the work.

const PICTURE = ['jpg', 'jpeg', 'jfif', 'png', 'webp', 'gif', 'bmp', 'avif', 'svg', 'ico', 'heic', 'heif', 'tif', 'tiff'];
const SOUND = ['mp3', 'wav', 'm4a', 'm4b', 'aac', 'flac', 'ogg', 'oga', 'opus', 'wma', 'amr', 'awb', '3ga', 'aif', 'aiff', 'weba', 'mka', 'ac3', 'caf'];
const VIDEO = ['mp4', 'm4v', 'mov', 'mkv', 'avi', 'wmv', 'asf', 'flv', 'mpg', 'mpeg', 'ts', 'm2ts', 'mts', 'webm', 'vob', 'divx', '3gp', '3g2', 'ogv'];
const DOCUMENT = ['txt', 'md', 'markdown', 'html', 'htm', 'rtf', 'docx', 'odt', 'doc', 'pdf'];
/** A browser cannot draw these, or cannot decode them: only the castle reads them. */
const CASTLE_ONLY = ['tif', 'tiff', 'wma', 'aif', 'aiff', 'mka', 'ac3', 'caf'];

// What this device can write, by kind.
const HERE = {
  picture: ['jpg', 'png', 'webp', 'pdf', 'ico'],
  sound: ['mp3', 'wav', 'ogg', 'amr'],
  document: ['pdf', 'docx', 'odt', 'rtf', 'html', 'md', 'txt'],
  video: [],
};

/** Other names of a format: a .jpeg is not offered JPG. */
const SAME = { jpeg: 'jpg', jfif: 'jpg', tif: 'tiff', htm: 'html', markdown: 'md', oga: 'ogg', yml: 'yaml' };

const MB = 1024 * 1024;
/** Up to this a phone does it at once; past it the castle is asked, when it can. */
const EASY_BYTES = { picture: 40 * MB, sound: 12 * MB, document: 25 * MB, video: 0 };
/** Past this it is never done here: it would fill the device's memory. */
const MOST_BYTES = { picture: 150 * MB, sound: 40 * MB, document: 60 * MB, video: 0 };
/** Sound is worked on uncompressed, so its length counts as well as its size. */
const EASY_SECONDS = 20 * 60;
/** A .ts this small is a program's text, not a recording. */
const TS_LEAST_BYTES = MB;

/** Every format, in the order it is shown, with a few words on what it is for. */
export const FORMATS = {
  jpg: { label: 'JPG', group: 'Picture', hint: 'Small, opens anywhere' },
  png: { label: 'PNG', group: 'Picture', hint: 'Exact, keeps see-through' },
  webp: { label: 'WEBP', group: 'Picture', hint: 'Smallest, for the web' },
  avif: { label: 'AVIF', group: 'Picture', hint: 'Very small, newer apps' },
  bmp: { label: 'BMP', group: 'Picture', hint: 'Old programs' },
  tiff: { label: 'TIFF', group: 'Picture', hint: 'For printing' },
  ico: { label: 'ICO', group: 'Picture', hint: 'An icon' },
  mp4: { label: 'MP4', group: 'Video', hint: 'Plays anywhere' },
  mov: { label: 'MOV', group: 'Video', hint: 'For Apple' },
  mkv: { label: 'MKV', group: 'Video', hint: 'Holds everything' },
  webm: { label: 'WEBM', group: 'Video', hint: 'For the web' },
  gif: { label: 'GIF', group: 'Picture', hint: 'Plays by itself, silent' },
  mp3: { label: 'MP3', group: 'Sound', hint: 'Plays anywhere' },
  m4a: { label: 'M4A', group: 'Sound', hint: 'For Apple' },
  wav: { label: 'WAV', group: 'Sound', hint: 'Exact, large' },
  flac: { label: 'FLAC', group: 'Sound', hint: 'Exact, smaller' },
  ogg: { label: 'OGG', group: 'Sound', hint: 'For games' },
  opus: { label: 'OPUS', group: 'Sound', hint: 'Smallest, newer apps' },
  amr: { label: 'AMR', group: 'Sound', hint: 'Old phones' },
  pdf: { label: 'PDF', group: 'Document', hint: 'Looks the same anywhere' },
  docx: { label: 'DOCX', group: 'Document', hint: 'For Word' },
  odt: { label: 'ODT', group: 'Document', hint: 'For LibreOffice' },
  rtf: { label: 'RTF', group: 'Document', hint: 'Any word processor' },
  html: { label: 'HTML', group: 'Document', hint: 'A web page' },
  md: { label: 'MD', group: 'Document', hint: 'Markdown' },
  txt: { label: 'TXT', group: 'Document', hint: 'Words only' },
};

/** "Holiday.Final.MOV" -> "mov"; '' without an ending. */
export function endingOf(name) {
  const at = String(name || '').lastIndexOf('.');
  return at > 0 ? name.slice(at + 1).toLowerCase() : '';
}

/** "holiday.final.mov" as an mp3: "holiday.final.mp3". The box numbers a taken name. */
export function nameAs(name, to) {
  const at = name.lastIndexOf('.');
  return `${at > 0 ? name.slice(0, at) : name}.${to}`;
}

/** 'picture', 'sound', 'video' or 'document' by the file's ending, or null. */
export function kindOf(name) {
  const ext = endingOf(name);
  if (PICTURE.includes(ext)) return 'picture';
  if (SOUND.includes(ext)) return 'sound';
  if (VIDEO.includes(ext)) return 'video';
  return DOCUMENT.includes(ext) ? 'document' : null;
}

/** Whether a file's menu shows Convert at all. */
export function convertible(node) {
  if (node?.kind !== 'file' || node.trashed) return false;
  if (endingOf(node.name) === 'ts' && !(node.size >= TS_LEAST_BYTES)) return false;
  return !!kindOf(node.name);
}

/**
 * What a file may become: [{ to, where: 'here' | 'castle', backup }] in FORMATS' order.
 * `backup` is true when the castle can do it too, should this device fail.
 * @param {string} name
 * @param {{ castle?: string[], kind?: string|null, size?: number, seconds?: number }} look what the box said of the file
 */
export function offers(name, look = {}) {
  const ext = endingOf(name);
  const own = SAME[ext] || ext;
  // What the box found inside counts over the name: a call recording is often a .3gp.
  const kind = look.kind || kindOf(name);
  if (!kind) return [];
  const castle = look.castle || [];
  const size = look.size || 0;
  const here = CASTLE_ONLY.includes(ext) ? [] : HERE[kind];
  const easy = size <= EASY_BYTES[kind] && !(kind === 'sound' && look.seconds > EASY_SECONDS);
  return Object.keys(FORMATS).flatMap((to) => {
    // Its own format only for a video, which may be made smaller.
    if (to === own && !sizes(name, to, look).length) return [];
    const castleCan = castle.includes(to);
    const hereCan = here.includes(to) && size <= MOST_BYTES[kind];
    // FLAC may hold more than a browser's 16 bits a sample; ffmpeg keeps all of it.
    const finer = castleCan && ext === 'flac' && to === 'wav';
    if (hereCan && !finer && (easy || !castleCan)) return [{ to, where: 'here', backup: castleCan }];
    return castleCan ? [{ to, where: 'castle', backup: false }] : [];
  });
}

/**
 * The sizes a video can be made at: its own (0), then each smaller one. [] for anything else.
 * A video that is already this format is offered its own size only when that changes
 * something: an MP4 that is not H.264 does not play everywhere.
 */
export function sizes(name, to, look = {}) {
  if (look.kind !== 'video' || FORMATS[to]?.group !== 'Video') return [];
  const asItIs = endingOf(name) === to && !(to === 'mp4' && look.codec && look.codec !== 'h264');
  return [...(asItIs ? [] : [0]), ...[1080, 720, 480].filter((lines) => lines < (look.lines || 0))];
}

/** Why there is nothing to offer, in words. */
export function whyNothing(look = {}) {
  if (look.add === false) return 'Nothing new can be put in this folder, so there is nowhere for the new file to go.';
  if (look.old) return 'This castle is too old to convert this. Update it first.';
  if (look.private) return 'This is in your private space, which the castle cannot read, and this device cannot convert it by itself. Copy it out first.';
  if (look.ffmpeg === false) return 'This needs ffmpeg on the castle computer.';
  return 'The castle could not read this file. It may be damaged, or not what its name says.';
}

const EXACT = ['wav', 'flac', 'aif', 'aiff'];
/** Recordings, which have no title or cover inside to lose. */
const NO_TAGS = ['wav', 'amr', 'awb', '3ga', '3gp', '3g2'];

/**
 * What the new file will not have, before anyone chooses Replace. Short lines, only the true
 * ones; [] when nothing is lost worth saying. `where` is the offer's: the castle copies a
 * song's title and cover across, this device does not.
 */
export function notes(name, to, look = {}, where = 'castle') {
  const ext = endingOf(name);
  const kind = look.kind || kindOf(name);
  const out = [];
  if (kind === 'picture') {
    if (to === 'jpg' && ['png', 'webp', 'gif', 'svg', 'ico', 'avif', 'tif', 'tiff'].includes(ext)) out.push('See-through parts turn white.');
    if (['gif', 'webp', 'avif'].includes(ext) && !['mp4', 'webm'].includes(to)) out.push('If it moves, only its first picture is kept.');
    if (['tif', 'tiff'].includes(ext)) out.push('Only the first page is kept.');
    if (['jpg', 'jpeg', 'jfif', 'heic', 'heif', 'tif', 'tiff'].includes(ext)) out.push('When and where the photo was taken is not kept inside it.');
    if (to === 'ico') out.push('An icon is at most 256 pixels.');
    if (to === 'gif') out.push('A GIF has only 256 colours.');
  }
  if (kind === 'document') {
    if (to !== 'txt') out.push('Words, headings and lists come across. Pictures, footnotes and page design do not.');
    else out.push('Only the words come across.');
  }
  if (kind === 'sound' || (kind === 'video' && FORMATS[to]?.group === 'Sound')) {
    if (kind === 'video') out.push('Only the sound is kept, not the picture.');
    if (where === 'here' && !NO_TAGS.includes(ext)) out.push('A title, artist or cover inside it is not kept.');
    if (to === 'amr') out.push('Phone call quality: fine for a voice, poor for music.');
    else if (EXACT.includes(to) && kind === 'sound' && !EXACT.includes(ext)) out.push('Larger, and it will not sound better than it does now.');
  }
  if (kind === 'video' && FORMATS[to]?.group !== 'Sound') {
    if (to === 'gif') out.push('Small, silent, and 12 pictures a second.');
    else {
      if (look.drawnSubtitles && to !== 'mkv') out.push('Its subtitles are pictures, which only an MKV can hold.');
      if (look.hdr && !['mkv', 'mov'].includes(to)) out.push('Its HDR colours may look paler.');
    }
  }
  return out;
}
