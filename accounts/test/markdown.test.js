// The base page's markdown: nothing from the text reaches the page but escaped text, our own
// tags and checked https links; and it stays fast on hostile input.

import { test } from 'node:test';
import assert from 'node:assert/strict';
import { renderMarkdown, safeLink } from '../lib/markdown.js';

/** No tag but ours, no attribute but href and rel, no href but https. */
function assertSafe(html, note) {
  const tags = [...html.matchAll(/<\/?([a-zA-Z0-9]+)([^>]*)>/g)];
  for (const [, tag, attrs] of tags) {
    assert.ok(['p', 'br', 'h2', 'h3', 'h4', 'strong', 'em', 'ul', 'ol', 'li', 'a'].includes(tag.toLowerCase()), `${note}: tag ${tag}`);
    const names = [...attrs.matchAll(/([a-zA-Z-]+)=/g)].map((m) => m[1]);
    for (const name of names) assert.ok(['href', 'rel'].includes(name), `${note}: attribute ${name}`);
    const href = /href="([^"]*)"/.exec(attrs);
    if (href) assert.match(href[1], /^https:\/\//, `${note}: href`);
    if (tag === 'a' && attrs) assert.match(attrs, /rel="noopener noreferrer nofollow"/);
  }
  // Words like onerror= may stay as text: harmless outside a tag, and every tag is ours.
  assert.ok(!/<(script|img|svg|iframe|object|style)/i.test(html), `${note}: ${html}`);
}

const HOSTILE = [
  '<script>alert(1)</script>',
  '<img src=x onerror=alert(1)>',
  '"><svg onload=alert(1)>',
  '[click](javascript:alert(1))',
  '[click](JAVASCRIPT:alert(1))',
  '[click](data:text/html;base64,PHNjcmlwdD4=)',
  '[click](https://example.com" onmouseover="alert(1))',
  "[click](https://example.com' onmouseover='alert(1))",
  '[click](https://user:pass@example.com/)',
  '[click](//evil.example/)',
  '[click](http://example.com/)',
  'https://example.com/"><script>alert(1)</script>',
  'https://example.com/<b>',
  '**<b>bold</b>**',
  '# <h1>x</h1>',
  '- <li onclick=x>',
  '[<img src=x>](https://example.com)',
  '&lt;script&gt; &amp; &#x3c;',
  '\\<script>',
  '`<script>`',
  '<a href="https://example.com">x</a>',
  '[x](https://example.com)<script>',
  '[a](https://exa mple.com)',
  'https://exa\u0000mple.com',
];

test('hostile text comes out as text', () => {
  for (const source of HOSTILE) assertSafe(renderMarkdown(source), source);
  assert.equal(renderMarkdown('<script>alert(1)</script>'), '<p>&#60;script&#62;alert(1)&#60;/script&#62;</p>');
  assert.equal(renderMarkdown('&lt;'), '<p>&#38;lt;</p>', 'entities are not passed through');
});

test('links: https only, on a real host, escaped, with rel', () => {
  assert.equal(renderMarkdown('[Photos](https://example.com/a?b=1&c=2)'), '<p><a href="https://example.com/a?b=1&#38;c=2" rel="noopener noreferrer nofollow">Photos</a></p>');
  assert.equal(renderMarkdown('[x](javascript:alert(1))'), '<p>[x](javascript:alert(1))</p>');
  assert.equal(safeLink('https://localhost/'), '');
  assert.equal(safeLink('https://example.com/ok'), 'https://example.com/ok');
  assert.equal(safeLink('http://example.com/'), '');
  assert.match(renderMarkdown('see https://example.com/page.'), /<a href="https:\/\/example.com\/page" rel="noopener noreferrer nofollow">https:\/\/example.com\/page<\/a>\.<\/p>/);
});

test('the subset: headings, paragraphs, bold, italic, lists', () => {
  const html = renderMarkdown('# Welcome\n\nHello **all** of *you* and _them_.\nNext line.\n\n- one\n- two\n\n1. first\n2. second\n\n#### not a heading');
  assert.equal(
    html,
    [
      '<h2>Welcome</h2>',
      '<p>Hello <strong>all</strong> of <em>you</em> and <em>them</em>.<br>Next line.</p>',
      '<ul><li>one</li><li>two</li></ul>',
      '<ol><li>first</li><li>second</li></ol>',
      '<p>#### not a heading</p>',
    ].join('\n'),
  );
  assert.equal(renderMarkdown('## C# #'), '<h3>C#</h3>');
  assert.equal(renderMarkdown('snake_case_name'), '<p>snake_case_name</p>');
  assert.equal(renderMarkdown('\\*not italic\\*'), '<p>*not italic*</p>');
});

test('invisible and direction characters are taken out', () => {
  const rlo = String.fromCharCode(0x202e);
  const zws = String.fromCharCode(0x200b);
  const ls = String.fromCharCode(0x2028);
  assert.equal(renderMarkdown(`a${rlo}b${zws}c${ls}d`), '<p>abcd</p>');
});

test('hostile shapes stay fast (linear, no backtracking)', () => {
  const shapes = [
    '*a'.repeat(4000),
    '**a'.repeat(2600),
    '_a '.repeat(2600),
    '['.repeat(8000),
    '[a]('.repeat(2000),
    `# a${' '.repeat(7990)}b`,
    `https://example.com/${'.'.repeat(7900)}x`,
    '*'.repeat(8000),
    '- '.repeat(4000),
    `${'**'.repeat(10)}x${'**'.repeat(10)}`.repeat(200),
  ];
  for (const source of shapes) {
    const started = performance.now();
    const html = renderMarkdown(source);
    const took = performance.now() - started;
    assert.ok(took < 60, `${source.slice(0, 12)}… took ${took.toFixed(1)} ms`);
    assertSafe(html, source.slice(0, 12));
  }
});
