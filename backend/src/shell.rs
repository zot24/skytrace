//! The Workers runtime shell: cron, the `Hub` Durable Object, fetches and SQLite.
//! Everything it decides comes from the pure modules.
//!
//! The `replay` cargo feature is for the end-to-end test in `e2e/` and is never in a deployed
//! build. With it no code path fetches a feed: `POST /replay/tick` carries the feed bodies of
//! one tick and the time it runs at, and the cron handler does nothing.
#![cfg_attr(feature = "replay", allow(dead_code, unused_imports))]

use std::cell::{Cell, RefCell};
use std::time::Duration;

use futures_util::future::{Either, select};
use serde_json::{Value, json};
use worker::wasm_bindgen::JsCast;
use worker::*;

use crate::api::{self, Route};
use crate::archive;
use crate::feeds::{
    self, Call, Config, Coverage, FETCH_TIMEOUT_MS, OPENSKY_TOKEN_URL, PollOutcome, TOKEN_EARLY_MS, USER_AGENT, Usage,
};
use crate::flight::{self, FlightRow};
use crate::model::{Icao, Report, SourceId};
use crate::playback::{self, Answer, Look, Playback};
use crate::routes::{self, RouteRow};
use crate::score::{self, MissRow, ScoreRow};
use crate::store::{self, FLIGHT_RETAIN_MS, HOUR_COLUMNS, SEGMENT_RETAIN_MS, STAY_COLUMNS, STAY_RETAIN_MS};
use crate::tracker::{self, FeedLastRow, FeedMark, InferredRow, SourceHourRow, StandRow, StayRow, Tracker, Write};
use crate::weather;
use crate::web;

/// Counts what the Worker holds, for `/replay/stats`. See `mem`.
#[cfg(feature = "replay")]
#[global_allocator]
static ALLOCATOR: crate::mem::Counting = crate::mem::Counting;

const DAY_MS: i64 = 24 * 3_600_000;
/// What a start put back: open stays, source hours, the columns added to each table, legs,
/// legs landed where their aircraft parked, routes and prediction tallies.
type Restored = (usize, usize, [usize; 3], usize, (usize, usize, usize), usize, usize);
/// How long the cron makes tiles for, before the next minute's does.
const TILES_BUDGET_MS: i64 = 55_000;
/// The least time between two pieces of that work.
const TILES_PAUSE_MS: i64 = 40;
/// The pause is this many times as long as the piece before it took, so the work takes a
/// tenth of the time at most, and less when requests hold it up.
const TILES_REST: i64 = 9;
/// How long a client may keep a step whose tracks are all made. Tracks of this backend's own
/// may be withheld later, when a feed is switched off, so those are kept for a day.
const KEEP_ARCHIVE_S: u32 = 30 * 86_400;
const KEEP_OWN_S: u32 = 86_400;
/// No call starts later than this into a tick. A call may take `FETCH_TIMEOUT_MS` more.
const TICK_BUDGET_MS: i64 = 53_000;
/// Before a tick takes in a feed's fixes it stores that the feed may give fixes for this
/// long: the longest a tick takes from its first reply to its last, and a call more. A
/// reply that comes later still stores it again. See `Tracker::feed_ahead`.
const FEED_AHEAD_MS: i64 = TICK_BUDGET_MS + 2 * FETCH_TIMEOUT_MS;

/// One row of `store::Table::info`.
#[derive(serde::Deserialize)]
struct ColumnInfo {
    name: String,
}

/// The row of `store::COUNT_FLIGHTS_SINCE` and of `store::COUNT_ARCHIVE_DAY`.
#[derive(serde::Deserialize)]
struct Count {
    n: i64,
}

