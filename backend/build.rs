//! Embeds the built web app in the crate, so the Worker serves the site and the API from one
//! origin. `SKYTRACE_WEB_DIR` names the folder `vite build` wrote. Without it nothing is
//! embedded and the Worker serves the API alone, which is what `cargo test` and the lints build.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

/// The whole site is held in the Worker's memory, so a build that grew past this is refused.
const MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024;

fn main() {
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
