//! Bounded window geometry store, keyed by application ID.
use super::*;
use super::scalar_document::{push_int, push_bool};

/// Packaged session path and legacy fallback when no user session exists.
pub const SESSION_PATH: &str = "/system/share/dwm/session.toml";
pub const USER_SESSION_PATH: &str = "/persist/config/session.toml";
pub const MAX_SESSION: usize = 32;

/// One remembered window: its app id (join key) and last floating geometry plus
/// whether it was maximized. `Copy` so the compositor keeps a plain `Vec` mirror.
#[derive(Clone, Copy)]
pub struct WinGeom {
    pub id: ConfigStr,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub maximized: bool,
}

impl WinGeom {
    pub fn new(id: &str, x: i32, y: i32, w: i32, h: i32, maximized: bool) -> Self {
        let mut s = ConfigStr::new("");
        s.set(id);
        WinGeom {
            id: s,
            x,
            y,
            w,
            h,
            maximized,
        }
    }
}

/// Read the session store into a flat list of remembered windows. Never fails: a
/// missing/empty/garbage file yields an empty list (fresh session). Bounded by
/// `MAX_SESSION` so a malformed store cannot make the compositor allocate wildly.
pub fn load_session() -> Vec<WinGeom> {
    load_session_with(read_file_checked)
}

fn load_session_with(mut read: impl FnMut(&str) -> Result<String, isize>) -> Vec<WinGeom> {
    match read(USER_SESSION_PATH) {
        Ok(text) => decode(&text),
        Err(libdunit::ENOENT) => read(SESSION_PATH).map_or_else(|_| Vec::new(), |text| decode(&text)),
        // A present, unreadable/invalid user store is not an invitation to
        // restore stale geometry; preserve the existing empty-session policy.
        Err(_) => Vec::new(),
    }
}

fn decode(text: &str) -> Vec<WinGeom> {
    let mut out: Vec<WinGeom> = Vec::new();
    let mut cur_id = "";
    let mut cur = WinGeom::new("", 0, 0, 0, 0, false);
    let mut have = false;
    let flush = |out: &mut Vec<WinGeom>, id: &str, g: &WinGeom| {
        if id.is_empty() || id.len() > ConfigStr::CAP || g.w <= 0 || g.h <= 0 {
            return;
        }
        let mut e = *g;
        e.id.set(id);
        if let Some(previous) = out.iter_mut().find(|entry| entry.id == e.id) {
            *previous = e;
        } else if out.len() < MAX_SESSION {
            out.push(e);
        }
    };
    for raw in text.lines() {
        let line = strip_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if have {
                flush(&mut out, cur_id, &cur);
            }
            cur_id = "";
            cur = WinGeom::new("", 0, 0, 0, 0, false);
            have = false;
            // Table header `window.<id>`: the id after the first '.' is the join key.
            let hdr = name.trim();
            if let Some(rest) = hdr.strip_prefix("window.") {
                cur_id = rest.trim();
                have = true;
            }
            continue;
        }
        if !have {
            continue;
        }
        let Some(eq) = line.find('=') else { continue };
        let key = line[..eq].trim();
        let rhs = line[eq + 1..].trim();
        match key {
            "x" => {
                if let Ok(n) = rhs.parse::<i32>() {
                    cur.x = n;
                }
            }
            "y" => {
                if let Ok(n) = rhs.parse::<i32>() {
                    cur.y = n;
                }
            }
            "w" => {
                if let Ok(n) = rhs.parse::<i32>() {
                    cur.w = n;
                }
            }
            "h" => {
                if let Ok(n) = rhs.parse::<i32>() {
                    cur.h = n;
                }
            }
            "maximized" => {
                if let Some(b) = parse_bool(rhs) {
                    cur.maximized = b;
                }
            }
            _ => {}
        }
    }
    if have {
        flush(&mut out, cur_id, &cur);
    }
    out
}

/// Serialize the remembered-window list to `USER_SESSION_PATH` (legacy
/// `SESSION_PATH` only if /persist is absent). One `[window.<id>]`
/// table each; the newest entry per id wins (the caller upserts its mirror before
/// calling). Returns whether the write succeeded; never panics.
pub fn save_session(entries: &[WinGeom]) -> bool {
    config_store::save_session(&encode(entries)).is_ok()
}

fn encode(entries: &[WinGeom]) -> String {
    let mut text = String::new();
    text.push_str("# Dunit DWM session (window geometry).\n");
    for e in entries.iter().take(MAX_SESSION) {
        let id = e.id.as_str();
        if id.is_empty() {
            continue;
        }
        text.push_str("\n[window.");
        text.push_str(id);
        text.push_str("]\n");
        // Window positions are signed; the shared scalar serializer clamps
        // negative settings to zero and must not be used for coordinates.
        text.push_str(&alloc::format!("x = {}\ny = {}\n", e.x, e.y));
        push_int(&mut text, "w", e.w as i64);
        push_int(&mut text, "h", e.h as i64);
        push_bool(&mut text, "maximized", e.maximized);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn load_prefers_user_store_and_falls_back_only_when_absent() {
        let old = "[window.one]\nx=11\nw=640\nh=480\n";
        let user = "[window.one]\nx=-222\nw=640\nh=480\n";
        let loaded = load_session_with(|path| Ok(if path == USER_SESSION_PATH { user } else { old }.into()));
        assert_eq!(loaded[0].x, -222);
        let loaded = load_session_with(|path| if path == USER_SESSION_PATH { Err(libdunit::ENOENT) } else { Ok(old.into()) });
        assert_eq!(loaded[0].x, 11);
        for error in [libdunit::EACCES, libdunit::EIO, libdunit::EINVAL] {
            assert!(load_session_with(|path| { assert_eq!(path, USER_SESSION_PATH); Err(error) }).is_empty());
        }
        assert!(load_session_with(|path| { assert_eq!(path, USER_SESSION_PATH); Ok("garbage".into()) }).is_empty());
    }

    #[test]
    fn signed_geometry_round_trips_at_both_i32_bounds() {
        let entries = [WinGeom::new("left", -123, -7, 640, 480, false),
            WinGeom::new("edge", i32::MIN, i32::MAX, 1, 1, true)];
        let text = encode(&entries);
        assert!(text.contains("x = -123\ny = -7\n"));
        assert!(text.contains("x = -2147483648\ny = 2147483647\n"));
        let decoded = decode(&text);
        assert_eq!(decoded.len(), entries.len());
        for (got, want) in decoded.iter().zip(entries) {
            assert_eq!(got.id.as_str(), want.id.as_str());
            assert_eq!((got.x, got.y, got.w, got.h, got.maximized), (want.x, want.y, want.w, want.h, want.maximized));
        }
    }
    #[test]
    fn malformed_extent_never_wraps_and_latest_valid_entry_wins() {
        let text = "[window.one]\nx=9\ny=3\nw=640\nh=480\n[window.bad]\nw=4294967297\nh=99\n[window.one]\nx=2147483648\ny=-6\nw=320\nh=200\nmaximized=true\n";
        let got = decode(text);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].x, got[0].y, got[0].w, got[0].h, got[0].maximized), (0, -6, 320, 200, true));
        let mut bounded = String::new();
        for i in 0..MAX_SESSION+1 {
            bounded.push_str(&alloc::format!("[window.app{i}]\nw=2\nh=3\n"));
        }
        bounded.push_str("[window.app0]\nx=-1\nw=9\nh=10\n");
        let got = decode(&bounded);
        assert_eq!(got.len(), MAX_SESSION);
        assert_eq!((got[0].x, got[0].w, got[0].h), (-1, 9, 10));
    }
}
