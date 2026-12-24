// Starts Playwright's Chromium on machines without its system libraries installed: when a folder of
// unpacked Debian packages exists at SKYTRACE_CHROMIUM_ROOT (default /data/tools/chromium-root), its
// libraries and fonts are used. On a normal machine this does nothing special.
import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium } from 'playwright';

export async function launch() {
  const root = process.env.SKYTRACE_CHROMIUM_ROOT || '/data/tools/chromium-root';
  const libs = [`${root}/usr/lib/x86_64-linux-gnu`, `${root}/lib/x86_64-linux-gnu`].filter((dir) => existsSync(dir));
  const hasGlib = (spawnSync('ldconfig', ['-p'], { encoding: 'utf8' }).stdout || '').includes('libglib-2.0.so.0');
  if (libs.length && !hasGlib) {
    process.env.LD_LIBRARY_PATH = [...libs, process.env.LD_LIBRARY_PATH].filter(Boolean).join(':');
  }
  const fonts = `${root}/usr/share/fonts`;
  if (!existsSync('/etc/fonts/fonts.conf') && existsSync(fonts)) {
    const cache = join(tmpdir(), 'skytrace-fontconfig');
    mkdirSync(cache, { recursive: true });
    const conf = join(tmpdir(), 'skytrace-fonts.conf');
    writeFileSync(conf, `<?xml version="1.0"?>\n<fontconfig><dir>${fonts}</dir><cachedir>${cache}</cachedir></fontconfig>\n`);
    process.env.FONTCONFIG_FILE = conf;
  }
  return chromium.launch({
    headless: true,
    args: ['--use-gl=angle', '--use-angle=swiftshader', '--enable-unsafe-swiftshader', '--ignore-gpu-blocklist', '--enable-webgl', '--disable-dev-shm-usage'],
  });
}
