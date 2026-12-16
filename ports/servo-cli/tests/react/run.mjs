// React fixture tests for servo-cli (no dependencies).
//
//   node run.mjs [path/to/servo-cli]   check servo-cli (default: target/release/servo-cli)
//   node run.mjs --chrome             check the same expectations against Chrome,
//                                     to validate the tests themselves
//   node run.mjs --no-virtual-time    pass --no-virtual-time to servo-cli
//   ONLY=<case> node run.mjs ...      run cases whose name starts with <case>
//   REPEAT=<n> node run.mjs ...       run each case n times; every run must pass and
//                                     print the same text and end state
//   STRESS=1 node run.mjs ...         keep every CPU core busy while running
//   JITTER=<ms> node run.mjs ...      the server delays each /api answer by a random
//                                     0..ms extra; output must not change
//
// servo-cli is run with no --wait: reading a page correctly without
// page-specific hints is the point. Each case lists text that must appear,
// text that must not (loading states), exact counts where duplication
// would be a bug, the expected exit code, and checks on the report that
// servo-cli writes as the last stderr line ("servo-cli-report {json}").
import { spawn, spawnSync } from 'node:child_process';
import { mkdtempSync, writeFileSync } from 'node:fs';
import { cpus, tmpdir } from 'node:os';
import { join } from 'node:path';

