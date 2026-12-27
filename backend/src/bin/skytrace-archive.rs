//! Reads one UTC day of adsb.lol's archive and writes it as batches for
//! `POST /v1/archive/import`. It runs on a machine, never in the Worker: a day is about 3 GB
//! of tar. The parsing, the legs and the simplifier are the backend's own, from
//! `skytrace_backend::archive`.
//!
//! ```text
//! curl -sSL <release>.tar.aa <release>.tar.ab \
//!   | skytrace-archive --day 2026-12-26 --release v2026.12.26-planes-readsb-prod-0 \
//!       --out archive-out --carry archive-out/carry.json
//! ```
//!
//! `--tar FILE` reads a tar from a file, `--dir DIR` the trace files of an extracted day, and
//! with neither the tar comes on standard input. `--carry FILE` is read before the day, when
//! it exists, and written after it: the legs still in the air at midnight, which end in a
//! later day. Import days in order with one carry file and a flight across midnight is one
//! leg. The file names the day it was written after, and a run of any day but the next is
//! refused: the same day again, or a later one, would begin from the wrong flights and list a
//! day with part of its legs. `--batch N` sets how many legs a batch file holds, 2,000 unless given.
//! `--no-tracks` writes the legs without their tracks, about a fifth of the size: such a flight
//! is listed with its airports and times, and has no replay.
//!
//! It writes `OUT/<day>/batch-00001.json` and so on, then `OUT/<day>/manifest.json`, and
//! prints what the day held as one line of JSON. It sends nothing anywhere:
//! `scripts/archive-load.sh` posts the files.

use std::collections::HashMap;
use std::fs;
use std::io::{self, BufReader, BufWriter, Read, Write as _};
use std::path::{Path, PathBuf};
use std::time::Instant;

use flate2::read::MultiGzDecoder;
use skytrace_backend::archive::{self, Batch, BatchLeg, Carry, Leg, Manifest};

const DAY_MS: i64 = 86_400_000;

struct Args {
    day: i64,
    release: String,
    out: PathBuf,
    carry: Option<PathBuf>,
    tar: Option<PathBuf>,
    dir: Option<PathBuf>,
    batch: usize,
    no_tracks: bool,
}

fn usage(problem: &str) -> ! {
    eprintln!(
        "{problem}\nusage: skytrace-archive --day YYYY-MM-DD --release TAG --out DIR \
         [--carry FILE] [--tar FILE | --dir DIR] [--batch N] [--no-tracks]"
    );
    std::process::exit(2)
}

fn args() -> Args {
    let mut given: HashMap<String, String> = HashMap::new();
    let mut argv = std::env::args().skip(1);
    let mut no_tracks = false;
    while let Some(name) = argv.next() {
        if name == "--no-tracks" {
            no_tracks = true;
            continue;
        }
        let known = ["--day", "--release", "--out", "--carry", "--tar", "--dir", "--batch"];
        if !known.contains(&name.as_str()) {
            usage(&format!("unknown argument {name}"));
        }
        let Some(value) = argv.next() else { usage(&format!("{name} needs a value")) };
        given.insert(name, value);
    }
    let need = |name: &str| given.get(name).cloned().unwrap_or_else(|| usage(&format!("{name} is required")));
    let day = need("--day");
    Args {
        day: archive::parse_day(&day).unwrap_or_else(|| usage("--day must be like 2026-12-26")),
        release: need("--release"),
        out: need("--out").into(),
        carry: given.get("--carry").map(PathBuf::from),
        tar: given.get("--tar").map(PathBuf::from),
        dir: given.get("--dir").map(PathBuf::from),
        batch: given.get("--batch").map_or(2_000, |n| {
            n.parse().ok().filter(|n| *n > 0).unwrap_or_else(|| usage("--batch must be a whole number above 0"))
        }),
        no_tracks,
    }
}

/// What the day held. Printed at the end, and the source of every figure in the README.
#[derive(Default, serde::Serialize)]
struct Tally {
    day: String,
    release: String,
    /// Trace files read.
    files: u64,
    /// Bytes of them as the archive holds them, gzipped, and as JSON.
    gz_bytes: u64,
    json_bytes: u64,
    /// Rows of the traces read as fixes.
    rows: u64,
    /// Files left out: addresses that are not ICAO ones, vehicles and transmitters, files of
    /// another day, and files that did not parse.
    non_icao_or_vehicle: u64,
    other_day: u64,
    unreadable: u64,
    /// Aircraft with at least one leg that ended.
    aircraft: u64,
    flights: u64,
    landed: u64,
    with_origin: u64,
    with_destination: u64,
    with_both: u64,
    across_midnight: u64,
    points: u64,
    track_bytes: u64,
    /// Bytes of the batch files written.
    batch_bytes: u64,
    /// Hours between the first and the last fix of the legs.
    flight_hours: f64,
    /// Aircraft handed to the next day, and those of them in the air.
    carried: u64,
    carried_airborne: u64,
    seconds: f64,
}

