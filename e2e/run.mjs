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
import { existsSync, mkdirSync, readdirSync, rmSync } from 'node:fs';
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

/**
 * The backend as it is deployed today, built from its commit as that commit's own
 * `wrangler.toml` builds it. `test/upgrade.test.mjs` runs it before and after this branch's
 * build on one database. Move the ref at each deployment.
 */
const DEPLOYED_REF = process.env.SKYTRACE_E2E_DEPLOYED_REF || '087f3acfd49d4a5e8f27ac8658ad2153d026d406';

function bundleDeployed() {
  const git = (argv, options) => {
    const done = spawnSync('git', argv, { cwd: path.join(here, '..'), encoding: 'utf8', ...options });
    if (done.status !== 0) throw new Error(`git ${argv.join(' ')}: ${done.stderr}`);
    return done.stdout;
  };
  const sha = git(['rev-parse', '--verify', `${DEPLOYED_REF}^{commit}`]).trim();
  const src = path.join(here, '.out', 'src', sha);
  if (!existsSync(path.join(src, 'backend', 'wrangler.toml'))) {
    rmSync(src, { recursive: true, force: true });
    mkdirSync(src, { recursive: true });
    const archive = git(['archive', '--format=tar', sha, 'backend'], { encoding: 'buffer', maxBuffer: 1 << 28 });
    const untar = spawnSync('tar', ['-x', '-C', src], { input: archive });
    if (untar.status !== 0) throw new Error(`tar: ${untar.stderr}`);
  }
  console.log(`\n== the deployed backend is ${sha}`);
  // Its own target folder, kept between runs: that commit never changes.
  bundle('deployed', 'wrangler.toml', path.join(src, 'backend'), { CARGO_TARGET_DIR: path.join(here, '.out', 'target-deployed') });
}

if (!args.includes('--no-build')) {
  // The deployed build: backend/wrangler.toml as it is, so the web app is embedded.
  bundle('prod', 'wrangler.toml', backend, {});
  // The same code with the replay feature. The site is left out: the tests of it use `prod`.
  bundle('replay', 'wrangler.replay.toml', here, { SKYTRACE_WEB: '0' });
  bundleDeployed();
}

const tests = readdirSync(path.join(here, 'test'))
  .filter((f) => f.endsWith('.test.mjs') && !(args.includes('--no-load') && f.startsWith('load')))
  .sort()
  .map((f) => path.join(here, 'test', f));
run('tests', process.execPath, ['--test', '--test-reporter=spec', '--test-concurrency=1', '--disable-warning=ExperimentalWarning', ...tests], { cwd: here });
