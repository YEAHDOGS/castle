// Pictures, through a canvas: drawn once, written as the format asked for, then opened again
// to see that what was written is the whole picture.

import { isHeic } from './heic-file.js';

/** An icon is at most this wide: one PNG behind a 22-byte header, which Windows Vista+ and every browser read. */
const ICO_MOST_PX = 256;
const ICO_HEADER_BYTES = 22;
/** A drawing (SVG) has no size of its own worth keeping when it is tiny: it is drawn at least this big. */
const DRAWING_LEAST_PX = 1024;
const QUALITY = { 'image/jpeg': 0.92, 'image/webp': 0.9 };
const MIME = { jpg: 'image/jpeg', png: 'image/png', webp: 'image/webp' };
const POINTS_PER_PX = 0.75; // a PDF's 72 points to an inch, at a screen's 96 pixels

/** The picture, ready to draw, and its size. */
async function load(blob, signal) {
  const url = URL.createObjectURL(blob);
  try {
    const img = new Image();
    img.src = url;
    await img.decode();
    return { image: img, width: img.naturalWidth, height: img.naturalHeight };
  } catch (err) {
    // Only Safari reads an iPhone's photos by itself.
    if (await isHeic(blob)) {
      const { readHeic } = await import('./heic.js');
      const image = await readHeic(blob, signal);
      return { image, width: image.width, height: image.height };
    }
    throw new Error('This device cannot open that picture. It may be damaged.', { cause: err });
  } finally {
    // The picture is decoded by now; a drawing keeps what it needs of its file.
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
  }
}

/** A canvas a device has no room for draws nothing and says nothing: one written dot tells. */
function canvasOf(width, height) {
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext('2d');
  ctx?.fillRect(0, 0, 1, 1);
  if (ctx?.getImageData(0, 0, 1, 1).data[3] !== 255) throw new Error('That picture is too large for this device.');
  ctx.clearRect(0, 0, 1, 1);
  return { canvas, ctx };
}

function write(canvas, mime) {
  return new Promise((resolve, reject) => {
    canvas.toBlob(
      (blob) => {
        // A browser that cannot write a format hands back a PNG under its own name.
        if (blob?.size && blob.type === mime) resolve(blob);
        else reject(new Error('This device cannot write that kind of picture.'));
      },
      mime,
      QUALITY[mime],
    );
  });
}

/** A PNG (256 px or smaller) as an icon file. */
export function pngToIco(png, width, height) {
  const header = new DataView(new ArrayBuffer(ICO_HEADER_BYTES));
  header.setUint16(2, 1, true); // an icon
  header.setUint16(4, 1, true); // one picture
  header.setUint8(6, width % ICO_MOST_PX); // 0 means 256
  header.setUint8(7, height % ICO_MOST_PX);
  header.setUint16(10, 1, true); // colour planes
  header.setUint16(12, 32, true); // bits a dot
  header.setUint32(14, png.size, true);
  header.setUint32(18, ICO_HEADER_BYTES, true); // where the picture starts
  return new Blob([header.buffer, png], { type: 'image/x-icon' });
}

/** A JPEG as a PDF of one page, exactly its size. */
export function jpegToPdf(jpeg, width, height) {
  const [w, h] = [width, height].map((n) => Math.round(n * POINTS_PER_PX * 100) / 100);
  const page = `q ${w} 0 0 ${h} 0 0 cm /I Do Q`;
  const objects = [
    ['<< /Type /Catalog /Pages 2 0 R >>'],
    ['<< /Type /Pages /Count 1 /Kids [3 0 R] >>'],
    [`<< /Type /Page /Parent 2 0 R /MediaBox [0 0 ${w} ${h}] /Resources << /XObject << /I 5 0 R >> >> /Contents 4 0 R >>`],
    [`<< /Length ${page.length} >>\nstream\n${page}\nendstream`],
    [`<< /Type /XObject /Subtype /Image /Width ${width} /Height ${height} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode /Length ${jpeg.size} >>\nstream\n`, jpeg, '\nendstream'],
  ];
  const parts = [];
  let at = 0;
  const put = (part) => {
    parts.push(part);
    at += typeof part === 'string' ? part.length : part.size; // all plain ASCII but the picture
  };
  put('%PDF-1.4\n');
  const places = objects.map((object, i) => {
    const place = at;
    put(`${i + 1} 0 obj\n`);
    object.forEach(put);
    put('\nendobj\n');
    return place;
  });
  const table = at;
  put(`xref\n0 ${objects.length + 1}\n0000000000 65535 f \n${places.map((p) => `${String(p).padStart(10, '0')} 00000 n \n`).join('')}`);
  put(`trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${table}\n%%EOF\n`);
  return new Blob(parts, { type: 'application/pdf' });
}

/**
 * @param {Blob} blob the picture's file, with its type
 * @param {string} to 'jpg', 'png', 'webp', 'ico' or 'pdf'
 * @param {AbortSignal} [signal]
 * @returns {Promise<Blob>}
 */
export async function convertPicture(blob, to, signal) {
  const loaded = await load(blob, signal);
  const { image } = loaded;
  let { width, height } = loaded;
  if (!width || !height) throw new Error('That picture has no size of its own, so it cannot be drawn.');
  const drawing = blob.type === 'image/svg+xml';
  const long = Math.max(width, height);
  const scale = to === 'ico' ? Math.min(1, ICO_MOST_PX / long) : drawing ? Math.max(1, DRAWING_LEAST_PX / long) : 1;
  width = Math.max(1, Math.round(width * scale));
  height = Math.max(1, Math.round(height * scale));
  const { canvas, ctx } = canvasOf(width, height);
  const flat = to === 'jpg' || to === 'pdf';
  if (flat) {
    // What was see-through would turn black.
    ctx.fillStyle = '#fff';
    ctx.fillRect(0, 0, width, height);
  }
  ctx.drawImage(image, 0, 0, width, height);
  image.close?.(); // a decoded photo's memory, given back at once
  const picture = await write(canvas, flat ? MIME.jpg : MIME[to] || MIME.png);
  canvas.width = 0; // a phone keeps a canvas's memory until it is told
  const made = await createImageBitmap(picture).catch(() => null);
  const whole = made?.width === width && made?.height === height;
  made?.close();
  if (!whole) throw new Error('The new picture did not come out whole.');
  if (to === 'ico') return pngToIco(picture, width, height);
  return to === 'pdf' ? jpegToPdf(picture, width, height) : picture;
}