/// The carry file: what the day `after` left for the next one.
#[derive(serde::Deserialize, serde::Serialize)]
struct CarryFile {
    /// `2026-12-25`: the day whose run wrote the file.
    after: String,
    aircraft: Vec<Carry>,
}

struct Out {
    dir: PathBuf,
    day: String,
    release: String,
    size: usize,
    no_tracks: bool,
    pending: Vec<BatchLeg>,
    written: usize,
    bytes: u64,
}

impl Out {
    fn put(&mut self, leg: &Leg) -> io::Result<()> {
        let mut packed = BatchLeg::of(leg);
        if self.no_tracks {
            packed.track.clear();
        }
        self.pending.push(packed);
        if self.pending.len() >= self.size { self.flush() } else { Ok(()) }
    }

    fn write(&mut self, name: &str, batch: &Batch) -> io::Result<()> {
        let body = serde_json::to_vec(batch).map_err(io::Error::other)?;
        self.bytes += body.len() as u64;
        fs::write(self.dir.join(name), body)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        self.written += 1;
        let flights = std::mem::take(&mut self.pending);
        let batch = Batch { day: self.day.clone(), release: self.release.clone(), flights, manifest: None };
        self.write(&format!("batch-{:05}.json", self.written), &batch)
    }
}

/// The trace files of a tar, in its order, as `(name, bytes as stored)`.
fn each_in_tar(mut tar: impl Read, mut each: impl FnMut(&str, Vec<u8>) -> io::Result<()>) -> io::Result<()> {
    let mut header = [0u8; 512];
    // A tar ends with blocks of zeros. One that stops without them was cut off, as when a
    // download fails half way, and the day would be listed with part of its flights.
    let mut ended = false;
    loop {
        match tar.read_exact(&mut header) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && ended => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(io::Error::other("the tar stops before its end: was the download cut off?"));
            }
            Err(e) => return Err(e),
        }
        if header.iter().all(|b| *b == 0) {
            ended = true;
            continue;
        }
        let text = |from: usize, len: usize| {
            let field = &header[from..from + len];
            let end = field.iter().position(|b| *b == 0).unwrap_or(len);
            String::from_utf8_lossy(&field[..end]).into_owned()
        };
        let size = u64::from_str_radix(text(124, 12).trim(), 8)
            .map_err(|_| io::Error::other("a tar header with no size: is this the whole tar, from its start?"))?;
        let (name, prefix, kind) = (text(0, 100), text(345, 155), header[156]);
        let name = if prefix.is_empty() { name } else { format!("{prefix}/{name}") };
        let padded = size.div_ceil(512) * 512;
        let file = name.rsplit('/').next().unwrap_or("");
        if matches!(kind, b'0' | 0) && file.starts_with("trace_full_") && size <= 256 << 20 {
            let mut body = vec![0u8; size as usize];
            tar.read_exact(&mut body).map_err(|e| io::Error::other(format!("{name} is cut off: {e}")))?;
            io::copy(&mut tar.by_ref().take(padded - size), &mut io::sink())?;
            each(&name, body)?;
        } else {
            io::copy(&mut tar.by_ref().take(padded), &mut io::sink())?;
        }
    }
}

/// The trace files under a folder, in the order of their paths.
fn each_in_dir(dir: &Path, each: &mut impl FnMut(&str, Vec<u8>) -> io::Result<()>) -> io::Result<()> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?.map(|e| e.map(|e| e.path())).collect::<io::Result<_>>()?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            each_in_dir(&path, each)?;
        } else if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("trace_full_")) {
            each(&path.to_string_lossy(), fs::read(&path)?)?;
        }
    }
    Ok(())
}

/// The archive stores each trace gzipped under a `.json` name.
fn gunzip(stored: Vec<u8>) -> io::Result<Vec<u8>> {
    if !stored.starts_with(&[0x1f, 0x8b]) {
        return Ok(stored);
    }
    let mut json = Vec::with_capacity(stored.len() * 8);
    MultiGzDecoder::new(stored.as_slice()).read_to_end(&mut json)?;
    Ok(json)
}

