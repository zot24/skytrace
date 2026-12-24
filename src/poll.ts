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

export function retryAfterSeconds(header: string | null): number | null {
  if (!header) return null;
  const n = Number(header);
  return Number.isFinite(n) && n >= 0 ? n : null;
}
