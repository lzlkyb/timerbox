import { build } from 'vite';
import react from '@vitejs/plugin-react';
import { writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';

const dir = fileURLToPath(new URL('.', import.meta.url));
const result = await build({
  configFile: false,
  root: path.resolve(dir, '../..'),
  publicDir: false,
  plugins: [
    react(),
    {
      name: 'preview-native-boundary',
      resolveId(id) {
        if (id.startsWith('@tauri-apps/')) return path.join(dir, 'native.ts');
      },
    },
  ],
  build: {
    write: false,
    minify: true,
    cssCodeSplit: false,
    lib: { entry: path.join(dir, 'main.tsx'), name: 'TimerBoxMembershipPreview', formats: ['iife'] },
    rollupOptions: { output: { inlineDynamicImports: true } },
  },
  define: { 'process.env.NODE_ENV': JSON.stringify('production') },
});
const output = (Array.isArray(result) ? result[0] : result).output;
const code = output.find((x) => x.type === 'chunk').code.replace(/<\/script/gi, '<\\/script');
const css = output
  .filter((x) => x.type === 'asset' && x.fileName.endsWith('.css'))
  .map((x) => x.source)
  .join('\n');
await writeFile(
  path.resolve(dir, '../membership.html'),
  '<!doctype html><html lang="zh-CN" data-theme="light"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta http-equiv="Content-Security-Policy" content="default-src \'none\'; script-src \'unsafe-inline\'; style-src \'unsafe-inline\'; img-src data:; font-src data:; connect-src \'none\'; form-action \'none\'; base-uri \'none\'"><title>TimerBox · 会员体系界面设计稿</title><style>' +
    css +
    '</style></head><body><div id="root"></div><script>' +
    code +
    '</script></body></html>',
);
console.log('Built design-prototype/membership.html using current app styles and cloud center structure.');
