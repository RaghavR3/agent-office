//! Screens: a page an agent builds for what it's working on (a decision, a dashboard, a draft)
//! and keeps up to date as it goes. Each agent has a folder of them under `screens/`, named
//! after the agent; each screen is a folder with an `index.html` and an optional `screen.json`.
//! The office shows them in a sandboxed frame on the `screen://` scheme, with no network.
//! Screens outlive the agent: when a new hire gets a name someone had before, that someone's
//! screens move to `_earlier/`, where the Screens view still shows them.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use tauri::http::{header, Response, StatusCode};

/// Tells an agent which folder its screens go in.
pub const ENV: &str = "AGENT_OFFICE_SCREENS";
/// Who an agent's folder belongs to: their name as shown, and their room when hired.
const OWNER: &str = ".agent.json";
const EARLIER: &str = "_earlier";

/// The office's stylesheet, script, font, guide and examples for screens, served at `/_office/`.
const KIT: &[(&str, &[u8])] = &[
    ("office.css", include_bytes!("../../public/_office/office.css")),
    ("office.js", include_bytes!("../../public/_office/office.js")),
    ("archivo.woff2", include_bytes!("../../public/_office/archivo.woff2")),
    ("README.md", include_bytes!("../../public/_office/README.md")),
    ("examples/decision/index.html", include_bytes!("../../public/_office/examples/decision/index.html")),
    ("examples/decision/screen.json", include_bytes!("../../public/_office/examples/decision/screen.json")),
    ("examples/release-notes/index.html", include_bytes!("../../public/_office/examples/release-notes/index.html")),
    ("examples/release-notes/screen.json", include_bytes!("../../public/_office/examples/release-notes/screen.json")),
    ("examples/dashboard/index.html", include_bytes!("../../public/_office/examples/dashboard/index.html")),
    ("examples/dashboard/screen.json", include_bytes!("../../public/_office/examples/dashboard/screen.json")),
    ("examples/before-after/index.html", include_bytes!("../../public/_office/examples/before-after/index.html")),
    ("examples/before-after/screen.json", include_bytes!("../../public/_office/examples/before-after/screen.json")),
    ("examples/questions/index.html", include_bytes!("../../public/_office/examples/questions/index.html")),
    ("examples/questions/screen.json", include_bytes!("../../public/_office/examples/questions/screen.json")),
];

/// A screen can run its own scripts and use the kit, but can't reach the network.
const CSP: &str = "default-src 'none'; script-src screen: 'unsafe-inline'; style-src screen: 'unsafe-inline'; \
    img-src screen: data: blob:; font-src screen: data:; media-src screen: data: blob:; connect-src 'none'; \
    frame-src 'none'; form-action 'none'; base-uri 'none'";

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Screen {
    /// `<agent folder>/<screen>`, under the screens folder.
    pub path: String,
    pub title: String,
    pub updated_at: i64,
    /// Who built it, as they were named.
    pub agent: String,
    /// The room they were in, when the office knows it.
    pub room: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Meta {
    title: String,
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Owner {
    name: String,
    room: String,
}

pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join("screens")
}

/// An agent's folder name: their office name in lower case, letters and digits only.
pub fn slug(name: &str) -> String {
    let s: String = name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    if s.is_empty() { "agent".into() } else { s }
}

/// The folder an agent's screens go in, made if it isn't there yet.
pub fn agent_dir(data_dir: &Path, name: &str) -> PathBuf {
    let d = root(data_dir).join(slug(name));
    let _ = std::fs::create_dir_all(&d);
    if !d.join(OWNER).exists() {
        write_owner(&d, name, "");
    }
    d
}

/// A new hire's folder. Screens left by whoever had the name before move to the earlier shelf
/// first, so they don't turn up on the newcomer's card.
pub fn hire_dir(data_dir: &Path, name: &str, room: &str) -> PathBuf {
    let d = root(data_dir).join(slug(name));
    if !in_folder(&root(data_dir), &slug(name)).is_empty() {
        let shelf = root(data_dir).join(EARLIER);
        let _ = std::fs::create_dir_all(&shelf);
        let _ = std::fs::rename(&d, shelf.join(format!("{}-{}", slug(name), crate::office::now_ms())));
    }
    let _ = std::fs::create_dir_all(&d);
    write_owner(&d, name, room);
    d
}

fn write_owner(dir: &Path, name: &str, room: &str) {
    if let Ok(s) = serde_json::to_string(&Owner { name: name.into(), room: room.into() }) {
        let _ = std::fs::write(dir.join(OWNER), s);
    }
}

/// Puts the kit where agents can read it.
pub fn write_kit(data_dir: &Path) -> std::io::Result<()> {
    let d = root(data_dir).join("_office");
    for (name, bytes) in KIT {
        let file = d.join(name);
        std::fs::create_dir_all(file.parent().unwrap_or(&d))?;
        std::fs::write(file, bytes)?;
    }
    Ok(())
}

/// An agent's screens, the most recently changed first.
pub fn list(data_dir: &Path, name: &str) -> Vec<Screen> {
    in_folder(&root(data_dir), &slug(name))
}

/// Screens whose agent isn't in the office any more: in folders no current agent has, and on
/// the earlier shelf. `current` is the current agents' names. Newest first.
pub fn earlier(data_dir: &Path, current: &[&str]) -> Vec<Screen> {
    let root = root(data_dir);
    let mine: Vec<String> = current.iter().map(|n| slug(n)).collect();
    let folders = |dir: &Path| -> Vec<String> {
        std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().to_str().map(String::from)).collect()
    };
    let mut out: Vec<Screen> = folders(&root)
        .into_iter()
        .filter(|f| !f.starts_with(['.', '_']) && !mine.contains(f))
        .chain(folders(&root.join(EARLIER)).into_iter().map(|f| format!("{EARLIER}/{f}")))
        .flat_map(|owner| in_folder(&root, &owner))
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    out
}

