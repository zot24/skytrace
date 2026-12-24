/** The shape an aircraft is drawn with, from its ICAO type code or, failing that, its ADS-B emitter category. */
export type Kind = 'wide' | 'narrow' | 'regional' | 'bizjet' | 'turboprop' | 'light' | 'heli' | 'glider' | 'balloon' | 'vehicle' | 'unknown';

export const KINDS: Kind[] = ['wide', 'narrow', 'regional', 'bizjet', 'turboprop', 'light', 'heli', 'glider', 'balloon', 'vehicle', 'unknown'];

const EXACT: Record<string, Kind> = {
  A310: 'wide', A300: 'wide', A306: 'wide', A3ST: 'wide', MD11: 'wide', DC10: 'wide', C17: 'wide',
  BE40: 'bizjet', B350: 'turboprop', GLID: 'glider', BALL: 'balloon', TWR: 'vehicle', GND: 'vehicle',
};

const PREFIX_TABLE: [Kind, string][] = [
  ['wide', 'A38 A35 A34 A33 A30 B74 B77 B78 B76 IL96 A124 A225'],
  ['narrow', 'A32 A31 A20 A21 B73 B75 B37 B38 B39 B3X MD8 MD9 T204 B712'],
  ['regional', 'E135 E145 E170 E75 E190 E195 E290 E295 E17 E19 E29 CRJ RJ1 RJ7 RJ8 F100 F70 F28 SU9 BCS B46'],
  ['bizjet', 'C510 C525 C550 C560 C680 C700 C750 C56 C68 C25 GLF GLEX GL5T GL7T G150 G280 CL30 CL35 CL60 FA7X FA8X FA50 F2TH F900 E50P E55P E545 E550 GALX PRM1 PC24 SF50 HDJT H25 LJ EA50'],
  ['turboprop', 'AT43 AT45 AT72 AT75 AT76 AT4 AT7 DH8 SF34 B190 BE20 GA8 C208 C130 C30J SW4 PC12 TBM DHC6 AN24 AN26 AN12 A400 C212'],
  ['light', 'C152 C172 C182 C206 C210 C150 C177 P28 PA18 PA24 PA32 PA34 PA38 DA40 DA42 DA20 SR20 SR22 BE36 BE33 M20P'],
  ['heli', 'R22 R44 R66 B06 B47 EC20 H269 A139 A169 A109 A119 EC35 EC45 EC55 H60 S76 B412 B429 B407 AS50 AS55 UH1 H47 H53 H64 CH47 MI8 MI24 MI26 MI17 S92 EH10 NH90 EC25 H225'],
];

const PREFIXES: [string, Kind][] = PREFIX_TABLE
  .flatMap(([kind, list]) => list.split(' ').map((prefix): [string, Kind] => [prefix, kind]))
  .sort((a, b) => b[0].length - a[0].length);

export function kindFor(typeCode: string | null | undefined, category: string | null | undefined): Kind {
  const code = (typeCode ?? '').trim().toUpperCase().replace(/[- ]/g, '');
  if (code && code !== '0000' && code !== '?') {
    const exact = EXACT[code];
    if (exact) return exact;
    for (const [prefix, kind] of PREFIXES) if (code.startsWith(prefix)) return kind;
  }
  return categoryKind(category);
}

export function categoryKind(category: string | null | undefined): Kind {
  const c = (category ?? '').trim().toUpperCase();
  switch (c) {
    case 'A5': case 'A4': return 'wide';
    case 'A3': return 'narrow';
    case 'A2': return 'regional';
    case 'A6': return 'bizjet';
    case 'A1': case 'B4': case 'B6': return 'light';
    case 'A7': return 'heli';
    case 'B1': return 'glider';
    case 'B2': return 'balloon';
    case 'C1': case 'C2': case 'C3': return 'vehicle';
    default: return 'unknown';
  }
}

/** Draw size against a narrow-body airliner. */
export function kindScale(kind: Kind): number {
  switch (kind) {
    case 'wide': return 1.18;
    case 'bizjet': case 'light': case 'glider': return 0.84;
    case 'heli': case 'balloon': return 0.9;
    case 'vehicle': return 0.6;
    default: return 1;
  }
}

/** The groups a person filters by. */
export type Group = 'airliner' | 'bizjet' | 'prop' | 'heli' | 'other';

export const GROUPS: { id: Group; label: string; hint: string }[] = [
  { id: 'airliner', label: 'Airliners', hint: 'Wide-body, narrow-body and regional jets' },
  { id: 'bizjet', label: 'Private jets', hint: 'Business jets' },
  { id: 'prop', label: 'Propeller', hint: 'Turboprops and light aircraft' },
  { id: 'heli', label: 'Helicopters', hint: 'Any rotorcraft' },
  { id: 'other', label: 'Other', hint: 'Gliders, balloons, ground vehicles and unidentified types' },
];

export function groupOf(kind: Kind): Group {
  switch (kind) {
    case 'wide': case 'narrow': case 'regional': return 'airliner';
    case 'bizjet': return 'bizjet';
    case 'turboprop': case 'light': return 'prop';
    case 'heli': return 'heli';
    default: return 'other';
  }
}

export const KIND_LABEL: Record<Kind, string> = {
  wide: 'Wide-body jet', narrow: 'Narrow-body jet', regional: 'Regional jet', bizjet: 'Business jet',
  turboprop: 'Turboprop', light: 'Light aircraft', heli: 'Helicopter', glider: 'Glider', balloon: 'Balloon',
  vehicle: 'Ground vehicle', unknown: 'Unidentified type',
};