const cases = [
  { name: 'basic', path: '/basic/', has: ['Basic heading', 'First paragraph rendered by React.', 'Apple entry', 'Banana entry'] },
  { name: 'slow-fetch', path: '/slow-fetch/', has: ['Slow fetch heading', 'Alpha item', 'Beta item'], not: ['Loading items...'] },
  { name: 'slow-fetch-5s', path: '/slow-fetch/?ms=5000', has: ['Alpha item', 'Beta item'], not: ['Loading items...'] },
  // The page handles its HTTP 500 and shows the right text, but a failed
  // request is still reported: exit code 6.
  { name: 'error', path: '/error/', exit: 6, report: (r) => hasProblem(r, 'request-failed', '/api/fail'),
    has: ['Error states heading', 'Request failed with status 500', 'Boundary caught: widget data was malformed'],
    not: ['Loading request...', 'Loading broken widget...'] },
  { name: 'lazy', path: '/lazy/', has: ['Lazy heading', 'Lazy panel heading', 'Lazy panel content from a separate chunk.'], not: ['Loading panel...'] },
  { name: 'router-home', path: '/router/', has: ['Router heading', 'Router home', 'First article link'] },
  { name: 'router-deep-link', path: '/router/articles/2', has: ['Article 2 title', 'Body of article 2.'], not: ['Loading article...'] },
  // The app sends a signed-out reader to its sign-in page: reported as login required.
  { name: 'router-redirect', path: '/router/private', exit: 7, empty: true,
    report: (r) => (r.last_url || '').endsWith('/router/login') ? [] : [`last_url is ${r.last_url}`] },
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
  // Its text shows a ticking clock, so it never stops changing: the right end is
  // "changing" (exit 4, a warning), with the real content printed. Event streams
  // run on real time, so the run is not deterministic.
  { name: 'live', path: '/live/', has: ['Live heading', 'Initial data count 2'], not: ['Loading initial data...'], maxSeconds: 12,
    exit: 4, end: ['changing'],
    report: (r) => [...((r.uses || []).includes('sse') ? [] : ['report does not mention sse']),
      ...(r.deterministic === false ? [] : ['deterministic should be false'])],
    // Chrome's virtual time never advances while the event stream is open.
    skipChrome: true },
  { name: 'storage', path: '/storage/', has: ['Signed in view for Guest'], not: ['Reading stored state...'] },

  // Hand-written pages in static/.
  // Every clock the page can see moves by the same amount across a 1 s timer.
  // Chrome's virtual time does not keep these in step: in 1 of 3 runs its rAF
  // and animation clocks lagged Date by 10 s. So Chrome cannot check this case.
  { name: 'clocks', path: '/static/clocks.html', has: ['clock-ok'], not: ['clock-mismatch', 'Reading clocks...'],
    skipChrome: true },
  // A missing script, an unhandled HTTP 500 and an uncaught exception leave the
  // page nearly empty. That must never count as a good read.
  { name: 'problems', path: '/static/problems.html', exit: 6, maxSeconds: 10,
    report: (r) => [...hasProblem(r, 'script-failed', 'missing-app.js'), ...hasProblem(r, 'request-failed', '/api/fail'),
      ...hasProblem(r, 'exception', 'render crashed')] },
  // A request that never answers: dropped from the wait after a while, and the
  // run is reported as not deterministic.
  // (Chrome's virtual time stalls on it, so Chrome cannot check this case.)
  { name: 'hang', path: '/static/hang.html', has: ['Hang page ready'], maxSeconds: 15, skipChrome: true,
    report: (r) => [...(r.deterministic === false ? [] : ['deterministic should be false']),
      ...((r.lingering || []).some((u) => u.includes('/api/hang')) ? [] : ['/api/hang not listed as lingering'])] },
  // Work that never ends must not keep servo-cli running.
  { name: 'timeout-chain', path: '/static/timeout-chain.html', has: ['Timeout chain started'], maxSeconds: 10, end: ['stable'] },
  { name: 'message-pingpong', path: '/static/message-pingpong.html', has: ['Ping-pong started'], maxSeconds: 10, end: ['stable'] },
  // A loop that spins until performance.now() moves 300 ms. Chrome's virtual
  // time never moves inside a task, so Chrome cannot check this case.
  { name: 'busy-wait', path: '/static/busy-wait.html', has: ['Busy wait done'], not: ['Busy waiting...'], maxSeconds: 10,
    skipChrome: true },
  // Polling the same URL forever: stopped at the per-URL cap and reported.
  { name: 'polling', path: '/static/polling.html', has: ['Polling page', 'Polls done'], exit: 4, maxSeconds: 15,
    report: (r) => (r.notes || []).some((n) => n.startsWith('poll-cap') && n.includes('/api/items')) ? [] : ['no poll-cap note'],
    skipChrome: true },

  // Each answer starts the next request (run with REPEAT=100 STRESS=1).
  { name: 'fetch-chain', path: '/static/fetch-chain.html', has: ['Step 1 loaded', 'Step 6 loaded', 'Chain finished'],
    end: 'complete' },
  // The same, with the gap between checking the threads and the requests widened.
  { name: 'fetch-chain-slow-check', path: '/static/fetch-chain.html?delay=40&work=30000000', env: { SERVO_CLI_TEST_SLOW_CHECK_MS: '30' },
    has: ['Step 1 loaded', 'Step 6 loaded', 'Chain finished'], end: 'complete', skipChrome: true },

  // An image and an async script that never arrive hold back the load event: they
  // are dropped from the wait (linger) all the same, and the page is read.
  { name: 'hang-before-load', path: '/static/hang-before-load.html', has: ['Text before load', 'Rendered by script'],
    exit: 0, maxSeconds: 13,
    report: (r) => {
      const problems = [];
      if (r.lingering.filter((u) => u.endsWith('/api/hang')).length < 1) problems.push(`lingering is ${JSON.stringify(r.lingering)}`);
      if (r.deterministic) problems.push('should not be deterministic');
      return problems;
    }, skipChrome: true },

  // A parser-blocking script, a stylesheet or a frame that never arrives: the load
  // event never comes. The page is read anyway after the linger time.
  ...[['sync-script', ['Before the sync-script'], ['After']], ['stylesheet', ['Before the stylesheet', 'After the stylesheet'], []],
    ['frame', ['Before the frame', 'After the frame'], []]].map(([kind, has, not]) => ({
    name: `hang-${kind}`, path: `/static/hang-${kind}.html`, has, not, exit: 0, maxSeconds: 13,
    report: (r) => {
      const problems = [];
      if (r.end === 'timeout') problems.push('ended timeout');
      if (r.deterministic) problems.push('should not be deterministic');
      if (!r.notes.some((n) => n.includes('load event'))) problems.push(`no note about the load event: ${JSON.stringify(r.notes)}`);
      return problems;
    }, skipChrome: true })),

  // One-shot timers within the budget are waited for, even with an interval running.
  { name: 'oneshot-later', path: '/static/oneshot-later.html', has: ['Page shell', 'Part at 3 seconds', 'Part at 5 seconds'],
    end: 'stable', skipChrome: true },
  // ...but not one past the budget.
  { name: 'oneshot-far', path: '/static/oneshot-far.html', has: ['Shown now'], not: ['Shown after a minute'],
    end: 'stable', skipChrome: true },

  // URLs in the report lose their query and fragment, which can carry tokens:
  // failed requests and scripts, an exception message, and a request never answered.
  { name: 'url-secrets', path: '/static/url-secrets.html', exit: 6, has: ['Secrets in URLs'], maxSeconds: 15,
    report: (r) => {
      const problems = [];
      const kinds = r.problems.map((p) => p.kind);
      for (const kind of ['request-failed', 'script-failed', 'exception'])
        if (!kinds.includes(kind)) problems.push(`no ${kind} problem`);
      if (!r.lingering.some((u) => u.endsWith('/api/hang'))) problems.push('hang request not reported without its query');
      if (!r.problems.some((p) => p.detail.includes('/api/data'))) problems.push('exception URL removed entirely');
      return problems;
    },
    stderrNot: ['query-secret', 'frag-secret'], skipChrome: true },

  // Hidden parts: left out by default, listed after the visible text with --hidden.
  { name: 'hidden-default', path: '/static/hidden.html', has: ['Visible heading', 'Overview tab text', 'Visible footer'],
    not: ['Specs tab title', 'Hidden attribute text', 'Invisible but laid out text', 'hidden content'],
    skipChrome: true },
  { name: 'hidden', path: '/static/hidden.html', args: () => ['--hidden'],
    has: ['Visible heading', 'Visible footer', '--- hidden content', 'Specs tab title', 'Weight 2 kg',
      'section#specs.tab', 'Hidden attribute text', 'Invisible but laid out text', 'Text next to a script'],
    not: ['script source', '.x{}', 'hidden-input-value'],
    custom: (text) => {
      const [visible, hidden] = text.split('--- hidden content');
      const problems = [];
      if (!hidden) return ['no hidden section'];
      if (visible.includes('Specs tab title')) problems.push('hidden text in the visible part');
      for (const shown of ['Overview tab text', 'Visible footer', 'Visible heading'])
        if (hidden.includes(shown)) problems.push(`visible text "${shown}" in the hidden part`);
      return problems;
    },
    skipChrome: true },

  // Signed-in state. The cookie file and localStorage file are written for each run
  // (see signedInFiles) with made-up test values; servo-cli must never print them.
  { name: 'auth-cookie', path: '/static/account-cookie.html', args: (f) => ['--cookies', f.cookies],
    has: ['Account page for Fixture User', 'http-only cookie sent'], not: ['stale cookie sent', 'Sign in to continue'],
    report: (r) => r.login_required === false ? [] : ['login_required should be false'], skipChrome: true },
  { name: 'auth-cookie-missing', path: '/static/account-cookie.html', exit: 7, empty: true,
    report: (r) => r.login_required === true ? [] : ['login_required should be true'], skipChrome: true },
  { name: 'auth-token', path: '/static/account-token.html', args: (f) => ['--local-storage', f.storage],
    has: ['Token account page for Fixture User'], skipChrome: true },
  { name: 'auth-token-missing', path: '/static/account-token.html', exit: 7, empty: true,
    skipChrome: true },
  { name: 'auth-server-redirect', path: '/private/', args: (f) => ['--cookies', f.cookies],
    has: ['Private page for Fixture User'], skipChrome: true },
  { name: 'auth-server-redirect-missing', path: '/private/', exit: 7, empty: true,
    report: (r) => (r.last_url || '').includes('?') ? ['last_url must not include the query'] : [], skipChrome: true },
  // Sign-in pages found by their URL, and an article that only mentions a sign-in word.
  { name: 'auth-detect-loginpage', path: '/static/go-to.html#/static/LoginPage.html', exit: 7, empty: true, skipChrome: true },
  { name: 'auth-detect-article', path: '/static/go-to.html#/static/auth-best-practices.html', exit: 0,
    has: ['An article about authentication'], skipChrome: true },
  // A sign-in page whose URL has no sign-in word: only --login-pattern catches it.
  { name: 'auth-pattern-unknown', path: '/static/gate-redirect.html', has: ['Please identify yourself'], skipChrome: true },
  { name: 'auth-pattern', path: '/static/gate-redirect.html', args: () => ['--login-pattern', '/static/gate.html'],
    exit: 7, empty: true, skipChrome: true },
];