/// The screens in one agent folder (`wren`, or `_earlier/wren-…`), newest first.
fn in_folder(root: &Path, owner: &str) -> Vec<Screen> {
    let dir = root.join(owner);
    let Ok(entries) = std::fs::read_dir(&dir) else { return vec![] };
    let who: Owner = std::fs::read_to_string(dir.join(OWNER)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let agent = match who.name.trim() {
        "" => {
            let base = owner.rsplit('/').next().unwrap_or(owner);
            let mut c = base.split('-').next().unwrap_or(base).chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
        n => n.to_string(),
    };
    let mut out: Vec<Screen> = entries
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let folder = e.file_name().to_str()?.to_string();
            if folder.starts_with('.') || !dir.join("index.html").is_file() {
                return None;
            }
            let meta: Meta = std::fs::read_to_string(dir.join("screen.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            let title = match meta.title.trim() {
                "" => folder.replace(['-', '_'], " "),
                t => t.to_string(),
            };
            Some(Screen { path: format!("{owner}/{folder}"), title, updated_at: newest(&dir, 2), agent: agent.clone(), room: who.room.clone() })
        })
        .collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
    out
}

/// When anything in a folder last changed, in ms, looking `depth` levels down.
fn newest(dir: &Path, depth: u8) -> i64 {
    let mut latest = 0;
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(meta) = e.metadata() else { continue };
        let t = if meta.is_dir() && depth > 1 {
            newest(&e.path(), depth - 1)
        } else {
            meta.modified().ok().and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as i64)
        };
        latest = latest.max(t);
    }
    latest
}

/// Answers a `screen://` request with a file from the screens folder, and nothing outside it.
pub fn serve(data_dir: &Path, uri_path: &str) -> Response<Vec<u8>> {
    let Some(file) = resolve(&root(data_dir), uri_path) else { return not_found() };
    match std::fs::read(&file) {
        Ok(body) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, content_type(&file))
            .header("Content-Security-Policy", CSP)
            .header(header::CACHE_CONTROL, "no-store")
            // A sandboxed page has no origin, and fonts won't load across origins without this.
            .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
            .body(body)
            .unwrap_or_else(|_| not_found()),
        Err(_) => not_found(),
    }
}

pub fn not_found() -> Response<Vec<u8>> {
    let mut r = Response::new(b"Not found".to_vec());
    *r.status_mut() = StatusCode::NOT_FOUND;
    r
}

