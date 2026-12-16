// Test server for the React fixtures (no dependencies).
//   /<page>/...            -> dist/pages/<page>/index.html (SPA fallback)
//   /assets/*              -> built chunks
//   /api/items?ms=         -> two items after an optional delay
//   /api/fail?ms=          -> HTTP 500 after an optional delay
//   /api/articles/:id?ms=  -> one article after an optional delay
//   /api/sse               -> server-sent events every 200 ms, forever
//   /api/hang              -> never answers
//   /static/*.html         -> hand-written pages in static/ (no build step)
// JITTER=<ms> adds a random 0..ms delay to every /api answer, to check that
// output does not depend on response speed (answer order is kept by pages).
// Prints "listening <port>" once ready. PORT=0 picks a free port.
import { createServer } from 'node:http';
import { readFile } from 'node:fs/promises';
import { extname, join, normalize } from 'node:path';

const dist = join(import.meta.dirname, 'dist');
const types = { '.html': 'text/html; charset=utf-8', '.js': 'text/javascript', '.css': 'text/css' };
const staticDir = join(import.meta.dirname, 'static');
const jitter = Number(process.env.JITTER || 0);
const later = (ms, fn) => setTimeout(fn, (Number(ms) || 0) + Math.floor(Math.random() * jitter));
const json = (res, status, body) => {
  res.writeHead(status, { 'content-type': 'application/json' });
  res.end(JSON.stringify(body));
};

const server = createServer(async (req, res) => {
  const url = new URL(req.url, 'http://x');
  const ms = url.searchParams.get('ms');
  const p = url.pathname;
  if (p === '/api/items')
    return later(ms, () => json(res, 200, { items: [{ id: 1, title: 'Alpha item' }, { id: 2, title: 'Beta item' }] }));
  if (p === '/api/fail') return later(ms, () => json(res, 500, { error: 'boom' }));
  const article = p.match(/^\/api\/articles\/(\d+)$/);
  if (article)
    return later(ms, () => json(res, 200, { title: `Article ${article[1]} title`, body: `Body of article ${article[1]}.` }));
  if (p === '/api/hang') return; // keep the connection open, never answer
  if (p === '/api/sse') {
    res.writeHead(200, { 'content-type': 'text/event-stream', 'cache-control': 'no-cache' });
    const t = setInterval(() => res.write(`data: ${Date.now()}\n\n`), 200);
    return req.on('close', () => clearInterval(t));
  }
  const safe = normalize(p).replace(/^(\.\.[/\\])+/, '');
  const file = safe.startsWith('/static/') ? join(staticDir, safe.slice('/static/'.length))
    : extname(safe) ? join(dist, safe) : join(dist, 'pages', safe.split('/')[1] || '', 'index.html');
  try {
    const body = await readFile(file);
    res.writeHead(200, { 'content-type': types[extname(file)] || 'application/octet-stream' });
    res.end(body);
  } catch {
    res.writeHead(404);
    res.end('not found');
  }
});
server.listen(Number(process.env.PORT || 0), '127.0.0.1', () => console.log(`listening ${server.address().port}`));