// Made-up test values, also known to server.mjs.
const TEST_SESSION = 'fixture-session-value';
const TEST_TOKEN = 'fixture-token-value';
const SECRETS = [TEST_SESSION, TEST_TOKEN];

// Write a Netscape cookie file and a localStorage file for the test server.
function signedInFiles(port) {
  const dir = mkdtempSync(join(tmpdir(), 'servo-cli-auth-'));
  const cookies = join(dir, 'cookies.txt');
  const expired = Math.floor(Date.now() / 1000) - 3600;
  const later = Math.floor(Date.now() / 1000) + 3600;
  writeFileSync(cookies, [
    '# Netscape HTTP Cookie File',
    `127.0.0.1\tFALSE\t/\tFALSE\t${later}\ttest_session\t${TEST_SESSION}`,
    `#HttpOnly_127.0.0.1\tFALSE\t/\tFALSE\t0\thttp_only_cookie\tyes`,
    `127.0.0.1\tFALSE\t/\tFALSE\t${expired}\texpired_cookie\told`,
    '',
  ].join('\n'));
  const storage = join(dir, 'local-storage.json');
  writeFileSync(storage, JSON.stringify({ [`http://127.0.0.1:${port}`]: { fixture_token: TEST_TOKEN, other: 'x "quoted" \u00e9' } }));
  return { cookies, storage };
}