/// The file a request points at, if it's inside the screens folder. A folder means its
/// index.html. Hidden names and `..` are refused, and so is anything a link leads out of it.
fn resolve(root: &Path, uri_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(uri_path)?;
    let mut rel = PathBuf::new();
    for part in decoded.split('/').filter(|p| !p.is_empty()) {
        if part.starts_with('.') || part.contains('\\') {
            return None;
        }
        rel.push(part);
    }
    if rel.as_os_str().is_empty() {
        return None;
    }
    let full = root.join(rel);
    let full = if full.is_dir() { full.join("index.html") } else { full };
    let real = full.canonicalize().ok()?;
    real.starts_with(root.canonicalize().ok()?).then_some(real)
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn content_type(file: &Path) -> &'static str {
    match file.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("md" | "txt") => "text/plain; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let d = std::env::temp_dir().join(format!("office-screens-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root(&d)).unwrap();
        d
    }

    fn page(data: &Path, at: &str, html: &str) {
        let dir = root(data).join(at);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("index.html"), html).unwrap();
    }

    #[test]
    fn slugs_are_plain() {
        assert_eq!(slug("Wren"), "wren");
        assert_eq!(slug("Mary-Jo 2"), "maryjo2");
        assert_eq!(slug("✨"), "agent");
    }

    #[test]
    fn serves_a_screen_and_its_folder() {
        let d = scratch();
        page(&d, "wren/retry", "<p>hi</p>");
        let r = serve(&d, "/wren/retry/index.html");
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.body(), b"<p>hi</p>");
        assert!(r.headers()["content-security-policy"].to_str().unwrap().contains("connect-src 'none'"));
        assert_eq!(serve(&d, "/wren/retry").body(), b"<p>hi</p>");
        assert_eq!(serve(&d, "/wren/retry%2Findex.html").body(), b"<p>hi</p>");
    }

    #[test]
    fn refuses_anything_outside_the_screens_folder() {
        let d = scratch();
        page(&d, "wren/retry", "ok");
        std::fs::write(d.join("office.json"), "secret").unwrap();
        for p in ["/../office.json", "/wren/../../office.json", "/%2e%2e/office.json", "/.hidden", "/", "/wren/retry/..\\x", "/%zz"] {
            assert_eq!(serve(&d, p).status(), StatusCode::NOT_FOUND, "{p}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(d.join("office.json"), root(&d).join("wren/retry/leak.txt")).unwrap();
            assert_eq!(serve(&d, "/wren/retry/leak.txt").status(), StatusCode::NOT_FOUND);
        }
    }

    #[test]
    fn writes_the_kit_where_screens_can_load_it() {
        let d = scratch();
        write_kit(&d).unwrap();
        assert_eq!(serve(&d, "/_office/office.js").headers()["content-type"], "text/javascript; charset=utf-8");
        assert_eq!(serve(&d, "/_office/examples/decision").status(), StatusCode::OK);
        assert_ne!(slug("_office"), "_office", "no agent's folder can be the kit's");
    }

    #[test]
    fn a_new_hire_gets_an_empty_folder_and_the_old_screens_stay_findable() {
        let d = scratch();
        let first = hire_dir(&d, "Wren", "api");
        page(&d, "wren/retry", "old");
        assert_eq!(list(&d, "Wren")[0].agent, "Wren");
        assert_eq!(list(&d, "Wren")[0].room, "api");

        // Wren leaves; their screens are earlier work, not anyone's current screens.
        let gone = earlier(&d, &[]);
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].path, "wren/retry");

        // A new Wren is hired: the old screens move to the shelf.
        let second = hire_dir(&d, "Wren", "docs");
        assert_eq!(first, second);
        assert!(list(&d, "Wren").is_empty());
        let shelf = earlier(&d, &["Wren"]);
        assert_eq!(shelf.len(), 1);
        assert!(shelf[0].path.starts_with("_earlier/wren-") && shelf[0].path.ends_with("/retry"), "{}", shelf[0].path);
        assert_eq!((shelf[0].agent.as_str(), shelf[0].room.as_str()), ("Wren", "api"));
        assert_eq!(serve(&d, &format!("/{}/index.html", shelf[0].path)).body(), b"old");
    }

    #[test]
    fn a_folder_without_an_owner_is_named_from_its_folder() {
        let d = scratch();
        page(&d, "elio/screens-build", "x");
        assert_eq!(earlier(&d, &[])[0].agent, "Elio");
        assert!(earlier(&d, &["Elio"]).is_empty());
    }

    #[test]
    fn lists_an_agents_screens_newest_first() {
        let d = scratch();
        page(&d, "wren/old-one", "a");
        std::thread::sleep(std::time::Duration::from_millis(20));
        page(&d, "wren/retry-schedule", "b");
        std::fs::write(root(&d).join("wren/retry-schedule/screen.json"), r#"{"title":"How often should failed syncs retry?"}"#).unwrap();
        std::fs::create_dir_all(root(&d).join("wren/no-page")).unwrap();
        let s = list(&d, "Wren");
        assert_eq!(s.iter().map(|s| s.path.as_str()).collect::<Vec<_>>(), ["wren/retry-schedule", "wren/old-one"]);
        assert_eq!(s[0].title, "How often should failed syncs retry?");
        assert_eq!(s[1].title, "old one");
        assert!(list(&d, "Otto").is_empty());
    }
}
