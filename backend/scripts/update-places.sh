#!/usr/bin/env bash
# Rebuilds data/places.tsv from the OurAirports CSV (public domain): its heliports and small
# airfields, the places a helicopter or a light aircraft lands that data/airports.tsv, which
# has the large and medium airports, does not list. One line each, sorted by ident:
# "IDENT<tab>KIND<tab>lat<tab>lon<tab>name", KIND being H for a heliport and S for a small
# airfield. The apps hold no copy, so the name is here. Needs node.
#
#   scripts/update-places.sh [airports.csv]     a file, or else the CSV is downloaded
#
# Left out: closed places, seaplane bases and balloonports, a place whose ident
# data/airports.tsv has, and one whose ident is the IATA code of an airport there, which the
# code before this table would read as that airport.
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
source="${1:-https://davidmegginson.github.io/ourairports-data/airports.csv}"
node - "$source" "$here/data/airports.tsv" > "$here/data/places.tsv" <<'JS'
const fs = require('fs');
const [source, airportsPath] = process.argv.slice(2);
(async () => {
  const text = /^https?:/.test(source) ? await (await fetch(source)).text() : fs.readFileSync(source, 'utf8');
  const rows = [];
  let row = [], field = '', quoted = false;
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (quoted) {
      if (c !== '"') field += c;
      else if (text[i + 1] === '"') { field += '"'; i++; }
      else quoted = false;
    } else if (c === '"') quoted = true;
    else if (c === ',') { row.push(field); field = ''; }
    else if (c === '\n') { row.push(field); rows.push(row); row = []; field = ''; }
    else if (c !== '\r') field += c;
  }
  if (field.length || row.length) { row.push(field); rows.push(row); }
  const col = Object.fromEntries(rows[0].map((name, i) => [name, i]));
  const taken = new Set();
  for (const line of fs.readFileSync(airportsPath, 'utf8').split('\n')) {
    const [ident, iata] = line.split('\t');
    if (ident) taken.add(ident);
    if (iata) taken.add(iata);
  }
  const out = [];
  for (const r of rows.slice(1)) {
    const kind = { heliport: 'H', small_airport: 'S' }[r[col.type]];
    const ident = (r[col.icao_code] || r[col.ident] || '').trim();
    const lat = Number(r[col.latitude_deg]), lon = Number(r[col.longitude_deg]);
    if (!kind || !/^[A-Z0-9-]{2,8}$/.test(ident) || taken.has(ident)) continue;
    if (r[col.latitude_deg] === '' || !Number.isFinite(lat) || !Number.isFinite(lon) || Math.abs(lat) > 90 || Math.abs(lon) > 180) continue;
    taken.add(ident);
    const name = Array.from((r[col.name] || '').replace(/\s+/g, ' ').trim()).slice(0, 60).join('').trim();
    out.push([ident, kind, lat.toFixed(4), lon.toFixed(4), name || ident].join('\t'));
  }
  out.sort();
  process.stdout.write(out.join('\n') + '\n');
})();
JS
wc -l "$here/data/places.tsv"
