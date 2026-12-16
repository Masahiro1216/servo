// After `vite build`: server-render src/ssr-app.js into the built SSR page,
// so it ships real markup that the client then hydrates.
import { readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createElement } from 'react';
import { renderToString } from 'react-dom/server';
import App from './src/ssr-app.js';

const file = join(import.meta.dirname, 'dist/pages/ssr/index.html');
const html = readFileSync(file, 'utf8');
if (!html.includes('<!--ssr-outlet-->')) throw new Error('ssr outlet missing');
writeFileSync(file, html.replace('<!--ssr-outlet-->', renderToString(createElement(App))));
console.log('prerendered', file);

// The minified bundles drop license comments, so ship the licenses of every
// runtime dependency next to them.
import { execFileSync } from 'node:child_process';
const runtimeDeps = execFileSync('npm', ['ls', '--omit=dev', '--all', '--parseable'], { cwd: import.meta.dirname, encoding: 'utf8' })
  .trim().split('\n').slice(1).sort();
const notices = runtimeDeps.map((dir) => {
  const pkg = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
  const lic = readdirSync(dir).find((f) => /^licen[cs]e/i.test(f));
  if (!lic) throw new Error(`no license file in ${pkg.name}`);
  return `${pkg.name}@${pkg.version} (${pkg.license})\n\n${readFileSync(join(dir, lic), 'utf8').trim()}\n`;
});
writeFileSync(join(import.meta.dirname, 'dist/THIRD_PARTY_LICENSES.txt'),
  `Third-party code bundled in dist/assets:\n\n${notices.join('\n' + '-'.repeat(72) + '\n\n')}`);
console.log('licenses for', runtimeDeps.length, 'packages');
