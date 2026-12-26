use dwm_settings::{validate_document, Settings, to_toml};

#[test]
fn defaults_are_compatible_and_optional_radii_inherit() {
    let f=Settings::defaults().effects;
    assert!(!f.round_window_content);
    assert_eq!((f.menu_radius(),f.widget_radius()),(f.corner_radius,f.corner_radius));
    assert_eq!(f.glass_edge_alpha,0);
    let for_square=validate_document("[effects]\ncorner_radius=0\n").unwrap().settings;
    assert_eq!(for_square.effects.widget_radius(),0);
    assert!(!for_square.layout.menu_full_names);
    assert!(!for_square.quicksettings.tiles);
}
#[test]
fn separate_shapes_and_presentation_round_trip_and_reject_bad_input() {
    let config="[effects]\nround_window_content=true\ncorner_radius=16\nmenu_corner_radius=12\nwidget_corner_radius=0\nglass_edge_alpha=57\n[layout]\nmenu_full_names=true\n[quicksettings]\ntiles=true\n";
    let s=validate_document(config).unwrap().settings;
    assert!(s.effects.round_window_content && s.layout.menu_full_names && s.quicksettings.tiles);
    assert_eq!((s.effects.menu_radius(),s.effects.widget_radius(),s.effects.glass_edge_alpha),(12,0,57));
    let again=validate_document(&to_toml(&s)).unwrap().settings;
    assert_eq!(again.effects.menu_radius(),12);
    for bad in ["menu_corner_radius=65","widget_corner_radius=-2","round_window_content=42","glass_edge_alpha=400"] {
        assert!(validate_document(&format!("[effects]\n{bad}\n")).is_err());
    }
}
