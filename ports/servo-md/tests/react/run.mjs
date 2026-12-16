// React fixture tests for servo-md (no dependencies).
//
//   node run.mjs [path/to/servo-md]   check servo-md (default: target/release/servo-md)
//   node run.mjs --chrome             check the same expectations against Chrome,
//                                     to validate the tests themselves
//   ONLY=<case> node run.mjs ...      run one case
//
// servo-md is run with no --wait: reading a React page correctly without
// page-specific hints is the point. Each case lists text that must appear,
// text that must not (loading states), and exact counts where duplication
// would be a bug.
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const cases = [
  { name: 'basic', path: '/basic/', has: ['Basic heading', 'First paragraph rendered by React.', 'Apple entry', 'Banana entry'] },
  { name: 'slow-fetch', path: '/slow-fetch/', has: ['Slow fetch heading', 'Alpha item', 'Beta item'], not: ['Loading items...'] },
  { name: 'slow-fetch-5s', path: '/slow-fetch/?ms=5000', has: ['Alpha item', 'Beta item'], not: ['Loading items...'] },
  { name: 'error', path: '/error/',
    has: ['Error states heading', 'Request failed with status 500', 'Boundary caught: widget data was malformed'],
    not: ['Loading request...', 'Loading broken widget...'] },
  { name: 'lazy', path: '/lazy/', has: ['Lazy heading', 'Lazy panel heading', 'Lazy panel content from a separate chunk.'], not: ['Loading panel...'] },
  { name: 'router-home', path: '/router/', has: ['Router heading', 'Router home', 'First article link'] },
  { name: 'router-deep-link', path: '/router/articles/2', has: ['Article 2 title', 'Body of article 2.'], not: ['Loading article...'] },
  { name: 'router-redirect', path: '/router/private', has: ['Please sign in to continue'] },
  { name: 'portal', path: '/portal/', has: ['Portal heading', 'Dialog content rendered through a portal.'] },
  { name: 'transition', path: '/transition/',
    has: ['Transition heading', 'Deferred list for updated', 'Transition result committed'],
    not: ['Waiting for transition...', 'Deferred list for initial'] },
  { name: 'ssr-hydration', path: '/ssr/',
    has: ['Server headline', 'Server rendered paragraph.', 'Hydrated extra content, 2 items'],
    not: ['Hydrating extra content...'], count: { 'Server headline': 1 } },
  // Known limits, shared with Chrome: content that needs scrolling is absent.
  { name: 'visibility (limit)', path: '/visibility/',
    has: ['Visibility heading', 'Above the fold text.', 'Below the fold placeholder'], not: ['Below the fold content loaded'] },
  { name: 'virtual-list (limit)', path: '/virtual-list/',
    has: ['Virtual list heading', 'Virtual row 1', 'Virtual row 20'], not: ['Virtual row 10000'] },
  // Never idle: must print the real content and stop in reasonable time.
  { name: 'live', path: '/live/', has: ['Live heading', 'Initial data count 2'], not: ['Loading initial data...'], maxSeconds: 10,
    // Chrome's virtual time never advances while the event stream is open.
    skipChrome: true },
  { name: 'storage', path: '/storage/', has: ['Signed in view for Guest'], not: ['Reading stored state...'] },
];

const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const args = process.argv.slice(2);
const chromeMode = args.includes('--chrome');
const bin = args.find((a) => !a.startsWith('--')) ||
  join(import.meta.dirname, '../../../../target/release/servo-md');

function startServer() {
  return new Promise((resolve) => {
    const proc = spawn(process.execPath, [join(import.meta.dirname, 'server.mjs')], { env: { ...process.env, PORT: '0' } });
    proc.stdout.on('data', (d) => {
      const m = String(d).match(/listening (\d+)/);
      if (m) resolve({ proc, port: Number(m[1]) });
    });
  });
}

// Chrome: dump the DOM after 10 s of virtual time (longer than any delay
// in the fixtures), then strip tags. Only used to validate expectations.
function readWithChrome(url) {
  const r = spawnSync(CHROME, ['--headless', '--disable-gpu', '--no-first-run', '--virtual-time-budget=10000',
    `--user-data-dir=${mkdtempSync(join(tmpdir(), 'chrome-'))}`, '--dump-dom', url], { encoding: 'utf8', timeout: 30000 });
  const text = (r.stdout || '')
    .replace(/<(script|style)\b[\s\S]*?<\/\1>/gi, ' ')
    .replace(/<[^>]+>/g, ' ')
    .replace(/&amp;/g, '&').replace(/&lt;/g, '<').replace(/&gt;/g, '>').replace(/&quot;/g, '"').replace(/&#x27;/g, "'");
  return { text, code: r.status, stderr: '' };
}

function readWithServoMd(url) {
  const r = spawnSync(bin, [url, '--timeout', '20'], { encoding: 'utf8', timeout: 60000 });
  return { text: r.stdout || '', code: r.status, stderr: (r.stderr || '').trim().split('\n').slice(-2).join(' | ') };
}

const norm = (t) => t.replace(/\s+/g, ' ');
const { proc, port } = await startServer();
let failed = 0;
for (const c of cases.filter((c) => !process.env.ONLY || c.name.startsWith(process.env.ONLY))) {
  if (chromeMode && c.skipChrome) {
    console.log(`skip ${c.name.padEnd(22)}         (not checkable under Chrome virtual time)`);
    continue;
  }
  const t0 = performance.now();
  const r = chromeMode ? readWithChrome(`http://127.0.0.1:${port}${c.path}`) : readWithServoMd(`http://127.0.0.1:${port}${c.path}`);
  const secs = (performance.now() - t0) / 1000;
  const text = norm(r.text);
  const problems = [];
  if (!chromeMode && r.code !== 0) problems.push(`exit ${r.code} (${r.stderr})`);
  for (const s of c.has || []) if (!text.includes(s)) problems.push(`missing "${s}"`);
  for (const s of c.not || []) if (text.includes(s)) problems.push(`still shows "${s}"`);
  for (const [s, n] of Object.entries(c.count || {})) {
    const got = text.split(s).length - 1;
    if (got !== n) problems.push(`"${s}" appears ${got}x, expected ${n}`);
  }
  if (!chromeMode && c.maxSeconds && secs > c.maxSeconds) problems.push(`took ${secs.toFixed(1)}s > ${c.maxSeconds}s`);
  if (problems.length) failed++;
  console.log(`${problems.length ? 'FAIL' : 'ok  '} ${c.name.padEnd(22)} ${secs.toFixed(1).padStart(5)}s  ${problems.join('; ')}`);
}
proc.kill();
console.log(failed ? `\n${failed} failed` : '\nall passed');
process.exit(failed ? 1 : 0);
