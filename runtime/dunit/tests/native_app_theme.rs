#![cfg(feature = "gui")]

use dunit::ui::{shell_palette, Theme};
use dwm_settings::{CalcCfg, DemoCfg, FilesCfg};

const DARK: &str = include_str!("../../../assets/dwm/sdk/dark.dss");
const LIGHT: &str = include_str!("../../../assets/dwm/sdk/light.dss");
const DEFAULTS: &str = include_str!("../../../assets/dwm/sdk/shell.dss");
const BASE: &str = include_str!("../../../assets/dwm/sdk/base.dss");
const FILES: &str = include_str!("../../../assets/dwm/apps/gui_files.toml");
const CALC: &str = include_str!("../../../assets/dwm/apps/gui_calc.toml");
const DEMO: &str = include_str!("../../../assets/dwm/apps/gui_demo.toml");

fn palette(profile: &str) -> dwm_settings::Theme {
    shell_palette(&Theme::parse_shell(profile, DEFAULTS, BASE, "").unwrap().tokens)
}

#[test]
fn shipped_application_documents_do_not_pin_the_dark_palette() {
    fn configs(profile: &str) -> (FilesCfg, CalcCfg, DemoCfg) {
        let p = palette(profile);
        let mut files = FilesCfg::from_theme(p);
        let mut calc = CalcCfg::from_theme(p);
        let mut demo = DemoCfg::from_theme(p);
        files.apply(FILES).unwrap();
        calc.apply(CALC).unwrap();
        demo.apply(DEMO).unwrap();
        assert_eq!(files.bg, p.menu);
        assert_eq!(calc.bg, p.menu);
        assert_eq!(demo.bg, p.menu);
        assert_eq!(files.label, p.panel_text);
        assert_eq!(calc.text, p.panel_text);
        assert_eq!(demo.text, p.panel_text);
        (files, calc, demo)
    }
    let (dark_files, dark_calc, dark_demo) = configs(DARK);
    let (light_files, light_calc, light_demo) = configs(LIGHT);
    assert_ne!(dark_files.bg, light_files.bg);
    assert_ne!(dark_calc.btn, light_calc.btn);
    assert_ne!(dark_demo.text, light_demo.text);
}

#[test]
fn explicit_app_values_survive_profile_changes_and_invalid_updates_are_atomic() {
    for profile in [DARK, LIGHT] {
        let p = palette(profile);
        let mut files = FilesCfg::from_theme(p);
        files.apply("[files]\nlabel=\"#c0ffee\"\nbg_alpha=172").unwrap();
        let before = files;
        assert!(files.apply("[files]\nlabel=\"#000000\"\nbg_alpha=256").is_err());
        assert_eq!(files.label, 0xffc0ffee);
        assert_eq!(files.bg_alpha, 172);
        assert_eq!(files.bg, p.menu);
        assert!(files == before);
    }
}
