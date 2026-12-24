export const POINT_EVERY_MS = 5_000;
export const WIDE_EVERY_MS = 30_000;
const FAIL_BASE_MS = 3_000;
const FAIL_CAP_MS = 60_000;

/** When to ask again: the steady interval after a good reply, doubling waits after failures, never sooner than `Retry-After`. */
export function nextDelay(failures: number, everyMs: number, retryAfterS: number | null = null): number {
  const backoff = failures <= 0 ? everyMs : Math.min(FAIL_CAP_MS, FAIL_BASE_MS * 2 ** Math.min(10, failures - 1));
  const asked = retryAfterS !== null && retryAfterS > 0 ? Math.min(retryAfterS * 1000, 10 * 60_000) : 0;
  return Math.max(backoff, asked);
}

const MIN_GAP_MS = 1_000;

/**
 * How long to wait before a request that is wanted in `ms`: never sooner than a second after the
 * last request at `requestAt`, never ahead of the backoff after failures, and never before
 * `holdUntil`, the time a `Retry-After` asked for.
 */
export function waitBefore(ms: number, now: number, requestAt: number, failures: number, holdUntil: number): number {
  const backoff = failures > 0 ? requestAt + nextDelay(failures, 0) - now : 0;
  return Math.max(ms, backoff, requestAt + MIN_GAP_MS - now, holdUntil - now, 0);
}

/** Until when a reply's `Retry-After` asks for no request at all. 0 when it asked for nothing. */
export function heldUntil(now: number, retryAfterS: number | null): number {
  const wait = nextDelay(0, 0, retryAfterS);
  return wait > 0 ? now + wait : 0;
}

export function retryAfterSeconds(header: string | null): number | null {
  if (!header) return null;
  const n = Number(header);
  return Number.isFinite(n) && n >= 0 ? n : null;
}
