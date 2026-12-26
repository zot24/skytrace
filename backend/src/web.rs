//! The web app's files, embedded at build time by `build.rs`, and the rules that serve them
//! beside the API: which path gets which file, with which headers, and which paths never do.

/// One file of the web build.
#[derive(Debug, PartialEq)]
pub struct Asset {
    /// Relative to the site's root, with `/` between folders: `assets/index-abc.js`.
    pub path: &'static str,
    pub body: &'static [u8],
    /// The quoted entity tag, a hash of `body`.
    pub etag: &'static str,
}

include!(concat!(env!("OUT_DIR"), "/web_assets.rs"));

const INDEX: &str = "index.html";
/// Paths under these belong to the API. An unknown one gets the API's JSON `404`, never the page.
const API_ROOTS: [&str; 3] = ["v1", "v2", "health"];

/// True for a path the API owns, whether or not a route answers it.
pub fn is_api(path: &str) -> bool {
    let first = path.trim_start_matches('/').split('/').next().unwrap_or("");
    API_ROOTS.contains(&first)
}

/// What `GET path` gets from the site.
#[derive(Debug, PartialEq)]
pub enum Found<'a> {
    File(&'a Asset),
    /// A redirect to `/`.
    Home,
}

/// What to send for `GET path`, if anything.
///
/// `/` is the page. Any other path is a file only by its exact name. A path that names no file
/// is sent to `/` when the client asks for HTML and the last part has no extension, so a link
/// someone typed or shortened still opens the app. The page is never served under such a path:
/// it links its files relatively, so at `/flight/x` or `/about/` the browser would ask for
/// `/flight/assets/...` and the app would not start. A missing script or image stays a `404`,
/// so a stale page fails loudly instead of parsing HTML as JavaScript.
pub fn find<'a>(assets: &'a [Asset], path: &str, accept: Option<&str>) -> Option<Found<'a>> {
    if is_api(path) {
        return None;
    }
    let name = path.trim_start_matches('/');
    let get = |name: &str| assets.iter().find(|a| a.path == name).map(Found::File);
    if name.is_empty() {
        return get(INDEX);
    }
    if let Some(file) = get(name) {
        return Some(file);
    }
    let last = name.rsplit('/').next().unwrap_or("");
    let wants_html = accept.is_some_and(|a| a.to_ascii_lowercase().contains("text/html"));
    (wants_html && !last.contains('.') && get(INDEX).is_some()).then_some(Found::Home)
}

/// Vite puts a content hash in every name under `assets/`, so those never change and are kept
/// for a year. The page and the service worker name the current build, so they are checked on
/// every load. The rest, icons, manifest and airport list, keep their names across builds and
/// are checked hourly.
pub fn cache_control(path: &str) -> &'static str {
    if path.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else if path == INDEX || path == "sw.js" {
        "no-cache"
    } else {
        "public, max-age=3600"
    }
}

pub fn content_type(path: &str) -> &'static str {
    let ext = path.rsplit('/').next().and_then(|name| name.rsplit_once('.')).map_or("", |(_, ext)| ext);
    match ext.to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "webmanifest" => "application/manifest+json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// True when an `If-None-Match` header names `etag`, so the client's copy is current.
pub fn not_modified(if_none_match: Option<&str>, etag: &str) -> bool {
    if_none_match.is_some_and(|header| {
        header.split(',').map(|tag| tag.trim().trim_start_matches("W/")).any(|tag| tag == etag || tag == "*")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SITE: &[Asset] = &[
        Asset { path: "index.html", body: b"<!doctype html>", etag: "\"1\"" },
        Asset { path: "sw.js", body: b"//", etag: "\"2\"" },
        Asset { path: "airports.json", body: b"[]", etag: "\"3\"" },
        Asset { path: "assets/index-abc.js", body: b"1", etag: "\"4\"" },
    ];
    const HTML: Option<&str> = Some("text/html,application/xhtml+xml,*/*;q=0.8");

    /// The file's name, or `-> /` for the redirect.
    fn found(path: &str, accept: Option<&str>) -> Option<&'static str> {
        find(SITE, path, accept).map(|f| match f {
            Found::File(a) => a.path,
            Found::Home => "-> /",
        })
    }

    #[test]
    fn the_root_and_exact_names_are_files() {
        assert_eq!(found("/", None), Some("index.html"));
        assert_eq!(found("/index.html", None), Some("index.html"));
        assert_eq!(found("/sw.js", Some("*/*")), Some("sw.js"));
        assert_eq!(found("/assets/index-abc.js", None), Some("assets/index-abc.js"));
    }

    #[test]
    fn a_navigation_to_an_unknown_path_is_sent_to_the_root() {
        // Never the page itself: its relative links would resolve under the path.
        for path in ["/flight/4ca6fb", "/about/", "/about", "/index.html/x"] {
            assert_eq!(found(path, HTML), Some("-> /"), "{path}");
        }
    }

    #[test]
    fn a_missing_file_is_not_the_page() {
        // A script, an image or a fetch: the name has an extension, or HTML was not asked for.
        assert_eq!(found("/assets/index-old.js", HTML), None);
        assert_eq!(found("/favicon.ico", HTML), None);
        assert_eq!(found("/flight/4ca6fb", Some("application/json")), None);
        assert_eq!(found("/flight/4ca6fb", None), None);
        assert_eq!(found("/../Cargo.toml", None), None);
    }

    #[test]
    fn the_api_paths_never_get_the_page() {
        for path in ["/v1/x", "/v1", "/v2/nope", "/health", "/health/x", "/v1/aircraft/zz"] {
            assert!(is_api(path), "{path}");
            assert_eq!(found(path, HTML), None, "{path}");
        }
        for path in ["/", "/v10/x", "/assets/v1/x", "/healthy"] {
            assert!(!is_api(path), "{path}");
        }
    }

    #[test]
    fn nothing_is_served_without_a_web_build() {
        assert_eq!(find(&[], "/", HTML), None);
        assert_eq!(find(&[], "/anything", HTML), None);
    }

    #[test]
    fn hashed_files_are_immutable_and_the_page_is_revalidated() {
        assert_eq!(cache_control("assets/index-abc.js"), "public, max-age=31536000, immutable");
        assert_eq!(cache_control("index.html"), "no-cache");
        assert_eq!(cache_control("sw.js"), "no-cache");
        assert_eq!(cache_control("airports.json"), "public, max-age=3600");
        assert_eq!(cache_control("icon-192.png"), "public, max-age=3600");
    }

    #[test]
    fn content_types_by_extension() {
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(content_type("assets/maplibre-gl-worker-B.mjs"), "text/javascript; charset=utf-8");
        assert_eq!(content_type("assets/index-a.css"), "text/css; charset=utf-8");
        assert_eq!(content_type("manifest.webmanifest"), "application/manifest+json; charset=utf-8");
        assert_eq!(content_type("icon.svg"), "image/svg+xml");
        assert_eq!(content_type("icon-192.PNG"), "image/png");
        assert_eq!(content_type("LICENSE"), "application/octet-stream");
        assert_eq!(content_type("a.b/noext"), "application/octet-stream");
    }

    #[test]
    fn an_entity_tag_the_client_holds_is_not_sent_again() {
        assert!(not_modified(Some("\"4\""), "\"4\""));
        assert!(not_modified(Some("\"0\", W/\"4\""), "\"4\""));
        assert!(not_modified(Some("*"), "\"4\""));
        assert!(!not_modified(Some("\"5\""), "\"4\""));
        assert!(!not_modified(None, "\"4\""));
    }
}