fn main() -> io::Result<()> {
    let args = args();
    let began = Instant::now();
    let day_start_ms = args.day * DAY_MS;
    let day = archive::day_name(args.day);
    let mut carried: HashMap<u32, Carry> = match args.carry.as_deref().filter(|p| p.exists()) {
        Some(path) => {
            let file: CarryFile = serde_json::from_reader(BufReader::new(fs::File::open(path)?))
                .map_err(|e| io::Error::other(format!("{}: {e}", path.display())))?;
            let before = archive::day_name(args.day - 1);
            if file.after != before {
                return Err(io::Error::other(format!(
                    "{} was written after {}, and {day} begins from the carry after {before}. Run the days in \
                     order, each once. To begin again at {day} without the flights in the air at its start, \
                     remove the file.",
                    path.display(),
                    file.after
                )));
            }
            file.aircraft.into_iter().map(|c| (c.icao, c)).collect()
        }
        None => HashMap::new(),
    };
    let dir = args.out.join(&day);
    fs::create_dir_all(&dir)?;
    // Files of an earlier run of the same day would be posted beside this run's.
    for old in fs::read_dir(&dir)? {
        let old = old?.path();
        if old.extension().is_some_and(|e| e == "json") {
            fs::remove_file(old)?;
        }
    }
    let mut out = Out {
        dir,
        day: day.clone(),
        release: args.release.clone(),
        size: args.batch,
        no_tracks: args.no_tracks,
        pending: Vec::new(),
        written: 0,
        bytes: 0,
    };
    let mut tally = Tally { day: day.clone(), release: args.release.clone(), ..Tally::default() };
    let mut next: Vec<Carry> = Vec::new();
    let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();

    let mut hand_on = |legs: Vec<Leg>, carry: Option<Carry>, tally: &mut Tally, out: &mut Out| -> io::Result<()> {
        tally.aircraft += u64::from(!legs.is_empty());
        for leg in &legs {
            let r = &leg.row;
            tally.flights += 1;
            tally.landed += u64::from(r.status == 1);
            tally.with_origin += u64::from(r.origin.is_some());
            tally.with_destination += u64::from(r.dest.is_some());
            tally.with_both += u64::from(r.origin.is_some() && r.dest.is_some());
            tally.across_midnight += u64::from(r.started_ms < day_start_ms);
            tally.points += leg.points.len() as u64;
            tally.track_bytes += archive::encode(&leg.points).len() as u64;
            tally.flight_hours += (r.last_ms - r.started_ms) as f64 / 3_600_000.0;
            out.put(leg)?;
        }
        if let Some(c) = carry {
            tally.carried += 1;
            tally.carried_airborne += u64::from(c.row.as_ref().is_some_and(|r| r.status == 0));
            next.push(c);
        }
        Ok(())
    };

    let mut each = |name: &str, stored: Vec<u8>| -> io::Result<()> {
        tally.files += 1;
        tally.gz_bytes += stored.len() as u64;
        let json = match gunzip(stored) {
            Ok(json) => json,
            Err(e) => {
                tally.unreadable += 1;
                eprintln!("{name}: {e}");
                return Ok(());
            }
        };
        tally.json_bytes += json.len() as u64;
        let trace = match archive::parse(&json) {
            Ok(Some(trace)) => trace,
            Ok(None) => {
                tally.non_icao_or_vehicle += 1;
                return Ok(());
            }
            Err(e) => {
                tally.unreadable += 1;
                eprintln!("{name}: {e}");
                return Ok(());
            }
        };
        if trace.day_start_ms != day_start_ms || !seen.insert(trace.icao.0) {
            tally.other_day += 1;
            return Ok(());
        }
        tally.rows += trace.rows.len() as u64;
        let (legs, carry) = archive::walk(&trace, carried.remove(&trace.icao.0));
        hand_on(legs, carry, &mut tally, &mut out)
    };
    match (&args.dir, &args.tar) {
        (Some(dir), _) => each_in_dir(dir, &mut each)?,
        (None, Some(tar)) => each_in_tar(BufReader::with_capacity(1 << 20, fs::File::open(tar)?), &mut each)?,
        (None, None) => each_in_tar(BufReader::with_capacity(1 << 20, io::stdin().lock()), &mut each)?,
    }
    // Aircraft the day before left in the air and today's archive does not hold.
    let mut left: Vec<Carry> = carried.into_values().collect();
    left.sort_unstable_by_key(|c| c.icao);
    for c in left {
        let (legs, carry) = archive::unheard(c, day_start_ms);
        hand_on(legs, carry, &mut tally, &mut out)?;
    }
    out.flush()?;
    // What the backend will hold: no points of a day read without tracks.
    let held = |n: u64| if args.no_tracks { 0 } else { n as i64 };
    let manifest = Manifest {
        aircraft: tally.aircraft as i64,
        flights: tally.flights as i64,
        points: held(tally.points),
        track_bytes: held(tally.track_bytes),
    };
    let batch = Batch { day: day.clone(), release: args.release, flights: Vec::new(), manifest: Some(manifest) };
    out.write("manifest.json", &batch)?;
    if let Some(path) = &args.carry {
        next.sort_unstable_by_key(|c| c.icao);
        let mut file = BufWriter::new(fs::File::create(path)?);
        serde_json::to_writer(&mut file, &CarryFile { after: day, aircraft: next }).map_err(io::Error::other)?;
        file.flush()?;
    }
    tally.batch_bytes = out.bytes;
    tally.seconds = began.elapsed().as_secs_f64();
    println!("{}", serde_json::to_string(&tally).map_err(io::Error::other)?);
    Ok(())
}
