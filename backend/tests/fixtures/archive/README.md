# Traces from adsb.lol's archive

`2026-12-25/trace_full_4d20f6.json.gz` and `2026-12-26/trace_full_4d20f6.json.gz` are one aircraft's files of two days, byte for byte as the releases `v2026.12.25-planes-readsb-prod-0` and `v2026.12.26-planes-readsb-prod-0` of [adsblol/globe_history_2026](https://github.com/adsblol/globe_history_2026) hold them under `traces/f6/`. The aircraft left Van Nuys at 23:40 UTC on the 25th and landed at Centennial at 01:11 on the 26th, so its flight crosses midnight.

`joined/trace_full_151ff6.json.gz` is another aircraft's file of 26 December 2026, from `traces/f6/` of the same release: an Aeroflot aircraft heard as AFL1942 descending into Almaty at 02:30 UTC and next as AFL1943 over Moscow at 12:04. It is in a folder of its own so that the end-to-end test, which imports the two day folders, does not read it.

Contains information from adsb.lol globe_history, which is made available here under the [Open Database License (ODbL)](https://opendatacommons.org/licenses/odbl/1-0/).
