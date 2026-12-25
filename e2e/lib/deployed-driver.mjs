// Runs the Worker that is deployed today, as its own bundle and unchanged, on scripted
// traffic. That build has no replay feature: it fetches its feeds and reads the real clock.
// So this module is loaded as the entry of the workerd config in its place and gives it,
// from outside, what the `replay` cargo feature gives the current build from inside:
//
//   - the clock is the real one plus an offset, kept in the same `replay_clock` table, so a
//     restart goes on at the replayed time whichever build ran last;
//   - a feed fetch gets the body posted for that feed, once, and an empty reply after that.
//     Nothing leaves the process: any other fetch is refused here, and workerd's config
//     allows no address anyway;
//   - the waits between a feed's calls are skipped.
//
// The entry Worker of that build passes `/v1/...` to the Durable Object, so the tick comes in
// as `POST /v1/__replay/tick`, which the wrapped object takes before the build's own router.
import * as bundle from './shim.js';

const RealDate = globalThis.Date;
const realNow = RealDate.now.bind(RealDate);
const realSetTimeout = globalThis.setTimeout;

let offsetMs = 0;
/** The body the next call of each feed gets, by feed name. */
let bodies = {};
let calls = {};

class ReplayDate extends RealDate {
  constructor(...args) {
    if (args.length === 0) super(realNow() + offsetMs);
    else super(...args);
  }
  static now() {
    return realNow() + offsetMs;
  }
}
globalThis.Date = ReplayDate;

// The build waits 1.1 s between adsb.fi calls and gives a fetch 10 s. The first is skipped,
// the second and the 75 s timer that keeps the object in memory are left alone.
globalThis.setTimeout = (fn, ms, ...rest) => realSetTimeout(fn, ms <= 5000 ? 0 : ms, ...rest);

const FEEDS = {
  'opensky-network.org': { name: 'opensky', empty: (now) => ({ time: Math.floor(now / 1000), states: null }) },
  'opendata.adsb.fi': { name: 'adsb.fi', empty: (now) => ({ ac: [], msg: 'No error', now, total: 0, ctime: now, ptime: 0 }) },
  'api.adsb.lol': { name: 'adsb.lol', empty: (now) => ({ ac: [], msg: 'No error', now, total: 0, ctime: now, ptime: 0 }) },
};

globalThis.fetch = async (input) => {
  const url = new URL(typeof input === 'string' ? input : input.url);
  const feed = FEEDS[url.hostname];
  if (!feed) throw new Error(`the replay allows no fetch of ${url.hostname}`);
  calls[feed.name] = (calls[feed.name] ?? 0) + 1;
  const body = bodies[feed.name] ?? JSON.stringify(feed.empty(ReplayDate.now()));
  delete bodies[feed.name];
  return new Response(body, { headers: { 'content-type': 'application/json' } });
};

const CLOCK_TABLE = 'CREATE TABLE IF NOT EXISTS replay_clock (id INTEGER PRIMARY KEY CHECK (id = 0), offset_ms INTEGER NOT NULL)';

export class Hub {
  constructor(state, env) {
    this.sql = state.storage.sql;
    // Before the build's own start reads the clock, as `replay::load_clock` does.
    this.sql.exec(CLOCK_TABLE);
    const stored = this.sql.exec('SELECT offset_ms FROM replay_clock').toArray();
    if (stored.length > 0) offsetMs = stored[0].offset_ms;
    else if (env.SKYTRACE_REPLAY_START_MS) offsetMs = Number(env.SKYTRACE_REPLAY_START_MS) - realNow();
    this.inner = new bundle.Hub(state, env);
  }

  async fetch(request) {
    const url = new URL(request.url);
    if (url.pathname !== '/v1/__replay/tick' || request.method !== 'POST') return this.inner.fetch(request);
    const tick = await request.json();
    offsetMs = tick.now_ms - realNow();
    this.sql.exec('INSERT OR REPLACE INTO replay_clock (id, offset_ms) VALUES (0, ?)', offsetMs);
    bodies = { ...tick.feeds };
    calls = {};
    const reply = await this.inner.fetch(new Request('https://hub/tick'));
    const log = await reply.json();
    const unused = Object.keys(bodies);
    bodies = {};
    return Response.json({ ...log, replay_calls: calls, replay_unused: unused }, { status: reply.status });
  }
}

export default bundle.default;
