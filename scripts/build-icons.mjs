// Renders public/icon.svg to the PNG icons the web app manifest names. Run with `npm run icons`.
import { readFileSync, writeFileSync } from 'node:fs';
import { launch } from './chromium.mjs';

const svg = readFileSync('public/icon.svg', 'utf8');
// A maskable icon is cropped to a circle or squircle: full-bleed background, artwork inside the middle 80%.
const maskable = svg
  .replace('rx="96"', 'rx="0"')
  .replace(/(<path[\s\S]*<\/svg>)/, (rest) => `<g transform="translate(256 256) scale(0.74) translate(-256 -256)">${rest.replace('</svg>', '')}</g></svg>`);

const browser = await launch();
try {
  for (const [name, size, source] of [['icon-192.png', 192, svg], ['icon-512.png', 512, svg], ['icon-maskable-512.png', 512, maskable]]) {
    const page = await browser.newPage({ viewport: { width: size, height: size }, deviceScaleFactor: 1 });
    await page.setContent(`<style>html,body{margin:0;background:transparent}svg{display:block;width:${size}px;height:${size}px}</style>${source}`);
    writeFileSync(`public/${name}`, await page.screenshot({ type: 'png', omitBackground: true }));
    await page.close();
    console.log(`public/${name}`);
  }
} finally {
  await browser.close();
}