/// Creates the tables and adds the columns that an older `stays` or `segments` table lacks.
/// When a column list cannot be read, every column is tried, and one the table already has
/// is fine. Returns how many columns each table gained, in the order of `store::Table::ALL`.
fn migrate(sql: &SqlStorage) -> Result<[usize; 3]> {
    for ddl in store::SCHEMA.into_iter().chain(store::ARCHIVE_SCHEMA) {
        sql.exec(ddl, None)?;
    }
    let mut added = [0; 3];
    for (i, table) in store::Table::ALL.into_iter().enumerate() {
        let columns: Vec<ColumnInfo> = sql.exec(table.info(), None).and_then(|c| c.to_array()).unwrap_or_default();
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        for step in store::migrations(table, &names) {
            match sql.exec(&step, None) {
                Ok(_) => added[i] += 1,
                Err(e) if store::is_duplicate_column(&e.to_string()) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(added)
}

#[cfg(not(feature = "replay"))]
fn now_ms() -> i64 {
    Date::now().as_millis() as i64
}

/// The replayed clock: the real one, moved by what the last `/replay/tick` asked for.
#[cfg(feature = "replay")]
fn now_ms() -> i64 {
    Date::now().as_millis() as i64 + replay::CLOCK_OFFSET_MS.with(Cell::get)
}

fn hub(env: &Env) -> Result<Stub> {
    env.durable_object("HUB")?.id_from_name("world")?.get_stub()
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, _ctx: Context) -> Result<Response> {
    let path = req.path();
    #[cfg(feature = "replay")]
    if path.starts_with("/replay/") {
        return hub(&env)?.fetch_with_request(req).await;
    }
    if path == "/health" || path.starts_with("/v1/") || path.starts_with("/v2/") {
        return hub(&env)?.fetch_with_request(req).await;
    }
    let method = req.method();
    if matches!(method, Method::Get | Method::Head) {
        let accept = req.headers().get("accept")?;
        match web::find(web::ASSETS, &path, accept.as_deref()) {
            Some(web::Found::File(asset)) => {
                return file(asset, method == Method::Head, req.headers().get("if-none-match")?.as_deref());
            }
            Some(web::Found::Home) => {
                let headers = Headers::new();
                headers.set("location", "/")?;
                headers.set("cache-control", "no-store")?;
                return Ok(Response::empty()?.with_status(302).with_headers(headers));
            }
            None => {}
        }
    }
    respond(404, &json!({ "error": "not found" }))
}

/// A file of the web app, or `304` when the client already holds it.
fn file(asset: &web::Asset, head: bool, if_none_match: Option<&str>) -> Result<Response> {
    let headers = Headers::new();
    headers.set("cache-control", web::cache_control(asset.path))?;
    headers.set("etag", asset.etag)?;
    headers.set("x-content-type-options", "nosniff")?;
    if web::not_modified(if_none_match, asset.etag) {
        return Ok(Response::empty()?.with_status(304).with_headers(headers));
    }
    headers.set("content-type", web::content_type(asset.path))?;
    if head {
        headers.set("content-length", &asset.body.len().to_string())?;
        return Ok(Response::empty()?.with_headers(headers));
    }
    Ok(Response::from_bytes(asset.body.to_vec())?.with_headers(headers))
}

#[event(scheduled)]
async fn scheduled(_event: ScheduledEvent, env: Env, _ctx: ScheduleContext) {
    // A replayed tick comes with its feed bodies. A cron tick has none to give.
    if cfg!(feature = "replay") {
        return;
    }
    // The tiles are made while the tick waits between its calls.
    futures_util::join!(ask_hub(&env, "tick"), ask_hub(&env, "tiles"));
}

async fn ask_hub(env: &Env, what: &str) {
    let result = match hub(env) {
        Ok(stub) => stub.fetch_with_str(&format!("https://hub/{what}")).await.map(|r| r.status_code()),
        Err(e) => Err(e),
    };
    match result {
        Ok(200) => {}
        Ok(status) => console_log!("{}", json!({ "cron": what, "status": status })),
        Err(e) => console_error!("{}", json!({ "cron": what, "error": e.to_string() })),
    }
}

fn respond(status: u16, body: &impl serde::Serialize) -> Result<Response> {
    let mut resp = Response::from_json(body)?.with_status(status);
    let headers = resp.headers_mut();
    headers.set("access-control-allow-origin", "*")?;
    headers.set("cache-control", "no-store")?;
    Ok(resp)
}

/// A reply that is JSON already, for a client to keep for `keep_s` seconds.
fn respond_text(body: &str, keep_s: Option<u32>) -> Result<Response> {
    let mut resp = Response::from_bytes(body.as_bytes().to_vec())?;
    let headers = resp.headers_mut();
    headers.set("content-type", "application/json")?;
    headers.set("access-control-allow-origin", "*")?;
    match keep_s {
        Some(s) => headers.set("cache-control", &format!("public, max-age={s}"))?,
        None => headers.set("cache-control", "no-store")?,
    }
    Ok(resp)
}

/// Resets the flag of a tick, or of the making of tiles, however it ends.
struct Ticking<'a>(&'a Cell<bool>);

impl Drop for Ticking<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

#[durable_object]
pub struct Hub {
    state: State,
    env: Env,
    tracker: RefCell<Tracker>,
    ticking: Cell<bool>,
    token: RefCell<Option<(String, i64)>>,
    purged_day: Cell<i64>,
    last_tick: RefCell<Value>,
    /// When the reply to the call in flight began to arrive, if it did.
    answered_ms: Cell<Option<i64>>,
    /// What this tick's `429` replies carried: the feed and its rate-limit headers.
    refusals: RefCell<Vec<Value>>,
    weather: RefCell<weather::Cache>,
    playback: RefCell<Playback>,
    /// True while tiles are being made.
    tiling: Cell<bool>,
    #[cfg(feature = "replay")]
    replay: RefCell<replay::Feeds>,
}

/// A secret or a variable, when it is set and not blank.
fn env_text(env: &Env, name: &str) -> Option<String> {
    let v = env.secret(name).map(|s| s.to_string()).or_else(|_| env.var(name).map(|v| v.to_string()));
    v.ok().filter(|s| !s.trim().is_empty())
}

fn env_switches(env: &Env) -> feeds::Switches {
    feeds::switches(env_text(env, "DISABLED_FEEDS").as_deref(), env_text(env, "PERMITTED_FEEDS").as_deref())
}

/// A row of `store::FEED_LAST_HOURS`.
#[derive(serde::Deserialize)]
struct FeedHour {
    source: String,
    hour_ms: i64,
    fixes: i64,
}

/// A row of `store::FEED_LAST`.
#[derive(serde::Deserialize)]
struct FeedLast {
    source: String,
    last_ms: i64,
    hour_ms: i64,
    fixes: i64,
}

impl DurableObject for Hub {
    fn new(state: State, env: Env) -> Self {
        let sql = state.storage().sql();
        let mut tracker = Tracker::new();
        #[cfg(feature = "replay")]
        replay::load_clock(&sql, &env);
        let restored = (|| -> Result<Restored> {
            let added = migrate(&sql)?;
            let now = now_ms();
            // Each table's rows are dropped before the next is read, so a start never holds two.
            let stays: Vec<StayRow> =
                sql.exec(&format!("SELECT {STAY_COLUMNS} FROM stays WHERE ended_ms IS NULL"), None)?.to_array()?;
            let stay_count = stays.len();
            tracker.restore_open_stays(stays);
            let hour = now - now.rem_euclid(3_600_000);
            let hours: Vec<SourceHourRow> = sql
                .exec(&format!("SELECT {HOUR_COLUMNS} FROM source_hours WHERE hour_ms = ?"), vec![hour.into()])?
                .to_array()?;
            let hour_count = hours.len();
            tracker.restore_source_hours(hours, now);
            // What a feed gave is withheld while it is switched off, so when each last ran.
            let hours: Vec<FeedHour> = sql.exec(store::FEED_LAST_HOURS, None)?.to_array()?;
            let stored: Vec<FeedLast> = sql.exec(store::FEED_LAST, None)?.to_array()?;
            let told = env_text(&env, "FEED_LAST_FIX_MS").map(|v| tracker::told_feed_last(&v)).unwrap_or_default();
            let last = SourceId::ALL.map(|source| FeedLastRow {
                source,
                hour: hours.iter().find(|r| r.source == source.name()).map(|r| (r.hour_ms, r.fixes)),
                stored: stored.iter().find(|r| r.source == source.name()).map(|r| FeedMark {
                    last_ms: r.last_ms,
                    hour_ms: r.hour_ms,
                    fixes: r.fixes,
                }),
                told_ms: told.iter().find(|(s, _)| *s == source).map(|(_, ms)| *ms),
            });
            tracker.restore_feed_last(&last, now);
            tracker.bar(env_switches(&env).off);
            // The learned routes, before the legs, which are predicted from them: a page at a
            // time, since the table can hold hundreds of thousands of rows.
            let mut after = (String::new(), String::new(), String::new());
            loop {
                let binds = vec![
                    after.0.as_str().into(),
                    after.1.as_str().into(),
                    after.2.as_str().into(),
                    (now - routes::EXPIRE_MS).into(),
                    (store::ROUTES_PAGE as i64).into(),
                ];
                let page: Vec<RouteRow> = sql.exec(store::RESTORE_ROUTES_PAGE, binds)?.to_array()?;
                let room = tracker.flights.routes.restore_page(&page, now);
                match page.last() {
                    Some(last) if room && page.len() == store::ROUTES_PAGE => {
                        after = (last.callsign.clone(), last.origin.clone(), last.dest.clone());
                    }
                    _ => break,
                }
            }
            tracker.flights.routes.restored();
            // How the predictions turned out, by day, and the latest misses. They are counts
            // about the legs, not the legs: when they cannot be read the start goes on with
            // none, and says so.
            let tallies = (|| -> Result<(Vec<ScoreRow>, Vec<MissRow>)> {
                let scores = sql.exec(store::RESTORE_SCORES, vec![(now - score::RETAIN_MS).into()])?.to_array()?;
                let misses = sql.exec(store::RESTORE_MISSES, vec![(score::MISSES_MAX as i64).into()])?.to_array()?;
                Ok((scores, misses))
            })();
            let score_count = match tallies {
                Ok((scores, misses)) => {
                    tracker.flights.accuracy.restore(&scores, misses, now);
                    scores.len()
                }
                Err(e) => {
                    console_error!("{}", json!({ "restore_scores_error": e.to_string() }));
                    0
                }
            };
            match sql
                .exec(store::RESTORE_HABIT_SCORES, vec![(now - score::RETAIN_MS).into()])
                .and_then(|c| c.to_array())
            {
                Ok(rows) => tracker.flights.watch.restore(rows),
                Err(e) => console_error!("{}", json!({ "restore_habit_scores_error": e.to_string() })),
            }
            // A leg stored as lost that came down by the airport its aircraft next left
            // landed there. The rule works on the legs in memory, so one lost before the
            // rule, or dropped at a restart, is ended here, before the legs are read. When
            // it cannot be done the start goes on, and says so.
            let left = (|| -> Result<usize> {
                let binds = vec![flight::LOST_THEN_LEFT_MAX_FT.into(), flight::RECENT_MS.into()];
                let lost: Vec<flight::LostRow> = sql.exec(store::LOST_THEN_LEFT, binds)?.to_array()?;
                let landed = flight::landed_where_left(&lost);
                for (icao, started_ms, airport) in &landed {
                    sql.exec(store::LAND_WHERE_LEFT, vec![(*airport).into(), (*icao).into(), (*started_ms).into()])?;
                }
                Ok(landed.len())
            })()
            .unwrap_or_else(|e| {
                console_error!("{}", json!({ "land_where_left_error": e.to_string() }));
                0
            });
            // Both read the whole `flights` table once: the legs in the air or ended in the
            // last 12 hours go back in memory, and today's legs are counted.
            let flights: Vec<FlightRow> =
                sql.exec(store::RESTORE_FLIGHTS, vec![(now - flight::RECENT_MS).into()])?.to_array()?;
            let today: Vec<Count> =
                sql.exec(store::COUNT_FLIGHTS_SINCE, vec![(now - now.rem_euclid(DAY_MS)).into()])?.to_array()?;
            let today = today.first().map_or(0, |c| u32::try_from(c.n).unwrap_or(0));
            let counts = (stay_count, hour_count, added, flights.len());
            tracker.flights.restore(flights, today, now);
            // A leg in the air goes on from the last stored point of its track, not from its
            // take-off. Left out when the track cannot be read.
            let caught = (|| -> Result<usize> {
                let heard: Vec<flight::LastHeardRow> = sql.exec(store::LAST_HEARD, None)?.to_array()?;
                Ok(tracker.flights.catch_up(&heard))
            })()
            .unwrap_or_else(|e| {
                console_error!("{}", json!({ "last_heard_error": e.to_string() }));
                0
            });
            let inferred: Vec<InferredRow> = sql.exec(store::RESTORE_INFERRED, None)?.to_array()?;
            tracker.restore_inferred(inferred);
            // A leg in the air whose aircraft has parked since, under code that keeps no legs.
            let stands: Vec<StandRow> =
                sql.exec(store::FIRST_STANDS, vec![(now - flight::RECENT_MS).into()])?.to_array()?;
            let landed = tracker.land_parked(&stands);
            apply(&sql, &landed)?;
            let landed = (landed.len(), left, caught);
            Ok((counts.0, counts.1, counts.2, counts.3, landed, tracker.flights.routes.len(), score_count))
        })();
        match restored {
            Ok((stays, hours, added, flights, landed, routes, scores)) => {
                let log = json!({
                    "restored_open_stays": stays,
                    "restored_source_hours": hours,
                    "stay_columns_added": added[0],
                    "segment_columns_added": added[1],
                    "route_columns_added": added[2],
                    "restored_flights": flights,
                    "flights_landed_parked": landed.0,
                    "flights_landed_where_left": landed.1,
                    "flights_caught_up": landed.2,
                    "restored_routes": routes,
                    "restored_prediction_scores": scores,
                    "routes_full": routes >= routes::MAX_ROUTES,
                    "withheld_to_ms": tracker.withheld_to_ms(),
                });
                console_log!("{}", log)
            }
            Err(e) => console_error!("{}", json!({ "restore_error": e.to_string() })),
        }
        Hub {
            state,
            env,
            tracker: RefCell::new(tracker),
            ticking: Cell::new(false),
            token: RefCell::new(None),
            purged_day: Cell::new(i64::MIN),
            last_tick: RefCell::new(Value::Null),
            answered_ms: Cell::new(None),
            refusals: RefCell::new(Vec::new()),
            weather: RefCell::default(),
            playback: RefCell::default(),
            tiling: Cell::new(false),
            #[cfg(feature = "replay")]
            replay: RefCell::default(),
        }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        let url = req.url()?;
        #[cfg(feature = "replay")]
        if url.path().starts_with("/replay/") {
            return self.replay(req).await;
        }
        if url.path() == "/v1/archive/import" {
            return self.archive_import(req).await;
        }
        if let Some(day) = url.path().strip_prefix("/v1/archive/days/") {
            return self.archive_delete(&req, day);
        }
        let now = now_ms();
        let query: Vec<(String, String)> = url.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        let route = match api::route(req.method().as_ref(), url.path(), &query, now) {
            Ok(r) => r,
            Err(e) => return respond(e.status, &json!({ "error": e.message })),
        };
        if let Some((boxes, circle)) = route.view() {
            self.tracker.borrow_mut().note_view(boxes, circle, now);
        }
        match route {
            Route::Tick => self.tick().await,
            Route::MakeTiles => self.make_tiles().await,
            Route::Health => {
                let t = self.tracker.borrow();
                respond(200, &api::health(&t, self.ticking.get(), &self.last_tick.borrow(), now))
            }
            Route::Aircraft { boxes } => respond(200, &api::aircraft_list(&self.tracker.borrow(), &boxes, now)),
            Route::Stationary { boxes, vehicles } => {
                respond(200, &api::stationary(&self.tracker.borrow(), &boxes, vehicles, now))
            }
            Route::One { icao } => {
                let stays = self.stays(
                    &format!("SELECT {STAY_COLUMNS} FROM stays WHERE icao = ? ORDER BY started_ms DESC LIMIT 10"),
                    vec![i64::from(icao.0).into()],
                )?;
                match api::one(&self.tracker.borrow(), icao, &stays, now) {
                    Some(body) => respond(200, &body),
                    None => respond(404, &json!({ "error": format!("{icao} has not been seen") })),
                }
            }
            Route::History { icao, from_ms, to_ms } => {
                let sql = self.state.storage().sql();
                let key = i64::from(icao.0);
                let stays = self.stays(
                    &format!(
                        "SELECT {STAY_COLUMNS} FROM stays WHERE icao = ? AND started_ms <= ? \
                         AND (ended_ms IS NULL OR ended_ms >= ?) ORDER BY started_ms"
                    ),
                    vec![key.into(), to_ms.into(), from_ms.into()],
                )?;
                let segments: Vec<api::SegmentRow> =
                    sql.exec(store::SEGMENTS_BETWEEN, vec![key.into(), to_ms.into(), from_ms.into()])?.to_array()?;
                respond(200, &api::history(&self.tracker.borrow(), icao, from_ms, to_ms, &stays, &segments))
            }
            Route::Sources => {
                let rows: Vec<SourceHourRow> = self
                    .state
                    .storage()
                    .sql()
                    .exec(
                        &format!(
                            "SELECT {HOUR_COLUMNS} FROM source_hours WHERE hour_ms >= ? ORDER BY hour_ms DESC, source"
                        ),
                        vec![(now - DAY_MS).into()],
                    )?
                    .to_array()?;
                respond(200, &api::sources(&self.tracker.borrow(), &rows, now))
            }
            Route::Views => respond(200, &api::views(&self.tracker.borrow(), now)),
            Route::Emergencies => respond(200, &api::emergencies(&self.tracker.borrow(), now)),
            Route::V2Point { lat, lon, radius_nm, vehicles, .. } => {
                respond(200, &api::v2_point(&self.tracker.borrow(), lat, lon, radius_nm, vehicles, now))
            }
            Route::V2Hex { icaos } => respond(200, &api::v2_hex(&self.tracker.borrow(), &icaos, now)),
            Route::V2Callsign { callsign } => respond(200, &api::v2_callsign(&self.tracker.borrow(), &callsign, now)),
            Route::V2Reg { reg } => respond(200, &api::v2_reg(&self.tracker.borrow(), &reg, now)),
            Route::Search { query, limit, vehicles } => {
                respond(200, &api::search(&self.tracker.borrow(), &query, limit, vehicles, now))
            }
            Route::AircraftFlights { icao, limit, archive, before_ms } => {
                // One more than the page, so that a table with more says so. See `api::Page`.
                let binds =
                    || -> Vec<SqlStorageValue> { vec![key(icao), before_ms.unwrap_or(i64::MAX).into(), more(limit)] };
                let rows = self.flights(store::FLIGHTS_OF_AIRCRAFT, binds())?;
                if !archive {
                    let page = api::Page::cut(rows, Vec::new(), limit);
                    let body = api::aircraft_flights(&self.tracker.borrow(), icao, page.heard, now);
                    return respond(200, &api::with_next(body, page.next_before_ms));
                }
                let old = self.flights(store::ARCHIVE_FLIGHTS_OF_AIRCRAFT, binds())?;
                let page = api::Page::cut(rows, old, limit);
                let overlapping = match page.archive_span() {
                    Some((from_ms, to_ms)) => {
                        self.flights(store::FLIGHTS_OF_AIRCRAFT_BETWEEN, vec![key(icao), to_ms.into(), from_ms.into()])?
                    }
                    None => Vec::new(),
                };
                respond(200, &api::aircraft_flights_with_archive(&self.tracker.borrow(), icao, page, overlapping, now))
            }
            Route::Playback => {
                let sql = self.state.storage().sql();
                let period = self.playback.borrow_mut().period(&sql, &self.tracker.borrow(), now);
                respond(200, &period.map_err(Error::RustError)?)
            }
            Route::PlaybackStep { from_ms, boxes, one_in } => {
                let look = Look { from_ms, boxes: &boxes, one_in };
                let ask = |now: i64, waited: bool| {
                    let sql = self.state.storage().sql();
                    let mut playback = self.playback.borrow_mut();
                    let answer = playback.tracks(&sql, &self.tracker.borrow(), look, now, waited);
                    answer.map_err(Error::RustError)
                };
                let mut answer = ask(now, false)?;
                if let Answer::Wait(ms) = answer {
                    Delay::from(Duration::from_millis(ms as u64)).await;
                    answer = ask(now_ms(), true)?;
                }
                match answer {
                    Answer::Tracks { body, settled, own } => {
                        let keep_s = if own { KEEP_OWN_S } else { KEEP_ARCHIVE_S };
                        respond_text(&body, settled.then_some(keep_s))
                    }
                    Answer::NotHeld => {
                        let error = "nothing is held of that time: /v1/playback says what is";
                        respond(404, &json!({ "error": error }))
                    }
                    Answer::Wait(_) | Answer::Busy => {
                        let mut resp = respond(429, &json!({ "error": "too many playback requests: try again" }))?;
                        resp.headers_mut().set("retry-after", "1")?;
                        Ok(resp)
                    }
                }
            }
            Route::Archive => {
                let days: Vec<api::ArchiveDayRow> =
                    self.state.storage().sql().exec(store::ARCHIVE_DAYS, None)?.to_array()?;
                respond(200, &api::archive_days(&days, now))
            }
            Route::Flight { icao, started_ms } => {
                let row = self.flights(store::FLIGHT_BY_KEY, vec![key(icao), started_ms.into()])?.pop();
                let segments: Vec<api::SegmentRow> = match &row {
                    Some(row) => {
                        let (from_ms, to_ms) = api::flight_track_window(row, now);
                        let sql = self.state.storage().sql();
                        sql.exec(store::SEGMENTS_BETWEEN, vec![key(icao), to_ms.into(), from_ms.into()])?.to_array()?
                    }
                    None => Vec::new(),
                };
                if let Some(body) = api::flight(&self.tracker.borrow(), icao, started_ms, row, &segments, now) {
                    return respond(200, &body);
                }
                // Not a leg this backend heard, or one it withholds: a leg of the archive has
                // the same kind of id, and the feed switches say nothing about it.
                let old = self.flights(store::ARCHIVE_FLIGHT_BY_KEY, vec![key(icao), started_ms.into()])?.pop();
                let track: Option<TrackRow> = match &old {
                    Some(_) => {
                        let sql = self.state.storage().sql();
                        sql.exec(store::ARCHIVE_TRACK, vec![key(icao), started_ms.into()])?.to_array()?.pop()
                    }
                    None => None,
                };
                match old.and_then(|row| api::archive_flight(row, track.as_ref().map(|t| t.points.as_str()), now)) {
                    Some(body) => respond(200, &body),
                    None => respond(404, &json!({ "error": format!("no flight {icao}-{started_ms}") })),
                }
            }
            Route::Board { airport, kind, limit } => {
                respond(200, &api::board(&self.tracker.borrow(), airport, kind, limit, now))
            }
            Route::CallsignFlights { callsigns, limit, archive, before_ms } => {
                let named = || callsigns.iter().map(|c| SqlStorageValue::from(c.as_str()));
                let binds = || -> Vec<SqlStorageValue> {
                    named().chain([before_ms.unwrap_or(i64::MAX).into(), more(limit)]).collect()
                };
                let rows = self.flights(&store::flights_of_callsigns(callsigns.len()), binds())?;
                if !archive {
                    let page = api::Page::cut(rows, Vec::new(), limit);
                    let body = api::callsign_flights(&self.tracker.borrow(), &callsigns, page.heard, now);
                    return respond(200, &api::with_next(body, page.next_before_ms));
                }
                let old = self.flights(&store::archive_flights_of_callsigns(callsigns.len()), binds())?;
                let page = api::Page::cut(rows, old, limit);
                let overlapping = match page.archive_span() {
                    Some((from_ms, to_ms)) => self.flights(
                        &store::flights_of_callsigns_between(callsigns.len()),
                        named().chain([to_ms.into(), from_ms.into()]).collect(),
                    )?,
                    None => Vec::new(),
                };
                let t = self.tracker.borrow();
                respond(200, &api::callsign_flights_with_archive(&t, &callsigns, page, overlapping, now))
            }
            Route::CallsignRoutes { callsigns } => {
                respond(200, &api::callsign_routes(&self.tracker.borrow(), &callsigns, now))
            }
            Route::AirportRoutes { airport, limit } => {
                respond(200, &api::airport_routes(&self.tracker.borrow(), airport, limit, now))
            }
            Route::Stats => respond(200, &api::stats(&self.tracker.borrow(), now)),
            Route::PredictionStats => respond(200, &api::prediction_stats(&self.tracker.borrow(), now)),
            Route::Weather { airport } => {
                let plan = self.weather.borrow_mut().plan(airport, now);
                let plan = match plan {
                    weather::Plan::Fetch(station) => match self.weather_body(station).await {
                        Some(body) => self.weather.borrow_mut().fetched(airport, &body, now_ms()),
                        None => self.weather.borrow_mut().failed(airport, now_ms()),
                    },
                    answer => answer,
                };
                match plan {
                    weather::Plan::Answer(status, body) => respond(status, &body),
                    weather::Plan::Fetch(_) => respond(503, &json!({ "error": "the weather source was not asked" })),
                }
            }
        }
    }
}

/// How many rows to read for a page of `limit`: one more.
fn more(limit: usize) -> SqlStorageValue {
    (limit as i64 + 1).into()
}

/// The packed track of an archive leg, as `store::ARCHIVE_TRACK` reads it.
#[derive(serde::Deserialize)]
struct TrackRow {
    points: String,
}

impl Hub {
    /// `POST /v1/archive/import`: stores a batch that `skytrace-archive` wrote. The route
    /// exists only where `ARCHIVE_IMPORT_KEY` is set, and takes a batch only with that key in
    /// `x-archive-key`. See `archive`.
    async fn archive_import(&self, mut req: Request) -> Result<Response> {
        let Some(key) = self.text("ARCHIVE_IMPORT_KEY") else {
            return respond(404, &json!({ "error": "not found" }));
        };
        if req.method() != Method::Post {
            return respond(405, &json!({ "error": "use POST" }));
        }
        let given = req.headers().get("x-archive-key")?.unwrap_or_default();
        if !archive::key_matches(&given, &key) {
            return respond(403, &json!({ "error": "x-archive-key is not the import key" }));
        }
        let (day, release, legs, manifest) = match archive::read_batch(&req.text().await?) {
            Ok(batch) => batch,
            Err(e) => return respond(400, &json!({ "error": e })),
        };
        let sql = self.state.storage().sql();
        for leg in &legs {
            let r = &leg.row;
            sql.exec(
                store::UPSERT_ARCHIVE_FLIGHT,
                vec![
                    r.icao.into(),
                    r.started_ms.into(),
                    r.callsign.clone().into(),
                    r.reg.clone().into(),
                    r.type_code.clone().into(),
                    r.takeoff_ms.into(),
                    r.landed_ms.into(),
                    r.status.into(),
                    r.origin.clone().into(),
                    r.dest.clone().into(),
                    r.max_alt_ft.into(),
                    r.dist_km.into(),
                    r.last_ms.into(),
                    r.last_lat.into(),
                    r.last_lon.into(),
                    r.last_alt_ft.into(),
                    r.touch_and_goes.into(),
                    day.into(),
                ],
            )?;
            // A leg imported without its track has no row there, and is served with no points.
            if !leg.track.is_empty() {
                let track = vec![r.icao.into(), r.started_ms.into(), leg.track.clone().into()];
                sql.exec(store::UPSERT_ARCHIVE_TRACK, track)?;
            }
        }
        if let Some(m) = &manifest {
            sql.exec(
                store::UPSERT_ARCHIVE_DAY,
                vec![
                    day.into(),
                    release.as_str().into(),
                    m.aircraft.into(),
                    m.flights.into(),
                    m.points.into(),
                    m.track_bytes.into(),
                    now_ms().into(),
                ],
            )?;
        }
        respond(200, &json!({ "day": archive::day_name(day), "stored": legs.len(), "listed": manifest.is_some() }))
    }

    /// `DELETE /v1/archive/days/{day}`: removes an imported day, its legs and their tracks.
    /// Like the import route it exists only where `ARCHIVE_IMPORT_KEY` is set and takes that
    /// key in `x-archive-key`. A day that was never imported answers with zeros.
    fn archive_delete(&self, req: &Request, day: &str) -> Result<Response> {
        let Some(key) = self.text("ARCHIVE_IMPORT_KEY") else {
            return respond(404, &json!({ "error": "not found" }));
        };
        if req.method() != Method::Delete {
            return respond(405, &json!({ "error": "use DELETE" }));
        }
        let given = req.headers().get("x-archive-key")?.unwrap_or_default();
        if !archive::key_matches(&given, &key) {
            return respond(403, &json!({ "error": "x-archive-key is not the import key" }));
        }
        let Some(day) = archive::parse_day(day) else {
            return respond(400, &json!({ "error": "a day is like 2026-12-26" }));
        };
        let sql = self.state.storage().sql();
        let held: Vec<Count> = sql.exec(store::COUNT_ARCHIVE_DAY, vec![day.into()])?.to_array()?;
        let listed: Vec<api::ArchiveDayRow> = sql.exec(store::ARCHIVE_DAYS, None)?.to_array()?;
        for delete in store::DELETE_ARCHIVE_DAY {
            sql.exec(delete, vec![day.into()])?;
        }
        respond(
            200,
            &json!({
                "day": archive::day_name(day),
                "deleted": held.first().map_or(0, |c| c.n),
                "listed": listed.iter().any(|d| d.day == day),
            }),
        )
    }

    fn stays(&self, query: &str, bindings: Vec<SqlStorageValue>) -> Result<Vec<StayRow>> {
        self.state.storage().sql().exec(query, bindings)?.to_array()
    }

    fn flights(&self, query: &str, bindings: Vec<SqlStorageValue>) -> Result<Vec<FlightRow>> {
        self.state.storage().sql().exec(query, bindings)?.to_array()
    }

    fn text(&self, name: &str) -> Option<String> {
        env_text(&self.env, name)
    }

    /// `DISABLED_FEEDS` and `PERMITTED_FEEDS`, read as `feeds::switches` reads them.
    fn switches(&self) -> feeds::Switches {
        env_switches(&self.env)
    }

    fn config(&self) -> Config {
        Config {
            opensky_auth: self.text("OPENSKY_CLIENT_ID").is_some() && self.text("OPENSKY_CLIENT_SECRET").is_some(),
            opensky_every_s: self.text("OPENSKY_EVERY_S").and_then(|s| s.trim().parse().ok()).filter(|s| *s > 0),
            flyitaly_key: self.text("FLYITALY_API_KEY").is_some(),
            disabled: self.switches().off,
            adsblol_daily: self.text("ADSBLOL_DAILY").and_then(|s| s.trim().parse().ok()).filter(|n| *n > 0),
        }
    }

    /// Makes tiles until the next minute's cron does, or until all are made. A piece of the
    /// work holds everything else up for a few milliseconds, and between two the others run.
    async fn make_tiles(&self) -> Result<Response> {
        if self.tiling.replace(true) {
            return respond(409, &json!({ "error": "tiles are already being made" }));
        }
        let _guard = Ticking(&self.tiling);
        let start = now_ms();
        let (mut pieces, mut busy_ms) = (0, 0);
        loop {
            let began = now_ms();
            if began - start >= TILES_BUDGET_MS || !self.make_piece()? {
                break;
            }
            pieces += 1;
            // The clock stands still while code runs, so a short wait measures the piece.
            Delay::from(Duration::from_millis(1)).await;
            let took = now_ms() - began;
            busy_ms += took;
            Delay::from(Duration::from_millis((took * TILES_REST).max(TILES_PAUSE_MS) as u64)).await;
        }
        let log = json!({ "tiles": { "pieces": pieces, "busy_ms": busy_ms, "took_ms": now_ms() - start } });
        if pieces > 0 {
            console_log!("{}", log);
        }
        respond(200, &log)
    }

    /// Does one piece of the work. `false` when nothing is left to do.
    fn make_piece(&self) -> Result<bool> {
        let sql = self.state.storage().sql();
        let piece = self.playback.borrow_mut().work(&sql, &self.tracker.borrow(), now_ms());
        piece.map_err(Error::RustError)
    }

    async fn tick(&self) -> Result<Response> {
        if self.ticking.replace(true) {
            return respond(409, &json!({ "error": "a tick is already running" }));
        }
        let _guard = Ticking(&self.ticking);
        stay_in_memory();
        let log = self.run_tick().await?;
        console_log!("{}", log);
        *self.last_tick.borrow_mut() = log.clone();
        respond(200, &log)
    }

    async fn run_tick(&self) -> Result<Value> {
        let started = now_ms();
        let cfg = self.config();
        let slots = self.tracker.borrow_mut().claim(started, &cfg);
        let mut stopped = [false; SourceId::COUNT];
        let mut counts = [(0usize, 0usize); SourceId::COUNT];
        let mut errors: [Vec<String>; SourceId::COUNT] = std::array::from_fn(|_| Vec::new());
        let mut rows_written = 0;
        let mut flight_writes = 0;
        let mut route_writes = 0;
        let flight_count = |w: &[Write]| w.iter().filter(|w| matches!(w, Write::UpsertFlight { .. })).count();
        let route_count = |w: &[Write]| {
            w.iter().filter(|w| matches!(w, Write::UpsertRoute { .. } | Write::DeleteRoute { .. })).count()
        };
        let mut cut_short = 0usize;
        let mut slow: [Option<i64>; SourceId::COUNT] = [None; SourceId::COUNT];
        for (n, source) in slots.iter().copied().enumerate() {
            let i = source.index();
            if stopped[i] {
                continue;
            }
            // The first call of a source takes its whole replayed body. Its other calls, and
            // a source with no body, are not made.
            #[cfg(feature = "replay")]
            if self.replay.borrow()[i].is_none() {
                continue;
            }
            // A tick still running when the next cron fires makes that cron a no-op, so a
            // slow tick drops its last calls instead of costing the whole next tick. The
            // wait counts, so a pause after a `429` cannot start a call past the budget.
            let wait = self.tracker.borrow().wait_ms(source, now_ms());
            if now_ms() + wait - started > TICK_BUDGET_MS {
                cut_short += 1;
                continue;
            }
            if wait > 0 && cfg!(not(feature = "replay")) {
                Delay::from(Duration::from_millis(wait as u64)).await;
            }
            // Aimed just before the fetch, so the choice sees the fixes of the call before.
            let began = now_ms();
            let call = self.tracker.borrow_mut().aim(source, began);
            self.answered_ms.set(None);
            let (outcome, batch, usage) = self.poll(&call).await;
            counts[i].0 += 1;
            counts[i].1 += batch.len();
            let t = now_ms();
            self.tracker.borrow_mut().replied(source, self.answered_ms.take().unwrap_or(t));
            // Stored before the fixes are taken in, and so before any row that holds one.
            let ahead = match batch.is_empty() {
                true => None,
                false => self.tracker.borrow_mut().feed_ahead(source, t, FEED_AHEAD_MS),
            };
            rows_written += apply(&self.state.storage().sql(), ahead.as_slice())?;
            let (writes, spent, goes_on) = {
                let mut tracker = self.tracker.borrow_mut();
                let spent = tracker.note_usage(source, t, &usage);
                let goes_on = tracker.note_poll(&call, t, &outcome);
                tracker.ingest(batch, t);
                (tracker.settle(t), spent, goes_on)
            };
            rows_written += apply(&self.state.storage().sql(), &writes)?;
            flight_writes += flight_count(&writes);
            route_writes += route_count(&writes);
            // The rest of a failing source's round waits for its backoff, and the rest of a
            // source's month or rate window waits once its quota is spent. After a first
            // `429` adsb.fi's round goes on, once `wait_ms` has paused it.
            if let PollOutcome::Failed { error, .. } = outcome {
                errors[i].push(error);
                stopped[i] = !goes_on;
            }
            // A follower that answers, but slowly, would take the time of its lead's calls.
            let lead_left = feeds::spec(source)
                .follows
                .is_some_and(|lead| !stopped[lead.index()] && slots[n + 1..].contains(&lead));
            if feeds::too_slow(source, t - began, lead_left) {
                slow[i] = Some(t - began);
                stopped[i] = true;
            }
            if spent {
                let tracker = self.tracker.borrow();
                let st = tracker.schedule(source);
                let log = json!({
                    "quota_spent": source.name(),
                    "used_month": st.used_month,
                    "quota_month": st.quota_month,
                    "quota_day": st.quota_day,
                    "quota_left": st.quota_left,
                    "bytes_day": st.bytes_day,
                    "next_due_ms": st.next_due_ms,
                });
                console_log!("{}", log);
                stopped[i] = true;
            }
        }
        let mut polls = serde_json::Map::new();
        let round = |v: f64| (v * 10.0).round() / 10.0;
        for s in SourceId::ALL {
            let (n, fixes) = counts[s.index()];
            if n > 0 {
                let mut entry = json!({ "calls": n, "fixes": fixes, "errors": errors[s.index()] });
                // The call that took so long that the feed's round ended there.
                if let Some(took_ms) = slow[s.index()] {
                    entry["stopped_slow_ms"] = json!(took_ms);
                }
                if matches!(feeds::spec(s).coverage, Coverage::Circles { .. }) {
                    let tracker = self.tracker.borrow();
                    let centres: Vec<[f64; 2]> =
                        tracker.tick_centres(s).iter().map(|&(lat, lon)| [round(lat), round(lon)]).collect();
                    entry["centres"] = json!(centres);
                }
                polls.insert(s.name().into(), entry);
            }
        }
        // The feeds that are switched off, those of them that only lack permission, and the
        // names in the two variables that are no feed's.
        let switches = self.switches();
        let feeds_off: Vec<&str> =
            SourceId::ALL.into_iter().filter(|s| cfg.disabled[s.index()]).map(SourceId::name).collect();
        let feeds_unpermitted: Vec<&str> = switches.unpermitted.iter().map(|s| s.name()).collect();
        let feeds_unknown = switches.unknown;
        let t = now_ms();
        let writes = self.tracker.borrow_mut().sweep(t);
        let expired = writes.iter().filter(|w| matches!(w, Write::UpsertStay { expired: true, .. })).count();
        rows_written += apply(&self.state.storage().sql(), &writes)?;
        flight_writes += flight_count(&writes);
        route_writes += route_count(&writes);
        let purged = self.purge(t)?;
        let tracker = self.tracker.borrow();
        #[allow(unused_mut)]
        let mut log = json!({
            "tick_ms": started,
            "took_ms": now_ms() - started,
            "cut_short": cut_short,
            "feeds_off": feeds_off,
            "feeds_unknown": feeds_unknown,
            "feeds_unpermitted": feeds_unpermitted,
            "withheld_to_ms": self.tracker.borrow().withheld_to_ms(),
            "polls": polls,
            "refusals": self.refusals.take(),
            "tracked": tracker.crafts().count(),
            "live": api::live_count(&tracker, t),
            "stationary": api::open_stay_count(&tracker),
            "rows_written": rows_written,
            "flight_writes": flight_writes,
            "route_writes": route_writes,
            "routes": tracker.flights.routes.len(),
            "flights_today": tracker.flights.opened_today(t),
            "stays_expired": expired,
            "segments_purged": purged.map(|p| p.0),
            "stays_purged": purged.map(|p| p.1),
            "flights_purged": purged.map(|p| p.2),
            "routes_purged": purged.map(|p| p.3),
        });
        // The bodies no call took: their sources were not due, or are not enabled.
        #[cfg(feature = "replay")]
        {
            let mut feeds = self.replay.borrow_mut();
            let unused: Vec<&str> =
                SourceId::ALL.into_iter().filter(|s| feeds[s.index()].take().is_some()).map(SourceId::name).collect();
            log["replay_unused"] = json!(unused);
        }
        Ok(log)
    }

    /// Once per UTC day, deletes the segments, the closed stays and the flight legs that ended
    /// longer ago than they are kept, and the learned routes not flown for as long, from
    /// storage and from memory. Returns the rows each delete wrote, or `None` when it already
    /// ran today.
    fn purge(&self, now: i64) -> Result<Option<(usize, usize, usize, usize)>> {
        let day = now.div_euclid(DAY_MS);
        if self.purged_day.get() == day {
            return Ok(None);
        }
        self.purged_day.set(day);
        let sql = self.state.storage().sql();
        let segments = sql.exec(store::PURGE_SEGMENTS, vec![(now - SEGMENT_RETAIN_MS).into()])?.rows_written();
        let stays = sql.exec(store::PURGE_STAYS, vec![(now - STAY_RETAIN_MS).into()])?.rows_written();
        let flights = sql.exec(store::PURGE_FLIGHTS, vec![(now - FLIGHT_RETAIN_MS).into()])?.rows_written();
        let learned = sql.exec(store::PURGE_ROUTES, vec![(now - routes::EXPIRE_MS).into()])?.rows_written();
        let mut tracker = self.tracker.borrow_mut();
        tracker.flights.routes.expire(now);
        // The tallies older than they are kept, and the misses that are no longer the latest.
        let (day_ms, landed_ms) = tracker.flights.accuracy.expire(now);
        let habits_ms = tracker.flights.watch.expire(now);
        let purges =
            [(store::PURGE_SCORES, day_ms), (store::PURGE_MISSES, landed_ms), (store::PURGE_HABIT_SCORES, habits_ms)];
        // A failure here costs nothing else: the other purges are done and reported.
        for (purge, before) in purges {
            if let Err(e) = sql.exec(purge, vec![before.into()]) {
                unscored(&e);
            }
        }
        Ok(Some((segments, stays, flights, learned)))
    }

    /// The weather source's reply for one station, or `None` when it failed. A replay build
    /// asks nobody, as with the feeds, so there the source always fails.
    async fn weather_body(&self, station: &str) -> Option<String> {
        #[cfg(feature = "replay")]
        {
            let _ = station;
            None
        }
        #[cfg(not(feature = "replay"))]
        {
            let headers = Headers::new();
            let _ = headers.set("user-agent", USER_AGENT);
            let _ = headers.set("accept", "application/json");
            let mut init = RequestInit::new();
            init.with_method(Method::Get).with_headers(headers);
            let req = Request::new_with_init(&weather::url(station), &init).ok()?;
            // 204 is the source's "no report for this station", with an empty body.
            fetch_text(req).await.ok().filter(|r| r.status == 200 || r.status == 204).map(|r| r.body)
        }
    }

    /// Makes one call. Also returns what the reply said of the feed's quotas.
    async fn poll(&self, call: &Call) -> (PollOutcome, Vec<Report>, Usage) {
        #[cfg(feature = "replay")]
        {
            let body = self.replay.borrow_mut()[call.source.index()].take();
            replay::poll(call.source, body)
        }
        #[cfg(not(feature = "replay"))]
        {
            self.poll_network(call).await
        }
    }

    /// Fetches one call from its feed.
    async fn poll_network(&self, call: &Call) -> (PollOutcome, Vec<Report>, Usage) {
        let source = call.source;
        let failed = |error: String, retry_after_ms: Option<i64>| {
            (PollOutcome::Failed { error, retry_after_ms }, Vec::new(), Usage::default())
        };
        let headers = Headers::new();
        let _ = headers.set("user-agent", USER_AGENT);
        let _ = headers.set("accept", "application/json");
        if source == SourceId::OpenSky && self.config().opensky_auth {
            match self.opensky_token().await {
                Ok(token) => {
                    let _ = headers.set("authorization", &format!("Bearer {token}"));
                }
                Err(e) => return failed(format!("token: {e}"), None),
            }
        }
        if source == SourceId::FlyItaly {
            let Some(key) = self.text("FLYITALY_API_KEY") else { return failed("no FLYITALY_API_KEY".into(), None) };
            let _ = headers.set("x-api-key", key.trim());
        }
        // adsb.lol answers without a key. A key raises its daily quota.
        if source == SourceId::AdsbLol
            && let Some(key) = self.text("ADSBLOL_API_KEY")
        {
            let _ = headers.set("x-api-key", key.trim());
        }
        let mut init = RequestInit::new();
        init.with_headers(headers);
        let req = match Request::new_with_init(&call.url, &init) {
            Ok(r) => r,
            Err(e) => return failed(e.to_string(), None),
        };
        let reply = match fetch_text(req).await {
            Ok(reply) => reply,
            Err(e) => return failed(e, None),
        };
        self.answered_ms.set(Some(reply.answered_ms));
        if reply.status == 429 {
            let headers: serde_json::Map<String, Value> =
                reply.rate_headers.iter().map(|(name, value)| (name.clone(), json!(value))).collect();
            self.refusals.borrow_mut().push(json!({
                "feed": source.name(),
                "at_ms": reply.answered_ms,
                "retry_after_ms": reply.retry_after_ms,
                "headers": headers,
            }));
        }
        let (outcome, fixes) = if !(200..300).contains(&reply.status) {
            (
                PollOutcome::Failed { error: format!("HTTP {}", reply.status), retry_after_ms: reply.retry_after_ms },
                vec![],
            )
        } else {
            match (feeds::spec(source).parse)(&reply.body) {
                Ok(fixes) => (PollOutcome::Ok { fixes: fixes.len() }, fixes),
                Err(e) => (PollOutcome::Failed { error: e.to_string(), retry_after_ms: None }, vec![]),
            }
        };
        (outcome, fixes, reply.usage)
    }

    async fn opensky_token(&self) -> std::result::Result<String, String> {
        let now = now_ms();
        if let Some((token, expires)) = &*self.token.borrow()
            && now < expires - TOKEN_EARLY_MS
        {
            return Ok(token.clone());
        }
        let id = self.text("OPENSKY_CLIENT_ID").ok_or("no client id")?;
        let secret = self.text("OPENSKY_CLIENT_SECRET").ok_or("no client secret")?;
        let headers = Headers::new();
        let _ = headers.set("content-type", "application/x-www-form-urlencoded");
        let _ = headers.set("user-agent", USER_AGENT);
        let mut init = RequestInit::new();
        init.with_method(Method::Post)
            .with_headers(headers)
            .with_body(Some(feeds::opensky_token_body(&id, &secret).into()));
        let req = Request::new_with_init(OPENSKY_TOKEN_URL, &init).map_err(|e| e.to_string())?;
        let reply = fetch_text(req).await?;
        if reply.status != 200 {
            return Err(format!("HTTP {}", reply.status));
        }
        let v: Value = serde_json::from_str(&reply.body).map_err(|e| e.to_string())?;
        let token = v["access_token"].as_str().ok_or("no access_token")?.to_string();
        let expires_in = v["expires_in"].as_f64().unwrap_or(300.0);
        *self.token.borrow_mut() = Some((token.clone(), now + (expires_in * 1000.0) as i64));
        Ok(token)
    }
}

/// Runs the writes and returns the rows SQLite reports as written.
fn apply(sql: &SqlStorage, writes: &[Write]) -> Result<usize> {
    let mut rows = 0;
    for w in writes {
        let cursor = match w {
            Write::UpsertStay {
                icao,
                started_ms,
                lat,
                lon,
                ground,
                last_seen_ms,
                ended_ms,
                callsign,
                reg,
                type_code,
                category,
                expired,
            } => sql.exec(
                store::UPSERT_STAY,
                vec![
                    key(*icao),
                    (*started_ms).into(),
                    (*lat).into(),
                    (*lon).into(),
                    i64::from(*ground).into(),
                    (*last_seen_ms).into(),
                    (*ended_ms).into(),
                    callsign.clone().into(),
                    reg.clone().into(),
                    type_code.clone().into(),
                    category.clone().into(),
                    i64::from(*expired).into(),
                ],
            )?,
            Write::UpsertSegment { icao, started_ms, ended_ms, points_json } => sql.exec(
                store::UPSERT_SEGMENT,
                vec![key(*icao), (*started_ms).into(), (*ended_ms).into(), points_json.as_str().into()],
            )?,
            Write::UpsertFlight { row: r, renamed } => sql.exec(
                &store::upsert_flight(*renamed),
                vec![
                    r.icao.into(),
                    r.started_ms.into(),
                    r.callsign.clone().into(),
                    r.reg.clone().into(),
                    r.type_code.clone().into(),
                    r.takeoff_ms.into(),
                    r.landed_ms.into(),
                    r.status.into(),
                    r.origin.clone().into(),
                    r.dest.clone().into(),
                    r.max_alt_ft.into(),
                    r.dist_km.into(),
                    r.last_ms.into(),
                    r.last_lat.into(),
                    r.last_lon.into(),
                    r.last_alt_ft.into(),
                    r.touch_and_goes.into(),
                ],
            )?,
            Write::UpsertRoute { row: r } => sql.exec(
                store::UPSERT_ROUTE,
                vec![
                    r.callsign.as_str().into(),
                    r.origin.as_str().into(),
                    r.dest.as_str().into(),
                    r.seen.into(),
                    r.weight.into(),
                    r.last_ms.into(),
                    r.prev_ms.into(),
                    r.dur_s.into(),
                    r.dur_n.into(),
                    r.dep_min.into(),
                    r.days.into(),
                    r.departures.clone().into(),
                ],
            )?,
            Write::DeleteRoute { callsign, origin, dest } => sql.exec(
                store::DELETE_ROUTE,
                vec![callsign.as_str().into(), origin.as_str().into(), dest.as_str().into()],
            )?,
            Write::UpsertFeedLast { source, mark } => sql.exec(
                store::UPSERT_FEED_LAST,
                vec![source.name().into(), mark.last_ms.into(), mark.hour_ms.into(), mark.fixes.into()],
            )?,
            Write::UpsertScore { row: r } => match sql.exec(
                store::UPSERT_SCORE,
                vec![
                    r.day_ms.into(),
                    r.source.as_str().into(),
                    r.bucket.into(),
                    r.checkpoint.as_str().into(),
                    r.n.into(),
                    r.ok.into(),
                    r.eta_n.into(),
                    r.eta_5.into(),
                    r.eta_10.into(),
                    r.eta_20.into(),
                    r.eta_abs_s.into(),
                    r.eta_bias_s.into(),
                ],
            ) {
                Ok(cursor) => cursor,
                Err(e) => {
                    unscored(&e);
                    continue;
                }
            },
            Write::UpsertHabitScore { row: r } => match sql.exec(
                store::UPSERT_HABIT_SCORE,
                vec![r.day_ms.into(), r.listed.into(), r.in_window.into(), r.outside.into(), r.unheard.into()],
            ) {
                Ok(cursor) => cursor,
                Err(e) => {
                    unscored(&e);
                    continue;
                }
            },
            Write::InsertMiss { row: r } => match sql.exec(
                store::INSERT_MISS,
                vec![
                    r.landed_ms.into(),
                    r.icao.into(),
                    r.checkpoint.as_str().into(),
                    r.started_ms.into(),
                    r.callsign.clone().into(),
                    r.origin.clone().into(),
                    r.predicted.as_str().into(),
                    r.actual.clone().into(),
                    r.source.as_str().into(),
                    r.bucket.into(),
                    r.at_ms.into(),
                    r.eta_error_s.into(),
                ],
            ) {
                Ok(cursor) => cursor,
                Err(e) => {
                    unscored(&e);
                    continue;
                }
            },
            Write::UpsertInferred { row: r } => sql.exec(
                store::UPSERT_INFERRED,
                vec![
                    r.icao.into(),
                    r.since_ms.into(),
                    r.started_ms.into(),
                    r.airport.as_str().into(),
                    r.how.into(),
                    r.last_lat.into(),
                    r.last_lon.into(),
                    r.last_alt_ft.into(),
                    r.callsign.clone().into(),
                    r.reg.clone().into(),
                    r.type_code.clone().into(),
                    r.category.clone().into(),
                ],
            )?,
            Write::DeleteInferred { icao } => sql.exec(store::DELETE_INFERRED, vec![key(*icao)])?,
            Write::UpsertSourceHour {
                hour_ms,
                source,
                polls,
                errors,
                fixes,
                compared,
                outliers,
                dev_p50_m,
                dev_p90_m,
                age_p50_s,
            } => sql.exec(
                store::UPSERT_SOURCE_HOUR,
                vec![
                    (*hour_ms).into(),
                    source.name().into(),
                    i64::from(*polls).into(),
                    i64::from(*errors).into(),
                    i64::from(*fixes).into(),
                    i64::from(*compared).into(),
                    i64::from(*outliers).into(),
                    (*dev_p50_m).into(),
                    (*dev_p90_m).into(),
                    (*age_p50_s).into(),
                ],
            )?,
        };
        rows += cursor.rows_written();
    }
    Ok(rows)
}

/// A tally or a miss that could not be written. The tallies are counts about the legs, so
/// the tick's other rows, the legs among them, are written all the same, and memory goes on
/// counting.
fn unscored(e: &Error) {
    console_error!("{}", json!({ "score_write_error": e.to_string() }));
}

/// All state lives in memory, and an idle Durable Object with nothing pending is
/// hibernated after about 10 s, which discards it. Ticks leave 10 to 15 s idle each
/// minute. A tick of more than a minute also makes the host skip the next one, and then no
/// request may come until 120 s after it began. A pending timer keeps the object, so it
/// outlasts one skipped minute, and the 10 s, with some to spare.
fn stay_in_memory() {
    const HOLD_MS: i32 = 150_000;
    let global = js_sys::global();
    let Ok(set_timeout) = js_sys::Reflect::get(&global, &"setTimeout".into()) else { return };
    let Ok(set_timeout) = set_timeout.dyn_into::<js_sys::Function>() else { return };
    let noop = wasm_bindgen::closure::Closure::once_into_js(|| {});
    let _ = set_timeout.call2(&global, &noop, &HOLD_MS.into());
}

impl playback::Sql for SqlStorage {
    fn run(&self, query: &str, binds: Vec<playback::Value>) -> std::result::Result<Vec<Vec<playback::Value>>, String> {
        use playback::Value;
        let binds = binds.into_iter().map(|v| match v {
            Value::Null => SqlStorageValue::Null,
            Value::Int(v) => SqlStorageValue::Integer(v),
            Value::Real(v) => SqlStorageValue::Float(v),
            Value::Text(v) => SqlStorageValue::String(v),
            Value::Blob(v) => SqlStorageValue::Blob(v),
        });
        let read = |v: SqlStorageValue| match v {
            SqlStorageValue::Null => Value::Null,
            SqlStorageValue::Boolean(v) => Value::Int(v.into()),
            SqlStorageValue::Integer(v) => Value::Int(v),
            SqlStorageValue::Float(v) => Value::Real(v),
            SqlStorageValue::String(v) => Value::Text(v),
            SqlStorageValue::Blob(v) => Value::Blob(v),
        };
        let rows = self.exec(query, binds.collect::<Vec<_>>()).map_err(|e| e.to_string())?;
        rows.raw().map(|row| Ok(row.map_err(|e| e.to_string())?.into_iter().map(read).collect())).collect()
    }
}

fn key(icao: Icao) -> SqlStorageValue {
    i64::from(icao.0).into()
}

/// What a fetch returned.
struct Reply {
    status: u16,
    /// When the status and the headers arrived, before the body.
    answered_ms: i64,
    retry_after_ms: Option<i64>,
    /// The headers of a `429` that say something of the rate limit, at most 16.
    rate_headers: Vec<(String, String)>,
    /// This month's use and quota, from FlyItalyADSB's `x-fia-used-month` and
    /// `x-fia-quota-month`, and the rate windows, from adsb.lol's `x-ratelimit-*`, read
    /// whatever the status.
    usage: Usage,
    body: String,
}

/// Fetches with a deadline that covers the body too.
async fn fetch_text(req: Request) -> std::result::Result<Reply, String> {
    let controller = AbortController::default();
    let signal = controller.signal();
    let work = async {
        let mut resp = Fetch::Request(req).send_with_signal(&signal).await.map_err(|e| e.to_string())?;
        let status = resp.status_code();
        let answered_ms = now_ms();
        let rate_headers: Vec<(String, String)> = match status {
            429 => resp.headers().entries().filter(|(name, _)| feeds::is_rate_header(name)).take(16).collect(),
            _ => Vec::new(),
        };
        let header = |name: &str| resp.headers().get(name).ok().flatten();
        let retry_after_ms = feeds::retry_after_ms(
            header("x-rate-limit-retry-after-seconds").as_deref(),
            header("retry-after").as_deref(),
        );
        let mut usage = Usage {
            bytes: 0,
            month: feeds::month_quota(header("x-fia-used-month").as_deref(), header("x-fia-quota-month").as_deref()),
            rate: feeds::rate_limit(
                header("x-ratelimit-limit").as_deref(),
                header("x-ratelimit-remaining").as_deref(),
                header("x-ratelimit-reset").as_deref(),
            ),
        };
        let body = resp.text().await.map_err(|e| e.to_string())?;
        usage.bytes = body.len() as u64;
        Ok(Reply { status, answered_ms, retry_after_ms, rate_headers, usage, body })
    };
    let timer = Delay::from(Duration::from_millis(FETCH_TIMEOUT_MS as u64));
    match select(std::pin::pin!(work), std::pin::pin!(timer)).await {
        Either::Left((result, _)) => result,
        Either::Right(_) => {
            controller.abort();
            Err("timeout".into())
        }
    }
}

/// The test-only replay of recorded feed bodies. See the top of this file.
#[cfg(feature = "replay")]
mod replay {
    use std::cell::Cell;
    use std::collections::BTreeMap;

    use serde_json::json;
    use worker::wasm_bindgen::JsCast;
    use worker::*;

    use super::{Hub, respond};
    use crate::feeds::{self, PollOutcome, Usage};
    use crate::model::{Report, SourceId};

    thread_local! {
        /// What the allocator held before the last tick, the most during it, and after it.
        static LAST_TICK_HEAP: Cell<[usize; 3]> = const { Cell::new([0; 3]) };
    }

    /// The body each source's next call returns, by `SourceId::index()`.
    pub type Feeds = [Option<String>; SourceId::COUNT];

    thread_local! {
        pub static CLOCK_OFFSET_MS: Cell<i64> = const { Cell::new(0) };
    }

    const CLOCK_TABLE: &str = "CREATE TABLE IF NOT EXISTS replay_clock \
        (id INTEGER PRIMARY KEY CHECK (id = 0), offset_ms INTEGER NOT NULL)";

    #[derive(serde::Deserialize)]
    struct Offset {
        offset_ms: i64,
    }

    /// `POST /replay/tick`: the time the tick runs at, and each feed's raw reply by source name.
    #[derive(serde::Deserialize)]
    struct Tick {
        now_ms: i64,
        #[serde(default)]
        feeds: BTreeMap<String, String>,
    }

    /// `POST /replay/tiles`.
    #[derive(Default, serde::Deserialize)]
    #[serde(default)]
    struct Tiles {
        pieces: u32,
        paced: bool,
    }

    /// Sets the clock before the start reads the database: back where the last tick before a
    /// restart left it, or, in a database no tick has run on, at `SKYTRACE_REPLAY_START_MS`.
    /// So the replayed time never runs backwards, as the real one does not.
    pub fn load_clock(sql: &SqlStorage, env: &Env) {
        let stored = sql
            .exec(CLOCK_TABLE, None)
            .and_then(|_| sql.exec("SELECT offset_ms FROM replay_clock", None))
            .and_then(|c| c.to_array::<Offset>());
        let start = || env.var("SKYTRACE_REPLAY_START_MS").ok().and_then(|v| v.to_string().trim().parse::<i64>().ok());
        let offset = match stored.ok().and_then(|rows| rows.first().map(|row| row.offset_ms)) {
            Some(offset) => offset,
            None => match start() {
                Some(start_ms) => start_ms - Date::now().as_millis() as i64,
                None => return,
            },
        };
        CLOCK_OFFSET_MS.with(|c| c.set(offset));
    }

    /// What a call of `source` gets from the body replayed for it: the feed's own parser reads it.
    pub fn poll(source: SourceId, body: Option<String>) -> (PollOutcome, Vec<Report>, Usage) {
        let Some(body) = body else {
            let failed = PollOutcome::Failed { error: "no replayed body".into(), retry_after_ms: None };
            return (failed, Vec::new(), Usage::default());
        };
        match (feeds::spec(source).parse)(&body) {
            Ok(fixes) => (PollOutcome::Ok { fixes: fixes.len() }, fixes, Usage::default()),
            Err(e) => {
                (PollOutcome::Failed { error: e.to_string(), retry_after_ms: None }, Vec::new(), Usage::default())
            }
        }
    }

    impl Hub {
        /// The replay routes. They answer only where `SKYTRACE_REPLAY` is bound to `1`, which
        /// the test's workerd config does and `wrangler.toml` does not.
        pub async fn replay(&self, mut req: Request) -> Result<Response> {
            if self.text("SKYTRACE_REPLAY").as_deref() != Some("1") {
                return respond(404, &json!({ "error": "not found" }));
            }
            let sql = self.state.storage().sql();
            match (req.method(), req.path().as_str()) {
                (Method::Post, "/replay/tick") => {
                    let tick: Tick = match serde_json::from_str(&req.text().await?) {
                        Ok(t) => t,
                        Err(e) => return respond(400, &json!({ "error": e.to_string() })),
                    };
                    let mut bodies = Feeds::default();
                    for (name, body) in tick.feeds {
                        let Some(source) = SourceId::from_name(&name) else {
                            return respond(400, &json!({ "error": format!("no feed is named {name}") }));
                        };
                        bodies[source.index()] = Some(body);
                    }
                    let offset = tick.now_ms - Date::now().as_millis() as i64;
                    CLOCK_OFFSET_MS.with(|c| c.set(offset));
                    sql.exec(CLOCK_TABLE, None)?;
                    sql.exec("INSERT OR REPLACE INTO replay_clock (id, offset_ms) VALUES (0, ?)", vec![offset.into()])?;
                    *self.replay.borrow_mut() = bodies;
                    // The request's own text is gone by now, and the bodies are held: what a
                    // deployed tick holds once a fetch has returned.
                    let before = crate::mem::heap().live_bytes;
                    crate::mem::reset_peak();
                    let reply = self.tick().await;
                    let after = crate::mem::heap();
                    LAST_TICK_HEAP.with(|c| c.set([before, after.peak_bytes, after.live_bytes]));
                    reply
                }
                // The cron makes no tiles here either: so many pieces of the work at once, or,
                // with `paced`, as the deployed cron does them.
                (Method::Post, "/replay/tiles") => {
                    let asked: Tiles = serde_json::from_str(&req.text().await?).unwrap_or_default();
                    if asked.paced {
                        return self.make_tiles().await;
                    }
                    let mut pieces = 0;
                    while pieces < asked.pieces && self.make_piece()? {
                        pieces += 1;
                    }
                    respond(200, &json!({ "pieces": pieces, "more": pieces == asked.pieces }))
                }
                // What no public route reports: the size of the Worker's memory and database.
                (Method::Get, "/replay/stats") => {
                    let memory: js_sys::WebAssembly::Memory = wasm_bindgen::memory().unchecked_into();
                    let buffer: js_sys::ArrayBuffer = memory.buffer().unchecked_into();
                    let [before, peak, after] = LAST_TICK_HEAP.with(Cell::get);
                    respond(
                        200,
                        &json!({
                            "now_ms": super::now_ms(),
                            "wasm_memory_bytes": buffer.byte_length(),
                            "database_bytes": sql.database_size(),
                            "heap": crate::mem::heap(),
                            "last_tick_heap": { "before_bytes": before, "peak_bytes": peak, "after_bytes": after },
                            "tracker": self.tracker.borrow().memory(),
                        }),
                    )
                }
                _ => respond(404, &json!({ "error": "not found" })),
            }
        }
    }
}