function hasProblem(r, kind, needle) {
  return (r.problems || []).some((p) => p.kind === kind && p.detail.includes(needle)) ? [] : [`no ${kind} problem for ${needle}`];
}

const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const args = process.argv.slice(2);
const chromeMode = args.includes('--chrome');
const noVirtualTime = args.includes('--no-virtual-time');
const repeat = Number(process.env.REPEAT || 1);
const bin = args.find((a) => !a.startsWith('--')) ||
  join(import.meta.dirname, '../../../../target/release/servo-cli');

function startServer() {
  return new Promise((resolve) => {
    const proc = spawn(process.execPath, [join(import.meta.dirname, 'server.mjs')], { env: { ...process.env, PORT: '0' } });
    proc.stderr.on('data', (d) => process.stderr.write(d));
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

function readWithServoMd(url, extra = [], env = {}) {
  const r = spawnSync(bin, [url, '--timeout', '20', ...(noVirtualTime ? ['--no-virtual-time'] : []), ...extra],
    { encoding: 'utf8', timeout: 60000, env: { ...process.env, ...env } });
  const lines = (r.stderr || '').trim().split('\n');
  const last = lines.findLast((l) => l.startsWith('servo-cli-report ')) || '';
  let report = null;
  try { report = JSON.parse(last.slice('servo-cli-report '.length)); } catch {}
  return { text: r.stdout || '', code: r.status, report, fullStderr: r.stderr || '', stderr: lines.filter((l) => !l.startsWith('servo-cli-report ')).slice(-2).join(' | ') };
}

// STRESS=1: one busy process per core for the whole run.
const hogs = process.env.STRESS
  ? cpus().map(() => spawn(process.execPath, ['-e', 'for(;;){}'], { stdio: 'ignore' }))
  : [];

const norm = (t) => t.replace(/\s+/g, ' ');
const { proc, port } = await startServer();
const files = signedInFiles(port);
let failed = 0;
for (const c of cases.filter((c) => !process.env.ONLY || c.name.startsWith(process.env.ONLY))) {
  if (chromeMode && c.skipChrome) {
    console.log(`skip ${c.name.padEnd(22)}         (not checkable under Chrome virtual time)`);
    continue;
  }
  let first = null;
  let caseFailed = false;
  let worst = 0;
  for (let i = 0; i < repeat; i++) {
    const t0 = performance.now();
    const url = `http://127.0.0.1:${port}${c.path}`;
    const r = chromeMode ? readWithChrome(url) : readWithServoMd(url, c.args ? c.args(files) : [], c.env);
    const secs = (performance.now() - t0) / 1000;
    worst = Math.max(worst, secs);
    const text = norm(r.text);
    const problems = [];
    if (!chromeMode) {
      const want = c.exit ?? 0;
      if (r.code !== want) problems.push(`exit ${r.code}, expected ${want} (${r.stderr})`);
      if (!r.report) problems.push('no servo-cli-report line');
      else {
        if (c.end && !c.end.includes(r.report.end)) problems.push(`ended "${r.report.end}", expected ${c.end.join('/')}`);
        if (c.report) problems.push(...c.report(r.report));
      }
      if (c.maxSeconds && secs > c.maxSeconds) problems.push(`took ${secs.toFixed(1)}s > ${c.maxSeconds}s`);
      for (const secret of SECRETS) if (r.fullStderr.includes(secret)) problems.push('a test secret appears in stderr');
      for (const s of c.stderrNot || []) if (r.fullStderr.includes(s)) problems.push(`stderr shows "${s}"`);
    }
    for (const s of c.has || []) if (!text.includes(s)) problems.push(`missing "${s}"`);
    for (const s of c.not || []) if (text.includes(s)) problems.push(`still shows "${s}"`);
    if (c.custom) problems.push(...c.custom(text));
    if (c.empty && !chromeMode && text.trim() !== '') problems.push('stdout should be empty');
    for (const [s, n] of Object.entries(c.count || {})) {
      const got = text.split(s).length - 1;
      if (got !== n) problems.push(`"${s}" appears ${got}x, expected ${n}`);
    }
    // Repeated runs must agree exactly: same text, same way of ending.
    const fingerprint = `${r.code}|${r.report?.end}|${text}`;
    if (first === null) first = fingerprint;
    else if (fingerprint !== first) problems.push(`run ${i + 1} differs from run 1:\n    run 1: ${first.slice(0, 300)}\n    run ${i + 1}: ${fingerprint.slice(0, 300)}`);
    if (problems.length) {
      caseFailed = true;
      console.log(`FAIL ${c.name.padEnd(22)} ${secs.toFixed(1).padStart(5)}s  ${repeat > 1 ? `run ${i + 1}: ` : ''}${problems.join('; ')}`);
      break;
    }
  }
  if (caseFailed) failed++;
  else console.log(`ok   ${c.name.padEnd(22)} ${worst.toFixed(1).padStart(5)}s${repeat > 1 ? `  (${repeat} runs, slowest shown)` : ''}`);
}
proc.kill();
for (const h of hogs) h.kill();
console.log(failed ? `\n${failed} failed` : '\nall passed');
process.exit(failed ? 1 : 0);
