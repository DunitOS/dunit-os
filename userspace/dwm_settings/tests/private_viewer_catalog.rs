//! Exercise the real packaged desktop document and the fixture's runtime classifier.
extern crate alloc;

#[path = "../../system_apps/gui_server/src/private_viewer_catalog.rs"]
mod private_viewer_catalog;

use dwm_settings::{validate_document, AppEntry, AppKind};

const STOCK: &str = include_str!("../../../assets/dwm/default.toml");
const EXEC: &str = "/app/gui_browser";

fn viewer(document: &str) -> AppEntry {
    let cfg = validate_document(document).expect("valid packaged desktop configuration");
    let mut rows = cfg.apps.launcher.into_iter().map(|index| &cfg.apps.apps[index]);
    let row = rows.find(|app| app.id == "gui_browser").expect("Browser launcher row");
    assert!(rows.all(|app| app.id != "gui_browser"));
    row.clone()
}

#[test]
fn real_live_browser_matches_the_ordinary_resolved_program() {
    let stock = viewer(STOCK);
    // Live packaging supplies the document, not installed-app metadata. The
    // old literal absolute match rejects this actual default row.
    assert_eq!(stock.exec, "gui_browser");
    assert!(private_viewer_catalog::matches(&stock, |input| {
        assert_eq!(input, "gui_browser");
        Ok(EXEC.into())
    }));
    let explicit = viewer(&STOCK.replace(
        "[application.gui_browser]",
        "[application.gui_browser]\nexec = \"/app/gui_browser\"",
    ));
    assert_eq!(explicit.exec, EXEC);
    assert!(private_viewer_catalog::matches(&explicit, |input| {
        assert_eq!(input, EXEC);
        Ok(EXEC.into())
    }));
}

#[test]
fn alternate_effective_origin_or_missing_program_does_not_match() {
    let stock = viewer(STOCK);
    assert!(!private_viewer_catalog::matches(&stock, |_| Ok("/system/bin/gui_browser".into())));
    assert!(!private_viewer_catalog::matches(&stock, |_| Err(-2)));
}

#[test]
fn noncanonical_rows_do_not_consult_the_resolver() {
    let stock = viewer(STOCK);
    let alternates = [
        AppEntry { exec: "./gui_browser".into(), ..stock.clone() },
        AppEntry { id: "gui_reader".into(), ..stock.clone() },
        AppEntry { kind: AppKind::Cli, ..stock.clone() },
        AppEntry { arguments: vec!["--other".into()], ..stock },
    ];
    for row in alternates {
        assert!(!private_viewer_catalog::matches(&row, |_| panic!("invalid catalog row reached resolver")));
    }
}
