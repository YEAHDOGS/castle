// node --test src/lib/page.test.js
//
// The castle page the Owner writes: its limits, and the preview's markdown subset, which must
// never let markup or a script through from what was typed.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cleanPage, pageProblems, renderBody, inlineText, safeLink, blankPage, accentInk, PAGE_LIMITS, DEFAULT_ACCENT } from './page.js';

test('a page is made whole: defaults, limits, nothing unknown', () => {
  assert.deepEqual(cleanPage(null), blankPage());
  const page = cleanPage({ title: 'x'.repeat(200), tagline: 'a\n\tb', body: 'y'.repeat(9000), accent: '#ABCDEF', theme: 'neon', cover: 'https://evil.example/x.png', showSignIn: 0, showAskToJoin: 'yes', published: true, extra: 1 });
  assert.equal(page.title.length, PAGE_LIMITS.title);
  assert.equal(page.tagline, 'a b');
  assert.equal(page.body.length, PAGE_LIMITS.body);
  assert.equal(page.accent, '#abcdef');
  assert.equal(page.theme, 'auto');
  assert.equal(page.cover, '');
  assert.equal(page.showSignIn, true); // only an explicit false hides it
  assert.equal(page.showAskToJoin, false); // only an explicit true shows it
  assert.equal(page.published, true);
  assert.ok(!('extra' in page));
  assert.equal(cleanPage({ accent: 'red' }).accent, DEFAULT_ACCENT);
  assert.equal(cleanPage({ published: 'true' }).published, false);
});

test('the cover: a WebP data address under 300 KB, nothing else', () => {
  const small = 'data:image/webp;base64,' + 'A'.repeat(1000);
  assert.equal(cleanPage({ cover: small }).cover, small);
  assert.equal(cleanPage({ cover: 'data:image/png;base64,AAAA' }).cover, '');
  assert.equal(cleanPage({ cover: 'data:image/webp;base64,AA"><script>' }).cover, '');
  const big = 'data:image/webp;base64,' + 'A'.repeat(PAGE_LIMITS.cover);
  assert.equal(cleanPage({ cover: big }).cover, '');
  assert.equal(pageProblems({ cover: big }).length, 1);
  assert.deepEqual(pageProblems(blankPage()), []);
  assert.equal(pageProblems({ title: 'x'.repeat(81), accent: 'blue' }).length, 2);
});

test('headings, paragraphs, lists, bold and italic', () => {
  const html = renderBody('# Welcome\n\nThis is **our** *family* castle,\nwith _photos_.\n\n- one\n- two\n\n1. first\n2. second\n\n## Rules');
  assert.equal(
    html,
    [
      '<h2>Welcome</h2>',
      '<p>This is <strong>our</strong> <em>family</em> castle, with <em>photos</em>.</p>',
      '<ul><li>one</li><li>two</li></ul>',
      '<ol><li>first</li><li>second</li></ol>',
      '<h3>Rules</h3>',
    ].join('\n'),
  );
  assert.equal(renderBody('- a\n  carried on\n- b'), '<ul><li>a carried on</li><li>b</li></ul>');
  assert.equal(renderBody('snake_case_name and 2*3*4'), '<p>snake_case_name and 2*3*4</p>');
});

test('links: https only, and marked to open safely', () => {
  assert.equal(inlineText('[Photos](https://example.com/a?b=1&c=2)'), '<a href="https://example.com/a?b=1&amp;c=2" rel="noopener noreferrer nofollow" target="_blank">Photos</a>');
  for (const href of ['javascript:alert(1)', 'http://example.com', 'data:text/html,hi', '//example.com', 'https://user:pw@example.com']) {
    assert.ok(!inlineText(`[x](${href})`).includes('<a'), href);
  }
  assert.equal(safeLink('https://example.com/"onmouseover="x'), 'https://example.com/%22onmouseover=%22x');
  assert.ok(!inlineText('[x](https://example.com/"onmouseover="x)').includes('"onmouseover'));
});

test('nothing typed becomes markup', () => {
  const nasty = '<script>alert(1)</script>\n\n<img src=x onerror=alert(1)>\n\n# <b>hi</b>\n\n- <iframe>\n\n[<svg onload=x>](https://example.com)';
  const html = renderBody(nasty);
  assert.ok(!/<(script|img|iframe|svg|b)\b/i.test(html), html);
  assert.ok(html.includes('&lt;script&gt;'));
  assert.ok(!html.includes('\u0000'));
  assert.equal(inlineText('\u00000\u0000'), '0'); // a stray placeholder byte cannot pull in anything held
});

test('button text reads on the accent colour', () => {
  assert.equal(accentInk('#ff6a00'), '#000');
  assert.equal(accentInk('#ffffff'), '#000');
  assert.equal(accentInk('#1a237e'), '#fff');
  assert.equal(accentInk('#000000'), '#fff');
  assert.equal(accentInk('nonsense'), '#000'); // the default accent
});
