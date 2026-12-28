//! Embeds the built web app in the crate, so the Worker serves the site and the API from one
//! origin. `SKYTRACE_WEB_DIR` names the folder `vite build` wrote. Without it nothing is
//! embedded and the Worker serves the API alone, which is what `cargo test` and the lints build.
//!
//! It also packs the VRS standing-data routes for `src/standing.rs`, and the heliports and
//! small airfields for `src/places.rs`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

/// The whole site is held in the Worker's memory, so a build that grew past this is refused.
const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;

fn main() {
    standing_routes();
    places();
    println!("cargo:rerun-if-env-changed=SKYTRACE_WEB_DIR");
    let mut files: Vec<(String, PathBuf)> = Vec::new();
    if let Some(dir) = env::var_os("SKYTRACE_WEB_DIR").filter(|d| !d.is_empty()) {
        let dir = fs::canonicalize(&dir).unwrap_or_else(|e| panic!("SKYTRACE_WEB_DIR {dir:?}: {e}"));
        println!("cargo:rerun-if-changed={}", dir.display());
        walk(&dir, &dir, &mut files);
        files.sort();
        assert!(
            files.iter().any(|(name, _)| name == "index.html"),
            "SKYTRACE_WEB_DIR {} has no index.html: run `npm run build` at the repository root first",
            dir.display()
        );
    }
    let mut total = 0;
    let mut out = String::from("pub static ASSETS: &[Asset] = &[\n");
    for (name, path) in &files {
        let bytes = fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        total += bytes.len() as u64;
        writeln!(
            out,
            "    Asset {{ path: {name:?}, body: include_bytes!({:?}), etag: \"\\\"{:016x}\\\"\" }},",
            path.display().to_string(),
            fnv1a(&bytes)
        )
        .unwrap();
    }
    out.push_str("];\n");
    assert!(total <= MAX_TOTAL_BYTES, "the web build is {total} bytes, over the {MAX_TOTAL_BYTES} embedded at most");
    let dest = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("web_assets.rs");
    fs::write(dest, out).expect("write web_assets.rs");
}

fn walk(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display())) {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            walk(root, &path, files);
        } else {
            let rel = path.strip_prefix(root).expect("under the root");
            let name: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
            files.push((name.join("/"), path));
        }
    }
}

/// A file's entity tag: it changes whenever the bytes do, which is all a revalidation needs.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// Packs the routes table of VRS standing data, `data/vrs-routes.txt.gz`, into
/// `standing_routes.bin` for `src/standing.rs`, which says what the bytes are. Every step of
/// a route is kept, in the route's order, whether or not `data/airports.tsv` has its
/// airports. Without the file the table is empty, the build warns, and a test fails.
fn standing_routes() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source = match env::var_os("SKYTRACE_VRS_ROUTES").filter(|p| !p.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => manifest.join("data/vrs-routes.txt.gz"),
    };
    println!("cargo:rerun-if-env-changed=SKYTRACE_VRS_ROUTES");
    println!("cargo:rerun-if-changed={}", source.display());
    let text = std::process::Command::new("gzip").arg("-dc").arg(&source).output();
    let text = match text {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => {
            println!("cargo:warning=no standing routes: `gzip -dc {}` failed", source.display());
            String::new()
        }
    };
    let mut as_of = String::new();
    let mut dict: Vec<&str> = Vec::new();
    let mut dict_at: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
    // (airline, record), a record being the callsign's rest, then the two airports.
    let mut records: Vec<([u8; 3], u64)> = Vec::new();
    // The callsigns already read: a second line for one would run its steps into the first's.
    let mut read: std::collections::HashSet<([u8; 3], u64)> = std::collections::HashSet::new();
    let mut airline: Option<[u8; 3]> = None;
    for line in text.lines() {
        if let Some(stamp) = line.strip_prefix("#vrs ") {
            as_of = stamp.split(' ').nth(1).unwrap_or("").chars().take(10).collect();
        } else if let Some(code) = line.strip_prefix('=') {
            airline = <[u8; 3]>::try_from(code.as_bytes()).ok().filter(|c| c.iter().all(u8::is_ascii_uppercase));
        } else if let (Some(airline), Some((rest, stops))) = (airline, line.split_once(',')) {
            let Some(rest) = rest_code(rest) else { continue };
            // A stop listed twice in a row is one stop, and an ident that cannot be an airport's ends the route.
            let mut stops: Vec<&str> = stops.split('-').collect();
            stops.dedup();
            let good = stops.iter().take_while(|s| (1..=4).contains(&s.len()) && s.is_ascii()).count();
            if good < 2 || !read.insert((airline, rest)) {
                continue;
            }
            for step in stops[..good].windows(2) {
                let mut at = |ident| {
                    *dict_at.entry(ident).or_insert_with(|| {
                        dict.push(ident);
                        dict.len() as u64 - 1
                    })
                };
                let (from, to) = (at(step[0]), at(step[1]));
                records.push((airline, rest << 26 | from << 13 | to));
            }
        }
    }
    assert!(dict.len() <= 1 << 13, "{} airports in the standing routes, and a record has 13 bits for one", dict.len());
    // A stable sort by the callsign alone: the steps of a route stay in the order it lists them.
    records.sort_by_key(|(airline, record)| (*airline, record >> 26));
    let mut airlines: Vec<([u8; 3], u32)> = Vec::new();
    for (i, (code, _)) in records.iter().enumerate() {
        if airlines.last().is_none_or(|(last, _)| last != code) {
            airlines.push((*code, i as u32));
        }
    }
    let mut out: Vec<u8> = Vec::with_capacity(32 + dict.len() * 4 + airlines.len() * 8 + records.len() * 6);
    let mut date = [b' '; 10];
    date[..as_of.len().min(10)].copy_from_slice(&as_of.as_bytes()[..as_of.len().min(10)]);
    out.extend(date);
    for n in [dict.len(), airlines.len(), records.len()] {
        out.extend((n as u32).to_le_bytes());
    }
    for ident in &dict {
        let mut cell = [b' '; 4];
        cell[..ident.len().min(4)].copy_from_slice(&ident.as_bytes()[..ident.len().min(4)]);
        assert!(ident.len() <= 4, "{ident} is longer than the 4 bytes kept");
        out.extend(cell);
    }
    for (code, start) in &airlines {
        out.extend(code);
        out.push(0);
        out.extend(start.to_le_bytes());
    }
    for (_, record) in &records {
        out.extend(&record.to_le_bytes()[..6]);
    }
    let dest = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("standing_routes.bin");
    fs::write(dest, out).expect("write standing_routes.bin");
}

