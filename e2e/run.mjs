#!/usr/bin/env node
// The end-to-end test of the backend, in one command:
//
//   node e2e/run.mjs              build the bundles, then run every test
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
 * The first backend that was deployed, built from its commit as that commit's own
 * `wrangler.toml` builds it. `test/upgrade.test.mjs` runs it before and after this branch's
 * build on one database, and asserts what that build did, so the ref stays where it is.
 */
const DEPLOYED_REF = process.env.SKYTRACE_E2E_DEPLOYED_REF || '087f3acfd49d4a5e8f27ac8658ad2153d026d406';
/**
 * The backend as it is deployed today: `main` at that deployment, built with the `replay`
 * feature from its own `e2e/wrangler.replay.toml`. `test/live.test.mjs` runs it before and
 * after this branch's build on one database. Move the ref at each deployment.
 */
const LIVE_REF = process.env.SKYTRACE_E2E_LIVE_REF || '30378dc5719cb99f71e081d8cd44348a1695f6ae';

/**
 * Bundles the backend of an older commit: `paths` of it are taken from git into
 * `.out/src/<commit>`, and `config`, a path in there, is what wrangler builds. Both older
 * builds share one cargo target folder, kept between runs: those commits never change, and
 * the second compiles only its own crate where the two lock the same dependencies.
 */
function bundleOld(name, ref, paths, config, env = {}) {
  const git = (argv, options) => {
    const done = spawnSync('git', argv, { cwd: path.join(here, '..'), encoding: 'utf8', ...options });
    if (done.status !== 0) throw new Error(`git ${argv.join(' ')}: ${done.stderr}`);
    return done.stdout;
  };
  const sha = git(['rev-parse', '--verify', `${ref}^{commit}`]).trim();
  const src = path.join(here, '.out', 'src', sha);
  if (!paths.every((p) => existsSync(path.join(src, p)))) {
    rmSync(src, { recursive: true, force: true });
    mkdirSync(src, { recursive: true });
    const archive = git(['archive', '--format=tar', sha, ...paths], { encoding: 'buffer', maxBuffer: 1 << 28 });
    const untar = spawnSync('tar', ['-x', '-C', src], { input: archive });
    if (untar.status !== 0) throw new Error(`tar: ${untar.stderr}`);
  }
  console.log(`\n== the ${name} backend is ${sha}`);
  const file = path.join(src, config);
  bundle(name, path.basename(file), path.dirname(file), { CARGO_TARGET_DIR: path.join(here, '.out', 'target-deployed'), ...env });
}

if (!args.includes('--no-build')) {
  // The deployed build: backend/wrangler.toml as it is, so the web app is embedded.
  bundle('prod', 'wrangler.toml', backend, {});
  // The same code with the replay feature. The site is left out: the tests of it use `prod`.
  bundle('replay', 'wrangler.replay.toml', here, { SKYTRACE_WEB: '0' });
  bundleOld('deployed', DEPLOYED_REF, ['backend'], 'backend/wrangler.toml');
  // The routes table is packed from a file outside `backend`, and the site is left out.
  bundleOld('live', LIVE_REF, ['backend', 'e2e/wrangler.replay.toml', 'apps/android/data/vrs-routes.txt.gz'], 'e2e/wrangler.replay.toml', { SKYTRACE_WEB: '0' });
}

const tests = readdirSync(path.join(here, 'test'))
  .filter((f) => f.endsWith('.test.mjs') && !(args.includes('--no-load') && f.startsWith('load')))
  .sort()
  .map((f) => path.join(here, 'test', f));
run('tests', process.execPath, ['--test', '--test-reporter=spec', '--test-concurrency=1', '--disable-warning=ExperimentalWarning', ...tests], { cwd: here });
