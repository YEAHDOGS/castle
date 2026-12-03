// Why a picture did not show, said plainly, with a number and what to do about it.
//
// An <img> that fails says nothing about why. So when one does, the same address is asked
// again with fetch, for one byte, and what comes back (or does not) decides the answer:
//
//   CASTLE-P100  the box could not be reached at all
//   CASTLE-P401  the link to the picture ran out or this device is signed out
//   CASTLE-P403  the picture is someone else's, or in a sealed or locked folder
//   CASTLE-P404  the file is not where it was (moved, renamed or deleted)
//   CASTLE-P406  the box sent something that is not a picture (a page, an error)
//   CASTLE-P415  the file came, but this device cannot draw that kind of picture
//   CASTLE-P500  the box failed while reading it
//   CASTLE-P000  anything else; the status the box gave goes with it
//
// `explain` is plain so node --test can check it; `diagnose` does the asking.

/** Kinds of picture most phones and browsers cannot draw by themselves. */
const UNDRAWABLE = new Set(['heic', 'heif', 'tif', 'tiff', 'raw', 'cr2', 'cr3', 'nef', 'arw', 'dng', 'orf', 'rw2', 'psd', 'jxl']);

const extOf = (name = '') => (name.includes('.') ? name.split('.').pop().toLowerCase() : '');

/**
 * { code, title, help } for what the second look found: `status` (0 when nothing answered),
 * `type` (the content type that came back), `name` (the file's name).
 */
export function explain({ status = 0, type = '', name = '' } = {}) {
  const ext = extOf(name);
  if (!status) {
    return {
      code: 'CASTLE-P100',
      title: 'The box did not answer',
      help: 'This device cannot reach the box right now. Check this device is online (and on the tunnel, away from home), then open the picture again. If other pictures load, try this one again in a moment.',
    };
  }
  if (status === 401) {
    return { code: 'CASTLE-P401', title: 'The link to this picture ran out', help: 'Close the picture and open it again. If it happens again, sign in again on this device (Settings).' };
  }
  if (status === 403) {
    return { code: 'CASTLE-P403', title: 'This picture is not open to you', help: 'It is in someone else’s private folder, or a sealed or locked one. Ask the owner of the box, or open it from the account it belongs to.' };
  }
  if (status === 404 || status === 410) {
    return { code: 'CASTLE-P404', title: 'The file is no longer there', help: 'It was moved, renamed or deleted since the library was read. In Theater, read the library again (Libraries, Rescan), or find it in Storage.' };
  }
  if (status >= 500) {
    return { code: 'CASTLE-P500', title: 'The box failed reading this picture', help: `The box answered ${status}. Try again; if it keeps failing, the drive may be unplugged or failing: see Box > Drives.` };
  }
  if (status >= 200 && status < 300 && /^(text\/|application\/json)/.test(type)) {
    return {
      code: 'CASTLE-P406',
      title: 'The box sent something that is not this picture',
      help: 'This device and the box may be on different versions of Castle. Update Castle here (Settings > Updates) and on the box, then open the picture again.',
    };
  }
  if (status >= 200 && status < 300) {
    const what = ext ? ext.toUpperCase() : (type.split('/')[1] || 'this kind of').toUpperCase();
    return {
      code: 'CASTLE-P415',
      title: `This device cannot show ${what} pictures`,
      help: UNDRAWABLE.has(ext)
        ? `The file is fine; this device has no viewer for ${what}. Download it and open it in a photo app that reads ${what}.`
        : 'The file arrived but could not be drawn: it may be damaged, or not really a picture. Download it and try another viewer; if that fails too, the file itself is damaged.',
    };
  }
  return { code: 'CASTLE-P000', title: 'The picture did not load', help: `The box answered ${status}. Close it and try again.` };
}

/** Asks `url` again for one byte to learn why it failed. Never throws. */
export async function diagnose(url, name) {
  try {
    const res = await fetch(url, { headers: { Range: 'bytes=0-0' }, cache: 'no-store' });
    return explain({ status: res.status, type: res.headers.get('content-type') || '', name });
  } catch {
    return explain({ status: 0, name });
  }
}
