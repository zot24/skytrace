// The favourites of this browser: aircraft, flight numbers and airports. There are no accounts, so they are
// kept in localStorage and nowhere else. Nothing here touches the page: test/stars.test.ts runs it in node.

export type StarKind = 'aircraft' | 'flight' | 'airport';

export type Star = {
  kind: StarKind;
  /** An aircraft's 24-bit address in lower case, a callsign or flight number, or an airport's ICAO code. */
  id: string;
  /** What to call it before the backend has answered: a registration, a flight number, an airport's name. */
  name: string;
  /** When it was starred, which is its place in the list. */
  at: number;
};

export type StarData = { alerts: boolean; stars: Star[] };

export const STARS_KEY = 'skytrace.favourites';
const VERSION = 1;
/** Of all kinds together. The addresses go into one request, and the list is one a person reads. */
export const STAR_LIMIT = 50;
const NAME_MAX = 60;

export const NOTHING: StarData = { alerts: false, stars: [] };

const FORM: Record<StarKind, RegExp> = { aircraft: /^[0-9a-f]{6}$/, flight: /^[A-Z0-9]{2,8}$/, airport: /^[A-Z0-9-]{2,8}$/ };

/** The one form an id is kept in. Null for what the backend could not be asked about. */
export function starId(kind: StarKind, id: string): string | null {
  const form = kind === 'aircraft' ? id.trim().toLowerCase() : kind === 'flight' ? id.toUpperCase().replace(/\s+/g, '') : id.trim().toUpperCase();
  return FORM[kind].test(form) ? form : null;
}

/** What is stored, or `NOTHING`. One damaged entry is left out; data of a version this page does not know is not read. */
export function parseStars(raw: string | null): StarData {
  let body: unknown;
  try {
    body = JSON.parse(raw || 'null');
  } catch {
    return NOTHING;
  }
  const b = (body && typeof body === 'object' ? body : {}) as Record<string, unknown>;
  if (b.v !== VERSION || !Array.isArray(b.stars)) return NOTHING;
  const stars = new Map<string, Star>();
  for (const row of b.stars as unknown[]) {
    const r = (row && typeof row === 'object' ? row : {}) as Record<string, unknown>;
    const kind = r.kind === 'aircraft' || r.kind === 'flight' || r.kind === 'airport' ? r.kind : null;
    const id = kind && typeof r.id === 'string' ? starId(kind, r.id) : null;
    if (!kind || !id || stars.has(`${kind}/${id}`)) continue;
    stars.set(`${kind}/${id}`, { kind, id, name: nameOf(typeof r.name === 'string' ? r.name : '', id), at: typeof r.at === 'number' && Number.isFinite(r.at) ? r.at : 0 });
  }
  return { alerts: b.alerts === true, stars: sorted([...stars.values()]).slice(0, STAR_LIMIT) };
}

export const formatStars = (data: StarData): string => JSON.stringify({ v: VERSION, alerts: data.alerts, stars: data.stars });

const nameOf = (name: string, id: string) => name.trim().slice(0, NAME_MAX) || id.toUpperCase();
const sorted = (stars: Star[]) => stars.sort((a, b) => a.at - b.at);

export type StorageLike = Pick<Storage, 'getItem' | 'setItem'>;
export type Added = 'added' | 'already' | 'full' | 'refused';

/**
 * The favourites as this tab sees them. Every change is read again from storage first, so two tabs that
 * star something in the same moment both keep it. `kept` turns false once storage refuses, as in some
 * private windows: the favourites then last as long as the page, and the list says so.
 */
export class Stars {
  kept = true;
  private data: StarData = NOTHING;
  private listeners: (() => void)[] = [];
  private storage: () => StorageLike;
  private now: () => number;

  constructor(storage: () => StorageLike, now: () => number = Date.now) {
    this.storage = storage;
    this.now = now;
    this.read();
  }

  get alerts(): boolean {
    return this.data.alerts;
  }

  list(kind?: StarKind): Star[] {
    return this.data.stars.filter((star) => !kind || star.kind === kind);
  }

  has(kind: StarKind, id: string): boolean {
    const key = starId(kind, id);
    return this.data.stars.some((star) => star.kind === kind && star.id === key);
  }

  add(kind: StarKind, id: string, name: string): Added {
    const key = starId(kind, id);
    if (!key) return 'refused';
    return this.restore({ kind, id: key, name: nameOf(name, key), at: this.now() });
  }

  /** Puts back what `remove` gave, in its old place. */
  restore(star: Star): Added {
    this.read();
    if (this.has(star.kind, star.id)) return 'already';
    if (this.data.stars.length >= STAR_LIMIT) return 'full';
    this.write({ ...this.data, stars: sorted([...this.data.stars, star]) });
    return 'added';
  }

  remove(kind: StarKind, id: string): Star | null {
    this.read();
    const key = starId(kind, id);
    const gone = this.data.stars.find((star) => star.kind === kind && star.id === key);
    if (!gone) return null;
    this.write({ ...this.data, stars: this.data.stars.filter((star) => star !== gone) });
    return gone;
  }

  setAlerts(on: boolean): void {
    this.read();
    this.write({ ...this.data, alerts: on });
  }

  onChange(tell: () => void): void {
    this.listeners.push(tell);
  }

  /** A `storage` event: another tab wrote `key`. Null when the site's data was cleared. */
  stored(key: string | null): void {
    if (key !== null && key !== STARS_KEY) return;
    this.read();
    for (const tell of this.listeners) tell();
  }

  private read(): void {
    // What could not be written is only here: storage is not asked again, or it would undo it.
    if (!this.kept) return;
    try {
      this.data = parseStars(this.storage().getItem(STARS_KEY));
    } catch {
      this.kept = false;
    }
  }

  private write(data: StarData): void {
    this.data = data;
    if (this.kept) {
      try {
        this.storage().setItem(STARS_KEY, formatStars(data));
      } catch {
        this.kept = false;
      }
    }
    for (const tell of this.listeners) tell();
  }
}
