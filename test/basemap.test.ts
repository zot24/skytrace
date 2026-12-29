import assert from 'node:assert/strict';
import { describe, it } from 'node:test';
import { loadStyle, plainStyle } from '../src/basemap.ts';

const STYLE = { version: 8, sources: {}, layers: [{ id: 'bg', type: 'background' }] };
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status });

/** Answers each request with the next of `replies`, and keeps what was asked and waited. */
function server(replies: (() => Response | Promise<Response>)[]) {
  const asked: string[] = [];
  const waited: number[] = [];
  let failures = 0;
  const get = (async (url: string) => {
    asked.push(url);
    return replies[asked.length - 1]!();
  }) as unknown as typeof fetch;
  const pause = async (ms: number) => void waited.push(ms);
  return { asked, waited, get, pause, onFailure: () => void failures++, failures: () => failures };
}
const down = () => Promise.reject(new TypeError('fetch failed'));

describe('the basemap style', () => {
  it('is fetched once when the server answers', async () => {
    const s = server([() => json(STYLE)]);
    assert.deepEqual(await loadStyle('dark', () => true, s.onFailure, s.get, s.pause), STYLE);
    assert.deepEqual([s.asked, s.waited, s.failures()], [['https://tiles.openfreemap.org/styles/dark'], [], 0]);
  });

  it('is asked for again after a refusal, an error and a page that is no style, and says so once', async () => {
    const s = server([down, () => json({}, 503), () => new Response('<html>Sign in</html>'), () => json({ hello: 1 }), () => json(STYLE)]);
    assert.deepEqual(await loadStyle('light', () => true, s.onFailure, s.get, s.pause), STYLE);
    assert.deepEqual([s.asked.length, s.waited, s.failures()], [5, [2_000, 5_000, 15_000, 30_000], 1]);
  });

  it('is dropped when another one was chosen meanwhile, and not asked for again', async () => {
    let wanted = true;
    const late = server([() => ((wanted = false), json(STYLE))]);
    assert.equal(await loadStyle('dark', () => wanted, late.onFailure, late.get, late.pause), null);
    wanted = true;
    const failing = server([() => ((wanted = false), down())]);
    assert.equal(await loadStyle('dark', () => wanted, failing.onFailure, failing.get, failing.pause), null);
    assert.deepEqual([failing.asked.length, failing.failures()], [1, 0]);
  });

  it('of the satellite map needs no request', async () => {
    const s = server([]);
    const style = await loadStyle('satellite', () => true, s.onFailure, s.get, s.pause);
    assert.ok(style && 'eox' in style.sources);
    assert.deepEqual(s.asked, []);
  });

  it('has a plain stand-in that loads nothing', () => {
    for (const id of ['dark', 'light', 'satellite'] as const) assert.deepEqual([plainStyle(id).sources, plainStyle(id).layers.length], [{}, 1]);
  });
});
