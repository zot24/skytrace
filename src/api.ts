import { retryAfterSeconds } from './poll.ts';

/** `status` is 0 when no answer came: offline, a timeout, or a body that is not JSON. */
export class ApiError extends Error {
  status: number;
  retryAfterS: number | null;

  constructor(status: number, retryAfterS: number | null = null) {
    super(status ? `HTTP ${status}` : 'no answer');
    this.status = status;
    this.retryAfterS = retryAfterS;
  }
}

const TIMEOUT_MS = 12_000;

/** One GET of JSON from the backend. Never cached: positions are only good for seconds. */
export async function getJson(base: string, path: string, signal?: AbortSignal): Promise<unknown> {
  const control = new AbortController();
  const stop = () => control.abort();
  const timer = setTimeout(stop, TIMEOUT_MS);
  signal?.addEventListener('abort', stop, { once: true });
  try {
    const res = await fetch(base + path, { signal: control.signal, cache: 'no-store', credentials: 'omit', headers: { accept: 'application/json' } });
    if (!res.ok) throw new ApiError(res.status, retryAfterSeconds(res.headers.get('retry-after')));
    return await res.json();
  } catch (error) {
    if (error instanceof ApiError) throw error;
    throw new ApiError(0);
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', stop);
  }
}
