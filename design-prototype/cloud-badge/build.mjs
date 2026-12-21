import { readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import path from 'node:path';
import { createRequire } from 'node:module';

const dir = fileURLToPath(new URL('.', import.meta.url));
const root = path.resolve(dir, '../..');

const cssFiles = [
  'src/tokens.css',
  'src/styles/base.css',
  'src/styles/pages.css',
  'src/App/views/membership.css',
  'src/App/views/tier-badge.css',
];

const css = (
  await Promise.all(cssFiles.map((f) => readFile(path.join(root, f), 'utf8')))
).join('\n\n');

// 图标直接取 lucide-react 的真实 path，避免手抄
const require = createRequire(path.join(root, 'package.json'));
const lucideDir = path.dirname(require.resolve('lucide-react/package.json'));
const iconNames = ['crown', 'gem', 'sparkles', 'shield', 'cloud'];
const icons = {};
for (const n of iconNames) {
  const src = await readFile(path.join(lucideDir, 'dist/esm/icons/' + n + '.js'), 'utf8');
  const parts = [];
  for (const m of src.matchAll(/\[\s*"(path|circle|rect|line|polyline|polygon|ellipse)",\s*\{([\s\S]*?)\}\s*\]/g)) {
    const tag = m[1];
    const attrs = {};
    for (const a of m[2].matchAll(/(\w+):\s*"([^"]+)"/g)) attrs[a[1]] = a[2];
    const keys = Object.keys(attrs).filter((k) => k !== 'key');
    parts.push('<' + tag + ' ' + keys.map((k) => k + '="' + attrs[k] + '"').join(' ') + '/>');
  }
  if (!parts.length) throw new Error('no icon nodes parsed for ' + n);
  icons[n] = parts.join('');
}

const template = await readFile(path.join(dir, 'template.html'), 'utf8');
const html = template
  .replace('/* __APP_CSS__ */', () => css)
  .replace('/* __ICONS_JSON__ */', () => JSON.stringify(icons));

await writeFile(path.join(root, 'design-prototype/cloud-badge.html'), html);
console.log('Built design-prototype/cloud-badge.html (reuses real tokens/topbar CSS + tier-badge.css + lucide icons).');
