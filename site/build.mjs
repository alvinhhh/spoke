import { copyFile, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { build } from 'esbuild';
import sharp from 'sharp';
import { icon } from './src/icons.mjs';
import { guide } from './src/guide.mjs';
import { gallery } from './src/gallery.js';

process.chdir(import.meta.dirname);
const read = path => readFile(path, 'utf8');
const output = (path, data) => writeFile('dist/' + path, data);
await rm('dist', { recursive: true, force: true });
await mkdir('dist/images', { recursive: true });
const html = (await read('src/index.html')).replace(/{{(\w+)}}/g, (_, name) => icon(name));
const font = 'node_modules/@fontsource-variable/inter';
const notices = [
  'Spoke and app screenshots • https://github.com/alvinhhh/spoke',
  await read('../LICENSE'),
  'Brand icons • SVG Logos and Simple Icons (CC0 1.0). Trademarks belong to their respective owners.',
  await read(font + '/LICENSE'),
  await read('node_modules/@chenglou/pretext/LICENSE'),
];
await Promise.all([
  ...['privacy', 'support'].map(async path =>
    output(path + '.html', guide(path, await read('src/' + path + '.html')))),
  output('index.html', html), output('notices.txt', notices.join('\n\n')),
  output('robots.txt', 'User-agent: *\nAllow: /\n'),
  copyFile(font + '/files/inter-latin-wght-normal.woff2', 'dist/inter.woff2'),
  copyFile('../assets/icon.svg', 'dist/icon.svg'),
  copyFile('src/_headers', 'dist/_headers'),
  copyFile('src/404.html', 'dist/404.html'),
  sharp('../assets/icon.svg', { density: 288 }).resize(180).png().toFile('dist/apple-touch-icon.png'),
  ...['js','css'].map(ext => build({
    entryPoints: ['src/site.' + ext], outfile: 'dist/site.' + ext,
    bundle: true, minify: true, target: ['safari16', 'chrome110', 'firefox115'],
    external: ['/inter.woff2'],
  })),
]);
// Only the public, synthetic mailbox screenshots referenced by the page are included.
const images = new Set(['mac-inbox-dark', ...Object.values(gallery).flat().map(([file]) => file)]);
for (const name of images) {
  const phone = /^(iphone|android)-/.test(name);
  await sharp('../.github/readme/' + name + '.png')
    .resize({ width: phone ? 880 : 2200, withoutEnlargement: true })
    .webp({ lossless: true, effort: 4 }).toFile('dist/images/' + name + '.webp');
}
const screen = async (name, width) => {
  const png = await sharp('dist/images/' + name + '.webp').resize(width).png().toBuffer();
  return 'data:image/png;base64,' + png.toString('base64');
};
const desktop = await screen('mac-inbox-dark', 1440);
const phone = await screen('android-thread-dark', 470);
const brand = await readFile('dist/apple-touch-icon.png');
const card = await read('src/share.svg');
await sharp(Buffer.from(card.replace('MAC_SHOT', desktop).replace('PHONE_SHOT', phone)
  .replace('BRAND_ICON', 'data:image/png;base64,' + brand.toString('base64'))),
  {density: 144}).resize(1200, 630).png().toFile('dist/share.png');
