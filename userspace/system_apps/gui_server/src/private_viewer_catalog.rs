//! Match an ordinary Viewer catalog row without changing its launch semantics.
use alloc::string::String;
use dwm_settings::{AppEntry, AppKind};

const ID: &str = "gui_browser";
const EXEC: &str = "/app/gui_browser";

pub(super) fn matches(
    entry: &AppEntry,
    resolve: impl FnOnce(&str) -> Result<String, isize>,
) -> bool {
    // Live DWM's data-only table omits exec, so its parser uses the bare id.
    // Match that exact spelling and the explicit spelling, but require the
    // same VFS executable path that the ordinary launcher would actually pick.
    entry.id == ID
        && entry.kind == AppKind::Gui
        && entry.arguments.is_empty()
        && matches!(entry.exec.as_str(), ID | EXEC)
        && resolve(entry.exec.as_str()).is_ok_and(|path| path == EXEC)
}
