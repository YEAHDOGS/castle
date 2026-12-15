// Every-30-minutes check of everything on dogs.red, run by .github/workflows/watch.yml.
// No packages. Prints one line per check and writes the failures to $GITHUB_OUTPUT.
//
// Free-tier quota: with CF_API_TOKEN (Account Analytics: Read) and CF_ACCOUNT_ID set, it also
// counts today's Workers + Pages Functions requests (UTC day). The free plan stops at 100,000.

import { appendFileSync } from 'node:fs';

const WARN = 50_000;
const ALARM = 75_000;
const LIMIT = 100_000;

async function get(url) {
  const res = await fetch(url, { redirect: 'manual', signal: AbortSignal.timeout(20_000), headers: { 'cache-control': 'no-cache' } });
  return { status: res.status, text: await res.text() };
}

const checks = [
  ['castle.dogs.red site', async () => {
    const r = await get('https://castle.dogs.red/alive.txt');
    if (r.status !== 200) throw new Error(`alive.txt ${r.status}`);
  }],
  ['castle.dogs.red functions', async () => {
    // 404 here is what the quota outage looked like: Pages falls back to static files.
    const r = await get('https://castle.dogs.red/account');
    if (r.status !== 200) throw new Error(`/account ${r.status}${r.status === 404 ? ' (free quota used up?)' : ''}`);
  }],
  ['dogs box through the door', async () => {
    const r = await get('https://castle.dogs.red/api/door/reach?castle=dogs');
    if (r.status !== 200) throw new Error(`reach ${r.status}`);
    const j = JSON.parse(r.text);
    // Any answer the box itself gives (even 404 from an older castled) means it is up.
    if (!j.castle) throw new Error('castle "dogs" not found');
    if (!(j.box || (j.status && j.status < 500))) throw new Error(`box not answering (${j.why || j.status || 'no answer'})`);
  }],
  ['wordsmith.dogs.red', async () => {
    const r = await get('https://wordsmith.dogs.red/');
    if (r.status !== 200) throw new Error(`${r.status}`);
  }],
  ['money24.dogs.red', async () => {
    const r = await get('https://money24.dogs.red/');
    if (r.status !== 200) throw new Error(`${r.status}`);
  }],
];

async function usage() {
  const token = process.env.CF_API_TOKEN, account = process.env.CF_ACCOUNT_ID;
  if (!token || !account) return null;
  const start = new Date(); start.setUTCHours(0, 0, 0, 0);
  const query = `query($a:String!,$s:Time!,$e:Time!){viewer{accounts(filter:{accountTag:$a}){
    w:workersInvocationsAdaptive(limit:1000,filter:{datetime_geq:$s,datetime_leq:$e}){sum{requests} dimensions{scriptName}}
    p:pagesFunctionsInvocationsAdaptiveGroups(limit:1000,filter:{datetime_geq:$s,datetime_leq:$e}){sum{requests}}
  }}}`;
  const res = await fetch('https://api.cloudflare.com/client/v4/graphql', {
    method: 'POST',
    headers: { authorization: `Bearer ${token}`, 'content-type': 'application/json' },
    body: JSON.stringify({ query, variables: { a: account, s: start.toISOString(), e: new Date().toISOString() } }),
    signal: AbortSignal.timeout(20_000),
  });
  const body = await res.json();
  const acc = body?.data?.viewer?.accounts?.[0];
  if (!acc) throw new Error(`Cloudflare analytics: ${JSON.stringify(body?.errors || res.status).slice(0, 200)}`);
  const by = {};
  for (const x of acc.w) by[x.dimensions.scriptName] = (by[x.dimensions.scriptName] || 0) + x.sum.requests;
  by['pages functions'] = acc.p.reduce((n, x) => n + x.sum.requests, 0);
  const total = Object.values(by).reduce((a, b) => a + b, 0);
  // Projected end of day at today's average rate.
  const hours = Math.max((Date.now() - start) / 3.6e6, 0.5);
  return { total, projected: Math.round(total * 24 / hours), by };
}

const failed = [];
for (const [name, run] of checks) {
  let err;
  for (let attempt = 0; attempt < 3; attempt++) {
    try { await run(); err = null; break; } catch (e) { err = e; await new Promise(r => setTimeout(r, 15_000)); }
  }
  console.log(`${err ? 'FAIL' : 'ok  '} ${name}${err ? ': ' + err.message : ''}`);
  if (err) failed.push(`${name}: ${err.message}`);
}

let quota = '';
try {
  const u = await usage();
  if (!u) console.log('skip Cloudflare quota (no CF_API_TOKEN / CF_ACCOUNT_ID secret)');
  else {
    const top = Object.entries(u.by).sort((a, b) => b[1] - a[1]).slice(0, 4).map(([k, v]) => `${k} ${v}`).join(', ');
    quota = `Cloudflare today: ${u.total} of ${LIMIT} (on pace for ${u.projected}). ${top}`;
    const bad = u.total >= ALARM || (u.total >= WARN && u.projected >= LIMIT);
    console.log(`${bad ? 'FAIL' : 'ok  '} ${quota}`);
    if (bad) failed.push(quota);
  }
} catch (e) {
  console.log(`FAIL Cloudflare quota: ${e.message}`);
  failed.push(`Cloudflare quota check: ${e.message}`);
}

if (process.env.DRILL === 'true') failed.push('drill: alarm test, not a real failure');

if (process.env.GITHUB_OUTPUT) {
  appendFileSync(process.env.GITHUB_OUTPUT, `failed=${failed.length ? 'yes' : 'no'}\nsummary<<EOF\n${failed.map(f => '- ' + f).join('\n') || '- all ok'}\n${quota ? '\n' + quota : ''}\nEOF\n`);
}
process.exitCode = failed.length ? 1 : 0;
