#!/usr/bin/env node
// The end-to-end test of the backend, in one command:
//
//   node e2e/run.mjs              build both bundles, then run every test
//   node e2e/run.mjs --no-build   run the tests on the bundles already in e2e/.out
//   node e2e/run.mjs --no-load    leave out the 20,000-aircraft measurement
//
// It builds what a deployment builds (`wrangler deploy --dry-run` on backend/wrangler.toml,
// the web app included) and the same Worker with the `replay` feature, then runs both in a
// local workerd. No feed is polled and nothing is deployed. See README.md here.
import { spawnSync } from 'node:child_process';
import { readdirSync, rmSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const here = path.dirname(fileURLToPath(import.meta.url));
const backend = path.join(here, '..', 'backend');
const args = process.argv.slice(2);
const wrangler = path.join(here, 'node_modules', '.bin', 'wrangler');

function run(what, cmd, argv, options = {}) {
  console.log(`\n== ${what}`);
  const started = Date.now();
  const done = spawnSync(cmd, argv, { stdio: 'inherit', ...options, env: { ...process.env, WRANGLER_SEND_METRICS: 'false', ...options.env } });
  if (done.error) throw done.error;
  if (done.status !== 0) process.exit(done.status ?? 1);
  console.log(`== ${what}: ${((Date.now() - started) / 1000).toFixed(1)} s`);
}

function bundle(name, config, cwd, env) {
  const out = path.join(here, '.out', name);
  rmSync(out, { recursive: true, force: true });
  run(`bundle ${name}`, wrangler, ['deploy', '--dry-run', '--outdir', out, '--config', config], { cwd, env });
}

if (!args.includes('--no-build')) {
  // The deployed build: backend/wrangler.toml as it is, so the web app is embedded.
  bundle('prod', 'wrangler.toml', backend, {});
  // The same code with the replay feature. The site is left out: the tests of it use `prod`.
  bundle('replay', 'wrangler.replay.toml', here, { SKYTRACE_WEB: '0' });
}

const tests = readdirSync(path.join(here, 'test'))
  .filter((f) => f.endsWith('.test.mjs') && !(args.includes('--no-load') && f.startsWith('load')))
  .sort()
  .map((f) => path.join(here, 'test', f));
run('tests', process.execPath, ['--test', '--test-reporter=spec', '--test-concurrency=1', '--disable-warning=ExperimentalWarning', ...tests], { cwd: here });
