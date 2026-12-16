// node --test src/lib/hashing.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { Sha256, Md5, Crc32, Hasher, hashBlob } from './hashing.js';

const text = (s) => new TextEncoder().encode(s);
const one = (Kind, bytes) => {
  const h = new Kind();
  h.update(bytes);
  return h.hex();
};

test('SHA-256 gives the published values', () => {
  assert.equal(one(Sha256, text('')), 'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855');
  assert.equal(one(Sha256, text('abc')), 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad');
  assert.equal(one(Sha256, text('abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq')), '248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1');
  assert.equal(one(Sha256, text('123456789')), '15e2b0d3c33891ebb0f1ef609ec419420c20e320ce94c65fbc8c3312448eb225');
});

test('MD5 gives the published values', () => {
  assert.equal(one(Md5, text('')), 'd41d8cd98f00b204e9800998ecf8427e');
  assert.equal(one(Md5, text('abc')), '900150983cd24fb0d6963f7d28e17f72');
  assert.equal(one(Md5, text('message digest')), 'f96b697d7cb7938d525a2f31aaf161d0');
  assert.equal(one(Md5, text('12345678901234567890123456789012345678901234567890123456789012345678901234567890')), '57edf4a22be3c955ac49da2e2107b67a');
});

test('CRC32 gives the published value', () => {
  assert.equal(one(Crc32, text('123456789')), 'cbf43926');
});

test('pieces of any size come out the same as one piece', async () => {
  const data = new Uint8Array(100_003).map((_, i) => (i * 31) % 251);
  const whole = new Hasher();
  whole.update(data);
  const want = whole.finish();
  const pieces = new Hasher();
  for (let i = 0; i < data.length; i += 997) pieces.update(data.subarray(i, i + 997));
  assert.deepEqual(pieces.finish(), want);
  let heard = 0;
  const got = await hashBlob(new Blob([data]), { slice: 4096, onBytes: (n) => (heard += n) });
  assert.deepEqual(got, want);
  assert.equal(heard, data.length);
});
