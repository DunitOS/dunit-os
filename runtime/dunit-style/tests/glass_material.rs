use dunit_style::{cascade::NodeStyle, parse, parse_with_tokens, shell::{GlassMaterial, GlassPreset, Visuals}, Cascade, Style, Value};

const SHELL: &str = include_str!("../../../assets/dwm/sdk/shell.dss");
fn base_shell(shell: &str) -> dunit_style::Stylesheet {
    let base = parse(include_str!("../../../assets/dwm/sdk/dark.dss")).unwrap();
    parse_with_tokens(shell, &base.tokens).unwrap()
}

#[test]
fn material_is_opt_in_even_for_previous_complete_profiles() {
    let stock = base_shell(SHELL);
    assert_eq!(Visuals::from_tokens(&stock.tokens).unwrap().glass_material(), GlassMaterial::default());
    let old: String = SHELL.lines().filter(|l| !l.starts_with("$shell-glass-"))
        .map(|l| format!("{l}\n")).collect();
    assert_eq!(Visuals::from_tokens(&base_shell(&old).tokens).unwrap().glass_material(),
        GlassMaterial::default());
}
#[test]
fn global_tokens_are_bounded_and_per_surface_state_overrides_inherit() {
    let stock = base_shell(SHELL);
    let layer = parse_with_tokens(
        "$shell-glass-refraction: 17; $shell-glass-edge-width: 18; $shell-glass-highlight: 122;",
        &stock.tokens).unwrap();
    let skin = Visuals::from_tokens(&layer.tokens).unwrap();
    let global = GlassMaterial { refraction:17, edge_width:18, highlight:122, preset:GlassPreset::Manual };
    assert_eq!(skin.glass_material(), global);
    let sheet = parse_with_tokens(
        "Panel.dock { glass-refraction: 22px; glass-edge-width: 9px; } Component#chip { glass-highlight: 55; } Component#chip:hover { glass-refraction: 0; }",
        &layer.tokens).unwrap();
    let mut cascade = Cascade::new(); cascade.push(sheet);
    let dock = cascade.resolve(&NodeStyle { element:"Panel", id:Some("dock"), classes:&["dock"], states:&[] });
    assert_eq!(skin.glass(&dock), GlassMaterial { refraction:22, edge_width:9, highlight:122, preset:GlassPreset::Manual });
    let chip = cascade.resolve(&NodeStyle { element:"Component", id:Some("chip"), classes:&[], states:&["hover"] });
    assert_eq!(skin.glass(&chip), GlassMaterial { refraction:0, edge_width:18, highlight:55, preset:GlassPreset::Manual });
    assert_eq!(skin.glass(&Style::default()), global);
    assert!(!GlassMaterial::from_style(&Style::default()).enabled());
    assert_eq!(GlassMaterial::from_style(&chip), GlassMaterial { refraction:0, edge_width:12, highlight:55, preset:GlassPreset::Manual });
    assert!(GlassMaterial::from_style(&chip).enabled());
    for declaration in [
        "$shell-glass-refraction: -1;", "$shell-glass-refraction: 25;",
        "$shell-glass-edge-width: 0;", "$shell-glass-edge-width: 37;",
        "$shell-glass-highlight: none;", "$shell-glass-highlight: 256;",
        "$shell-glass-highlight: 4.5;"
    ] {
        let layer=parse_with_tokens(declaration,&stock.tokens).unwrap();
        assert!(Visuals::from_tokens(&layer.tokens).is_err(),"{declaration}");
    }
}
#[test]
fn malformed_optics_declarations_fail_atomic_parser() {
    for decl in [
        "glass-refraction: -1", "glass-refraction: 25", "glass-refraction: 2.5",
        "glass-edge-width: 0", "glass-edge-width: 37",
        "glass-highlight: 256", "glass-highlight: #ffffaa", "glass-highlight: 2 4",
        "glass-refraction: 8ms", "glass-edge-width: none"
    ] {
        assert!(parse(&format!("Panel {{ {decl}; }}")).is_err(),"{decl}");
    }
    // Defensive fallback also covers programmatically constructed styles.
    let mut style = Style::default();
    style.set("glass-refraction",Value::Number(f32::NAN));
    assert_eq!(GlassMaterial::default().with_style(&style),GlassMaterial::default());
    assert!(parse("Panel { glass-refraction: 24; glass-edge-width: 36px; glass-highlight: 255; }").is_ok());
}


#[test]
fn one_line_material_and_overrides(){
    let sheet=parse("Widget { liquid-glass: regular; } Widget.clear { liquid-glass: clear; } Widget.off { liquid-glass: none; glass-refraction: 16; } Widget.tuned { glass-refraction: 8; }").unwrap();
    let mut cascade=Cascade::new();cascade.push(sheet);
    let resolve=|class| GlassMaterial::from_style(&cascade.resolve(&NodeStyle{element:"Widget",id:None,classes:&[class],states:&[]}));
    assert_eq!(resolve(""),GlassMaterial::preset(GlassPreset::Regular));
    assert_eq!(resolve("clear"),GlassMaterial::preset(GlassPreset::Clear));
    assert!(!resolve("off").enabled());
    assert_eq!(resolve("tuned").refraction,8);
    assert_eq!(resolve("tuned").preset,GlassPreset::Regular);
    assert_eq!(resolve("clear").blur_radius(17),2);
    for declaration in ["liquid-glass: banana","liquid-glass: 1","liquid-glass: regular clear"] {
        assert!(parse(&format!("Widget {{ {declaration}; }}")).is_err());
    }
}

#[test]
fn shell_global_preset_is_optional_and_validated(){
    let stock=base_shell(SHELL);
    let layer=parse_with_tokens("$shell-liquid-glass: regular;",&stock.tokens).unwrap();
    let skin=Visuals::from_tokens(&layer.tokens).unwrap();
    assert_eq!(skin.glass_material(),GlassMaterial::preset(GlassPreset::Regular));
    let layer=parse_with_tokens("$shell-liquid-glass: wrong;",&stock.tokens).unwrap();
    assert!(Visuals::from_tokens(&layer.tokens).is_err());
}
