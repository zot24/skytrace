// The live picture is in memory only. When a tick takes more than a minute the host skips the next one, and with
// nobody looking at the map nothing asks the Worker anything until 120 s after that tick began. It has to be there
// still. This takes two minutes, because the silence is what is tested.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { after, it } from 'node:test';
import { AIRPORTS, MIN, aircraft, flight, replies } from '../lib/feed.mjs';
import { Backend } from '../lib/workerd.mjs';

const SILENCE_MS = 125_000;
const T0 = Date.now();
const flies = aircraft({
  hex: '400010', callsign: 'BAW10', reg: 'G-AAAB', type: 'A320',
  phases: [[0, 60, flight(AIRPORTS.EGLL, [55.95, -3.3725], 0, 58, 30000)]],
});
const dir = mkdtempSync(path.join(tmpdir(), 'skytrace-e2e-idle-'));
const backend = new Backend({ bundle: 'replay', dir, vars: { SKYTRACE_REPLAY: '1', SKYTRACE_REPLAY_START_MS: String(T0 - 5000), PERMITTED_FEEDS: 'adsb.fi,opensky' } });

after(async () => {
  await backend.stop();
  rmSync(dir, { recursive: true, force: true });
});

it('the live picture outlasts a skipped minute in which nobody asks for anything', async () => {
  await backend.start();
  await backend.tick(T0 + 10 * MIN, replies([flies.at(10)], T0 + 10 * MIN));
  assert.equal((await backend.get('/health')).live, 1);
  await new Promise((resolve) => setTimeout(resolve, SILENCE_MS));
  assert.equal((await backend.get('/health')).live, 1, 'the aircraft is gone after the silence');
});
