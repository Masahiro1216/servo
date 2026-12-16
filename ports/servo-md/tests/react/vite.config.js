import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { readdirSync } from 'node:fs';
import { resolve } from 'node:path';

// One production build (minified, hashed, code-split) for every page in pages/.
const pages = Object.fromEntries(
  readdirSync(resolve(import.meta.dirname, 'pages')).map((name) => [
    name,
    resolve(import.meta.dirname, 'pages', name, 'index.html'),
  ]),
);

export default defineConfig({
  plugins: [react()],
  build: { outDir: 'dist', emptyOutDir: true, rollupOptions: { input: pages } },
});
