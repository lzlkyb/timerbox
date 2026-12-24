import { build } from 'vite';
import react from '@vitejs/plugin-react';
import { writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
const file = (name) => fileURLToPath(new URL(name, import.meta.url));
const result = await build({
  configFile: false,
  root: file('../..'),
  publicDir: false,
  plugins: [
    react(),
    {
      name: 'offline',
      resolveId(id) {
        if (id.startsWith('@tauri-apps/')) return file('../task-flow/native.ts');
      },
    },
  ],
  define: { 'process.env.NODE_ENV': '"production"' },
  build: {
    write: false,
    cssCodeSplit: false,
    lib: { entry: file('main.tsx'), name: 'CreateReview', formats: ['iife'] },
  },
});
const { output } = Array.isArray(result) ? result[0] : result;
const css = output.find((x) => x.fileName.endsWith('.css')).source;
const js = output.find((x) => x.type === 'chunk').code.replace(/<\/script/gi, '<\\/script');
await writeFile(
  file('../create-review.html'),
  `<!doctype html><html lang="zh-CN" data-theme="light"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; form-action 'none'; base-uri 'none'"><title>TimerBox · 新建任务设计对比</title><style>${css}</style></head><body><div class="app"><div id="root"></div></div><script>${js}</script></body></html>`,
);
