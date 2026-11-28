#!/usr/bin/env bash
# Runs the backend under wrangler dev against the real feeds and prints what a few ticks
# produced. Each tick spends real feed budget: 40 adsb.fi calls, and OpenSky and adsb.lol
# when they are due. Usage: backend/scripts/live-check.sh [ticks]
set -uo pipefail
cd "$(dirname "$0")/.."
command -v worker-build >/dev/null || { echo "worker-build is not on PATH. See backend/README.md." >&2; exit 1; }
TICKS=${1:-4}
PORT=${PORT:-8789}
WRANGLER=${WRANGLER:-npx wrangler@4.169.0}
LOG=$(mktemp)
$WRANGLER dev --test-scheduled --port "$PORT" --var OPENSKY_EVERY_S:120 >"$LOG" 2>&1 &
PID=$!
trap 'kill $PID 2>/dev/null; wait $PID 2>/dev/null; rm -f "$LOG"' EXIT
URL=http://127.0.0.1:$PORT
for _ in $(seq 150); do curl -sf "$URL/health" >/dev/null && break; sleep 2; done
curl -sf "$URL/health" >/dev/null || { cat "$LOG"; exit 1; }

echo "before any tick: $(grep -o '{"restored_open_stays[^}]*}' "$LOG" | tail -1)"
for i in $(seq "$TICKS"); do
	start=$(date +%s)
	curl -s "$URL/__scheduled?cron=*+*+*+*+*" >/dev/null
	curl -s "$URL/health" | python3 -I -c "
import json, sys
t = json.load(sys.stdin)['last_tick']
calls = {k: v['calls'] for k, v in t['polls'].items()}
errors = sum(len(v['errors']) for v in t['polls'].values())
print(f'tick $i', calls, 'errors', errors, 'live', t['live'], 'stationary', t['stationary'], 'took_ms', t['took_ms'])"
	left=$((60 - ($(date +%s) - start)))
	[ "$i" -lt "$TICKS" ] && [ "$left" -gt 0 ] && sleep "$left"
done

curl -s "$URL/v1/sources" | python3 -I -c "
import json, sys
for s in json.load(sys.stdin)['sources']:
    h = s['hour']
    print(f\"{s['src']:9} polls={h['polls']} errors={h['errors']} compared={h['compared']} outliers={h['outliers']} dev_p50_m={h['dev_p50_m']} age_p50_s={h['age_p50_s']}\")"
curl -s "$URL/v1/aircraft" | python3 -I -c "
import collections, json, sys
d = json.load(sys.stdin)
rows, now = d['aircraft'], d['now_ms']
print('live', d['count'], 'by src', dict(collections.Counter(r['src'] for r in rows)))
print('fix age in minutes', dict(sorted(collections.Counter(min((now - r['fix_ms']) // 60000, 3) for r in rows).items())))"
python3 -I - "$URL" <<'EOF'
import json, math, sys, urllib.request
stays = json.load(urllib.request.urlopen(sys.argv[1] + "/v1/stationary"))["stays"]
airports = [(a[3], a[4]) for a in json.load(open("../public/airports.json"))]
def km(lat1, lon1, lat2, lon2):
    x = math.radians(lon2 - lon1) * math.cos(math.radians((lat1 + lat2) / 2))
    return 6371 * math.hypot(x, math.radians(lat2 - lat1))
near = sum(1 for s in stays if any(km(s["lat"], s["lon"], lat, lon) <= 3 for lat, lon in airports))
print(f"open stays {len(stays)}, within 3 km of an airport in public/airports.json: {near}")
EOF
