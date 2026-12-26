/**
 * What an aircraft declares, in the backend's words (readsb's): `general`, `nordo`, `unlawful`,
 * `lifeguard`, `minfuel`, `downed` or `reserved`. Empty when it declares nothing.
 *
 * A `/v1` row carries the answer in `emergency`. A `/v2` row carries the transponder's own status
 * and the squawk, and the same rule is applied here: the squawk decides first.
 */
export function emergencyOf(squawk: string, status: string): string {
  if (squawk === '7500') return 'unlawful';
  if (squawk === '7600') return 'nordo';
  if (squawk === '7700') return 'general';
  const s = status.trim().toLowerCase();
  return s && s !== 'none' ? s : '';
}

const LABEL: Record<string, string> = {
  general: 'General emergency',
  nordo: 'Radio failure',
  unlawful: 'Unlawful interference',
  downed: 'Downed aircraft',
  lifeguard: 'Medical flight',
  minfuel: 'Minimum fuel',
  reserved: 'Emergency status',
};

export const emergencyLabel = (emergency: string): string => LABEL[emergency] ?? 'Emergency status';

/** A medical flight and minimum fuel ask for priority. The rest are distress. */
export const isDistress = (emergency: string): boolean => !!emergency && emergency !== 'lifeguard' && emergency !== 'minfuel' && emergency !== 'reserved';

/** Only a squawk of four octal digits is shown. */
export const cleanSquawk = (v: unknown): string => (typeof v === 'string' && /^[0-7]{4}$/.test(v.trim()) ? v.trim() : '');
