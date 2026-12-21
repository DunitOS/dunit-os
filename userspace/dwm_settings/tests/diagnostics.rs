use dwm_settings::{validate, validate_document, Config};
#[test]
fn diagnostics_are_opt_in_and_resolved_from_the_validated_document() {
    assert!(!Config::defaults().diagnostics.performance);
    assert!(!Config::defaults().diagnostics.damage_trace);
    let base = "[application.test]\nname=\"Test\"\nexec=\"/app/test\"\n[workspaces]\ncount=1\n";
    assert!(!validate_document(base).unwrap().diagnostics.performance);
    for (text, expected) in [("true", true), ("false", false), ("1", true), ("0", false)] {
        let source = format!("{base}[diagnostics]\nperformance={text}\n");
        let config = validate_document(&source).unwrap();
        assert!(config.valid);
        assert_eq!(config.diagnostics.performance, expected);
        assert!(!config.diagnostics.damage_trace);
    }
    let config = validate_document(&format!("{base}[diagnostics]\ndamage_trace=true\n")).unwrap();
    assert!(config.diagnostics.damage_trace);
    assert!(!config.diagnostics.performance);
}
#[test]
fn malformed_or_duplicate_diagnostics_reject_the_whole_candidate() {
    for body in [
        "performance=maybe",
        "performance=\"true\"",
        "unknown=true",
        "performance=true\nperformance=false",
        "damage_trace=maybe",
        "damage_trace=true\ndamage_trace=false",
    ] {
        assert!(
            validate(&format!("[diagnostics]\n{body}")).is_err(),
            "{body}"
        );
    }
    assert!(validate("[diagnostics]\nperformance=true\n[diagnostics]\nperformance=false").is_err());
}

#[test]
fn scanout_scene_is_a_separate_default_off_opt_in() {
    assert!(!Config::defaults().diagnostics.scanout_scene);
    let base = "[application.test]\nname=\"Test\"\nexec=\"/app/test\"\n[workspaces]\ncount=1\n";
    assert!(!validate_document(&format!("{base}[diagnostics]\nperformance=true\n"))
        .unwrap().diagnostics.scanout_scene);
    let enabled = validate_document(&format!("{base}[diagnostics]\nscanout_scene=true\n"))
        .unwrap().diagnostics;
    assert!(enabled.scanout_scene);
    assert!(!enabled.performance);
    assert!(!enabled.damage_trace);
    assert!(validate_document(&format!("{base}[diagnostics]\nscanout_scene=maybe\n")).is_err());
}
