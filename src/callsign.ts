/**
 * A callsign as a reply gave it, or '' when it names nothing. A transponder with no callsign set
 * sends filler, and adsb.lol and an older backend pass it on: `00000000`, spaces, `@@@@@@@@`,
 * dashes. So a callsign counts only when it has a letter, or a digit other than 0. The backend
 * applies the same rule to its feeds.
 */
export function cleanCallsign(v: unknown): string {
  const s = typeof v === 'string' ? v.trim() : '';
  return /[1-9A-Za-z]/.test(s) ? s : '';
}