/// A callsign's part after the airline, 1 to 4 digits and letters starting with a digit, as
/// a number in base 37, with the number's leading zeros dropped as `search::Key::canon`
/// drops them. `src/standing.rs` has the same function and a test holds the two together.
fn rest_code(rest: &str) -> Option<u64> {
    let b = rest.as_bytes();
    if b.is_empty() || !b[0].is_ascii_digit() || !b.iter().all(|c| c.is_ascii_digit() || c.is_ascii_uppercase()) {
        return None;
    }
    let zeros = b.iter().take_while(|&&c| c == b'0').count();
    let keep = if b.get(zeros).is_some_and(u8::is_ascii_digit) { zeros } else { zeros - 1 };
    let b = &b[keep..];
    if b.len() > 4 {
        return None;
    }
    let digit = |c: u8| u64::from(if c.is_ascii_digit() { c - b'0' + 1 } else { c - b'A' + 11 });
    Some((0..4).fold(0, |code, i| code * 37 + b.get(i).map_or(0, |&c| digit(c))))
}

/// Packs `data/places.tsv`, the heliports and small airfields, into `places.bin` for
/// `src/places.rs`, which says what the bytes are. A line that does not parse fails the build.
fn places() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source = manifest.join("data/places.tsv");
    println!("cargo:rerun-if-changed={}", source.display());
    let text = fs::read_to_string(&source).unwrap_or_else(|e| panic!("{}: {e}", source.display()));
    // (latitude and longitude in 1e-4 degrees, ident, heliport or not, name)
    let mut rows: Vec<(i32, i32, &str, bool, &str)> = text
        .lines()
        .map(|line| {
            let cols: Vec<&str> = line.split('\t').collect();
            let bad = || panic!("{}: not a place: {line:?}", source.display());
            let [ident, kind, lat, lon, name] = cols[..] else { bad() };
            let degrees = |s: &str| (s.parse::<f64>().unwrap_or_else(|_| bad()) * 1e4).round() as i32;
            if ident.is_empty() || ident.len() > 8 || !ident.is_ascii() || !matches!(kind, "H" | "S") {
                bad()
            }
            (degrees(lat), degrees(lon), ident, kind == "H", name)
        })
        .collect();
    rows.sort_unstable();
    let mut by_ident: Vec<u32> = (0..rows.len() as u32).collect();
    by_ident.sort_unstable_by_key(|&i| rows[i as usize].2);
    assert!(by_ident.windows(2).all(|w| rows[w[0] as usize].2 != rows[w[1] as usize].2), "an ident is listed twice");
    let mut out: Vec<u8> = (rows.len() as u32).to_le_bytes().to_vec();
    let mut names = String::new();
    for (lat, lon, ident, heliport, name) in &rows {
        assert!(names.len() < 1 << 31, "the names take more than the 31 bits kept for where one starts");
        out.extend(lat.to_le_bytes());
        out.extend(lon.to_le_bytes());
        out.extend((names.len() as u32 | u32::from(*heliport) << 31).to_le_bytes());
        let mut cell = [0u8; 8];
        cell[..ident.len()].copy_from_slice(ident.as_bytes());
        out.extend(cell);
        names.push_str(name);
    }
    for i in by_ident {
        out.extend(i.to_le_bytes());
    }
    out.extend(names.as_bytes());
    let dest = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR")).join("places.bin");
    fs::write(dest, out).expect("write places.bin");
}
