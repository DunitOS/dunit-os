use dwm_settings::{to_toml, validate, Settings};
#[test]
fn sdk_theme_path_roundtrips_and_rejects_invalid_edits() {
    let settings = Settings::defaults();
    let next = dwm_settings::edit(&settings, "desktop.sdk_theme", "\"/persist/theme.dss\"").unwrap();
    assert_eq!(next.desktop.sdk_theme.as_str(), "/persist/theme.dss");
    assert!(dwm_settings::roundtrip_ok(&next));
    for path in ["relative.dss", "/tmp/../theme.dss", ""] {
        let value = format!("\"{path}\"");
        assert!(validate(&format!("[desktop]\nsdk_theme={value}")).is_err());
        assert!(dwm_settings::edit(&settings, "desktop.sdk_theme", &value).is_err());
    }
}
#[test]
fn serializer_and_shipped_presets_validate() {
    validate(&to_toml(&Settings::defaults())).unwrap();
    let root = std::path::Path::new(env!("DUNIT_ROOT"));
    validate(&std::fs::read_to_string(root.join("assets/dwm/default.toml")).unwrap()).unwrap();
    validate(&std::fs::read_to_string(root.join("assets/dwm/test.toml")).unwrap()).unwrap();
    for path in std::fs::read_dir(root.join("assets/dwm/themes")).unwrap() {
        let path = path.unwrap().path();
        // The reserved catalog is presentation metadata, not a DWM theme.
        // GUI Settings tests exercise its production parser and referenced themes.
        if path.file_name().is_some_and(|s| s == "catalog.toml") { continue; }
        if path.extension().is_some_and(|s| s == "toml") {
            validate(&std::fs::read_to_string(&path).unwrap())
                .unwrap_or_else(|e| panic!("{}: {:?}", path.display(), e));
        }
    }
}
#[test]
fn rejects_invalid_known_fields_unknowns_and_clamping() {
    for text in [
        "[theme]\ngarbage=42",
        "[theme]\nclose=\"broken\"",
        "[effects]\nblur=maybe",
        "[layout]\ndock_w=99999",
        "[workspaces]\ncount=0",
        "[meta]\nschema_version=999",
        "[theme]\nclose=\"#112233",
        "[unknown]\nx=1",
        "broken",
        "",
    ] {
        assert!(validate(text).is_err(), "{text}");
    }
    let e = validate("# comment\n[effects]\nblur = maybe").unwrap_err();
    assert_eq!(e.line, 3);
    assert_eq!(e.field, "effects.blur");
}
#[test]
fn registry_rejects_missing_ids_bad_arrays_and_duplicates() {
    for text in [
        "[application.a]\nname=\"A\"\n[dock]\nentries=[\"missing\"]",
        "[dock]\nentries=gui_calc",
        "[startup]\nself_test=maybe",
        "[application.a]\nexec=42",
        "[theme]\nclose=\"#112233\"\nclose=\"#445566\"",
        "[theme]\n[theme]\nclose=\"#112233\"",
    ] {
        assert!(validate(text).is_err(), "{text}");
    }
    validate("[application.a]\nname=\"A\"\n[dock]\nentries=[\"a\"]").unwrap();
    validate("[startup]\nentries=[]").unwrap();
}

#[test]
fn standalone_terminal_and_files_reject_atomically() {
    use dwm_settings::{TerminalCfg, FilesCfg};
    let mut terminal = TerminalCfg::baseline();
    let before = terminal;
    for text in ["[terminal]\nfg=\"#123456\"\nbg_alpha=300", "[terminal]\ntheme=\"missing\"", "[terminal]\nunknown=true"] {
        assert!(terminal.apply(text).is_err());
        assert!(terminal == before);
    }
    terminal.apply("[terminal]\ntheme=\"catppuccin_mocha\"\nbg_alpha=210").unwrap();
    assert_eq!(terminal.bg_alpha, 210);
    let mut files = FilesCfg::baseline();
    let before = files;
    assert!(files.apply("[files]\nbg=\"#123456\"\nbg_alpha=-1").is_err());
    assert!(files == before);
    let root = std::path::Path::new(env!("DUNIT_ROOT"));
    for path in ["assets/dwm/apps/gui_terminal.toml"] {
        terminal.apply(&std::fs::read_to_string(root.join(path)).unwrap()).unwrap();
    }
    for path in ["assets/dwm/apps/gui_files.toml", "assets/dwm/apps/test/gui_files.toml"] {
        files.apply(&std::fs::read_to_string(root.join(path)).unwrap()).unwrap();
    }
}

#[test]
fn shell_resolves_multiple_panels_and_application_groups() {
    use dwm_settings::shell::{resolve, Align, ComponentKind, Direction};
    let text = r##"
[application.editor]
name = "Editor"
[panels.bottom]
edge = "bottom"
align = "center"
children = ["group", "nested"]
[panels.top]
edge = "top"
children = ["clock"]
[components.group]
kind = "app_group"
entries = ["editor"]
presentation = "fan"
[components.nested]
kind = "container"
direction = "vertical"
children = ["button"]
[components.button]
kind = "button"
action = "launch:editor"
[components.clock]
kind = "clock"
format = "%H:%M:%S"
font_px = 18
color = "#AABBCC"
interval_ms = 100
[shell]
stylesheet = "/assets/dwm/shell.dss"
"##;
    validate(text).unwrap();
    // Resolve uses registry IDs, so registry order has no effect on groups.
    let mut apps = dwm_settings::Applications::baseline();
    apps.apps.push(dwm_settings::AppEntry { open_formats:Vec::new(), arguments:Vec::new(), kind: dwm_settings::AppKind::Gui, id: "editor".into(), name: "Editor".into(), exec: "editor".into(), icon: "editor".into(), label: "Edit".into() });
    let shell = resolve(text, &Settings::defaults(), &apps).unwrap();
    assert!(shell.explicit);
    assert_eq!(shell.panels.len(), 2);
    assert!(shell.panels[0].align == Align::Center);
    assert!(shell.component("group").unwrap().kind == ComponentKind::AppGroup);
    assert_eq!(shell.component("group").unwrap().entries, ["editor"]);
    assert!(shell.component("nested").unwrap().direction == Direction::Vertical);
    assert_eq!(shell.component("clock").unwrap().font_px, 18);
    assert_eq!(shell.stylesheet, "/assets/dwm/shell.dss");
}

#[test]
fn shell_rejects_broken_trees_and_out_of_range_configuration() {
    let cases = [
        "[panels.a]\nchildren=[\"missing\"]",
        "[panels.a]\nchildren=[\"clock\",\"clock\"]\n[components.clock]\nkind=\"clock\"",
        "[panels.a]\nchildren=[\"clock\"]\n[components.clock]\nkind=\"clock\"\nchildren=[\"nested\"]\n[components.nested]\nkind=\"spacer\"",
        "[panels.a]\nchildren=[]\n[components.a]\nkind=\"container\"\nchildren=[\"b\"]\n[components.b]\nkind=\"container\"\nchildren=[\"a\"]",
        "[panels.a]\nchildren=[\"a\"]\n[components.a]\nsize=32",
        "[panels.a]\nchildren=[\"a\"]\n[components.a]\nkind=\"clock\"\ninterval_ms=0",
        "[panels.a]\nedge=\"diagonal\"",
        "[panels.a]\nsize=0",
        "[panels.a]\nchildren=[\"a\"]\n[components.a]\nkind=\"app_group\"\nentries=[\"missing\"]",
        "[shell]\nstylesheet=\"relative.dss\"",
        "[scripts]\nevents=\"/assets/../bad.lua\"",
        "[scripts]\nmotion=\"/assets/../bad.lua\"",
        "[scripts]\nmotion=\"relative.lua\"",
    ];
    for text in cases { assert!(validate(text).is_err(), "{text}"); }
}

#[test]
fn legacy_shell_migration_preserves_placement_and_remains_implicit() {
    use dwm_settings::{shell::resolve, Edge};
    let mut settings = Settings::defaults();
    settings.panel.pos = Edge::Bottom;
    settings.tray.pos = Edge::Right;
    settings.layout.show_workspaces = false;
    let shell = resolve("", &settings, &dwm_settings::Applications::baseline()).unwrap();
    assert!(!shell.explicit);
    assert!(shell.panels[0].edge == Edge::Bottom);
    assert!(shell.panels[1].edge == Edge::Right);
    assert!(shell.component("legacy-workspaces").is_none());
    assert!(shell.component("legacy-title").unwrap().grow == 1);
}

#[test]
fn shell_resource_limits_and_depth_are_enforced() {
    let mut panels = String::new();
    for id in 0..=dwm_settings::shell::MAX_PANELS { panels.push_str(&format!("[panels.p{id}]\nsize=32\n")); }
    assert!(validate(&panels).is_err());
    let mut tree = "[panels.p]\nchildren=[\"c0\"]\n".to_string();
    for id in 0..=dwm_settings::shell::MAX_DEPTH {
        tree.push_str(&format!("[components.c{id}]\nkind=\"container\"\n"));
        if id < dwm_settings::shell::MAX_DEPTH { tree.push_str(&format!("children=[\"c{}\"]\n", id+1)); }
    }
    assert!(validate(&tree).is_err());
}

#[test]
fn policy_resolves_bindings_and_partial_rule_precedence() {
    use dwm_settings::policy::{resolve, Action};
    let text = r#"
[application.editor]
name="Editor"
[workspaces]
count=3
[bindings.edit]
scancode=18
modifiers="super+shift"
action="launch:editor"
[bindings.workspace]
scancode=3
modifiers="super"
action="workspace:2"
[rules.general]
app="*"
workspace=1
width=800
height=600
min_width=192
min_height=96
opacity=200
[rules.editor]
app="editor"
workspace=3
x=-10
floating=true
animation="genie"
[rules.editor-size]
app="editor"
width=1000
min_height=308
"#;
    validate(text).unwrap();
    let mut apps = dwm_settings::Applications::baseline();
    apps.workspaces = 3;
    apps.apps.push(dwm_settings::AppEntry { open_formats:Vec::new(), arguments:Vec::new(), kind: dwm_settings::AppKind::Gui, id: "editor".into(), name: "Editor".into(), exec: "editor".into(), icon: "editor".into(), label: "Edit".into() });
    let config = resolve(text, &apps).unwrap();
    assert_eq!(config.bindings[0].modifiers, 9);
    assert!(config.bindings[0].action == Action::Launch("editor".into()));
    assert!(config.bindings[1].action == Action::Workspace(1));
    let policy = config.for_app("editor");
    assert_eq!(policy.workspace, Some(2));
    assert_eq!(policy.width, Some(1000));
    assert_eq!(policy.height, Some(600));
    assert_eq!(policy.min_width, Some(192));
    assert_eq!(policy.min_height, Some(308));
    assert_eq!(policy.opacity, Some(200));
    assert_eq!(policy.x, Some(-10));
    assert_eq!(policy.floating, Some(true));
    assert_eq!(policy.animation.as_deref(), Some("genie"));
    assert_eq!(config.for_app("other").width, Some(800));
}

#[test]
fn policy_rejects_missing_fields_invalid_actions_and_duplicate_chords() {
    for text in [
        "[bindings.a]\nscancode=18",
        "[bindings.a]\nscancode=128\naction=\"launcher\"",
        "[bindings.a]\nscancode=18\nmodifiers=\"super+super\"\naction=\"launcher\"",
        "[bindings.a]\nscancode=18\naction=\"launch:missing\"",
        "[bindings.a]\nscancode=18\naction=\"workspace:2\"",
        "[bindings.a]\nscancode=18\naction=\"launcher\"\n[bindings.b]\nscancode=18\naction=\"close\"",
        "[rules.a]\napp=\"missing\"\nwidth=300",
        "[rules.a]\napp=\"*\"\nwidth=0",
        "[rules.a]\napp=\"*\"\nmin_width=0",
        "[rules.a]\napp=\"*\"\nmin_height=16385",
        "[rules.a]\napp=\"*\"\nopacity=256",
        "[rules.a]\napp=\"*\"\nworkspace=0",
        "[rules.a]\nwidth=300",
        "[rules.a]\napp=\"*\"\nanimation=\"broken\"",
        "[panels.p]\nchildren=[\"button\"]\n[components.button]\nkind=\"button\"\naction=\"shell:rm\"",
    ] { assert!(validate(text).is_err(), "{text}"); }
}

#[test]
fn widget_clock_style_and_dimensions_are_atomic() {
    use dwm_settings::{ClockStyle, WidgetCfg};
    let mut config = WidgetCfg::baseline();
    config.apply("[widget]\nstyle=\"analog\"\nsize=144\nfont_px=16\ninterval_ms=100").unwrap();
    assert!(config.style == ClockStyle::Analog);
    assert_eq!(config.size, 144);
    let before = config;
    for text in ["[widget]\nstyle=\"digital\"\nsize=0", "[widget]\ninterval_ms=0", "[widget]\nstyle=\"unknown\"", "[widget]\nfont_px=200"] {
        assert!(config.apply(text).is_err());
        assert!(config == before);
    }
    let root = std::path::Path::new(env!("DUNIT_ROOT"));
    config.apply(&std::fs::read_to_string(root.join("assets/dwm/widgets/clock.toml")).unwrap()).unwrap();
}

#[test]
fn complete_document_validation_resolves_schema_and_rejects_before_write() {
    let root = std::path::Path::new(env!("DUNIT_ROOT"));
    let source = std::fs::read_to_string(root.join("assets/dwm/default.toml")).unwrap();
    let config = dwm_settings::validate_document(&source).unwrap();
    assert!(config.valid);
    assert_eq!(config.settings.meta.schema_version, dwm_settings::SCHEMA_VERSION);
    assert!(!config.shell.panels.is_empty());
    // The installed catalog is absent. Other filesystem I/O panics, proving
    // invalid saves never reach a write or read the desktop configuration.
    assert!(dwm_settings::save_document("[panels.a]\nchildren=[\"missing\"]").is_err());
    assert!(dwm_settings::validate_document("[meta]\nschema_version=999").is_err());
    for source in ["", "[meta]\nschema_version=2", "[theme]\npanel=\"#112233\"", "[meta]\nschema_version=999"] {
        assert!(dwm_settings::save_document(source).is_err());
    }
    let error=dwm_settings::save_document("[meta]\nschema_version=999").unwrap_err();
    assert_eq!(error.field,"meta.schema_version");
}

#[test]
fn full_desktop_examples_resolve_real_component_trees() {
    let root=env!("DUNIT_ROOT");
    for name in ["assets/dwm/tests/frost-desktop.toml","tests/fixtures/dwm-engine-v2/assets/dwm/multi-panel-desktop.toml"] {
        let source=std::fs::read_to_string(format!("{root}/{name}")).unwrap();
        let config=dwm_settings::validate_document(&source).unwrap();
        assert!(config.valid && config.shell.explicit);
        assert!(!config.policy.bindings.is_empty());
        assert!(config.shell.components.iter().any(|c|c.kind==dwm_settings::shell::ComponentKind::AppGroup));
    }
}

#[test]
fn running_app_sources_deduplicate_and_preserve_pinned_order() {
    use dwm_settings::shell::AppsSource;
    assert_eq!(AppsSource::Pinned.resolve_entries(&[3,1,3],&[2,1]),[3,1]);
    assert_eq!(AppsSource::Running.resolve_entries(&[3,1],&[2,1,2]),[2,1]);
    assert_eq!(AppsSource::Both.resolve_entries(&[3,1],&[2,1,2]),[3,1,2]);
    assert!(AppsSource::Running.resolve_entries(&[3,1],&[]).is_empty());
    for text in [
        "[panels.p]\nchildren=[\"a\"]\n[components.a]\nkind=\"apps\"\nsource=\"broken\"",
        "[panels.p]\nchildren=[\"a\"]\n[components.a]\nkind=\"clock\"\nsource=\"running\"",
        "[panels.p]\nchildren=[\"a\"]\n[components.a]\nkind=\"launcher\"\nicon=\"relative.svg\"",
        "[panels.p]\nchildren=[\"a\"]\n[components.a]\nkind=\"launcher\"\nicon=\"/assets/../image.svg\"",
    ] {assert!(validate(text).is_err(),"{text}");}
    validate("[panels.p]\nchildren=[\"a\"]\n[components.a]\nkind=\"app_group\"\nicon=\"/assets/icons/aqua/mime_folder.svg\"").unwrap();
}

#[test]
fn lua_widget_data_targets_are_typed_bounded_and_transactional() {
    use dwm_settings::shell::resolve;
    let source="[panels.p]\nchildren=[\"indicator\",\"button\",\"clock\"]\n[components.indicator]\nkind=\"indicator\"\nlabel=\"Original\"\n[components.button]\nkind=\"button\"\naction=\"launcher\"\n[components.clock]\nkind=\"clock\"";
    validate(source).unwrap();
    let shell=resolve(source,&Settings::defaults(),&dwm_settings::Applications::baseline()).unwrap();
    let candidate=shell.with_widget_updates([(1,"Привет",Some(0xFFAABBCC)),(2,"Open",None)]).unwrap();
    assert_eq!(candidate.components[0].label,"Привет");
    assert_eq!(candidate.components[0].color,Some(0xFFAABBCC));
    assert_eq!(candidate.components[1].label,"Open");
    for updates in [vec![(1,"Changed",None),(3,"Wrong kind",None)],vec![(0,"Zero",None)],vec![(99,"Missing",None)],vec![(1,"bad\nline",None)]] {
        assert!(shell.with_widget_updates(updates).is_err());
        assert_eq!(shell.components[0].label,"Original");
    }
    let oversized="x".repeat(257);
    assert!(shell.with_widget_updates([(1,oversized.as_str(),None)]).is_err());
}

#[test]
fn cross_reference_errors_identify_the_original_field_line(){
    let source="[panels.main]\nchildren=[\"missing\"]\n";
    let error=dwm_settings::validate(source).unwrap_err();assert_eq!(error.line,2);assert!(error.field.contains("children"));
    assert!(dwm_settings::save_user_document("[meta]\nschema_version=2").is_err());
}


#[test]
fn command_menus_use_checked_desktop_actions() {
    use dwm_settings::shell::{resolve, ComponentKind};
    let text = "[panels.top]\nchildren=[\"window\"]\n[components.window]\nkind=\"commands\"\nlabel=\"Window\"\nitems=[\"Minimize|minimize\", \"Maximize|maximize\", \"Close|close\", \"First workspace|workspace:1\"]";
    validate(text).unwrap();
    let shell = resolve(text, &Settings::defaults(), &dwm_settings::Applications::baseline()).unwrap();
    let menu = shell.component("window").unwrap();
    assert!(menu.kind == ComponentKind::Commands);
    assert_eq!(menu.items.len(), 4);
    assert_eq!(menu.items[0].label, "Minimize");
    assert_eq!(menu.items[0].action, "minimize");
    for broken in [
        text.replace("Minimize|minimize", "Minimize|shell:rm"),
        text.replace("Minimize|minimize", "Minimize"),
        text.replace("Minimize|minimize", "|minimize"),
        text.replace("Minimize|minimize", "Settings|launch:not-installed"),
        text.replace("kind=\"commands\"", "kind=\"button\""),
        text.replace("items=[\"Minimize|minimize\", \"Maximize|maximize\", \"Close|close\", \"First workspace|workspace:1\"]", "items=[]"),
    ] {
        assert!(validate(&broken).is_err(), "accepted {}", broken);
    }
}

#[test]
fn lua_navigation_actions_are_typed_and_checked_against_workspace_count() {
    use dwm_settings::{Applications,policy::{action,Action,Direction}};
    let mut apps=Applications::baseline();
    apps.workspaces=3;
    assert!(matches!(action("focus:next",&apps),Ok(Action::FocusCycle(Direction::Next))));
    assert!(matches!(action("move-workspace:3",&apps),Ok(Action::MoveWorkspace(2))));
    assert!(matches!(action("workspace:prev",&apps),Ok(Action::WorkspaceCycle(Direction::Prev))));
    assert!(matches!(action("toggle-floating",&apps),Ok(Action::ToggleFloating)));
    for bad in ["move-workspace:0","move-workspace:4","workspace:0","layout:master","snap:left","focus:bad"]{
        assert!(action(bad,&apps).is_err(),"{bad}");
    }
}

#[test]
fn named_lua_is_a_physical_binding_not_a_desktop_command() {
    use dwm_settings::{Applications,policy::{self,Action}};
    let apps=Applications::baseline();
    let cfg=policy::resolve("[bindings.cycle-tools]\nscancode=68\nmodifiers=\"ctrl+shift\"\naction=\"lua\"",&apps).unwrap();
    assert_eq!(cfg.bindings[0].id,"cycle-tools");assert!(matches!(cfg.bindings[0].action,Action::LuaKey));
    assert!(policy::action("lua",&apps).is_err());assert!(policy::action("window:30:focus",&apps).is_err());
}

#[test]
fn bundled_compact_profiles_are_valid_and_start_without_widgets() {
    let root=env!("DUNIT_ROOT");
    let mut profiles=Vec::new();
    for name in ["default.toml", "night-desktop.toml", "light-desktop.toml"] {
        let source=std::fs::read_to_string(format!("{root}/assets/dwm/{name}")).unwrap();
        let config=dwm_settings::validate_document(&source).unwrap();
        assert!(config.valid);
        assert!(!config.settings.widgets.enabled);
        let path=config.settings.desktop.wallpaper.as_str();
        assert!(path.ends_with(".jpg") && std::path::Path::new(&format!("{root}{path}")).is_file());
        assert_eq!(config.settings.scripts.motion.as_str(), "/assets/dwm/scripts/motion/desktop.lua");
        assert!(!config.settings.scripts.enabled);
        let saved = dwm_settings::to_toml(&config.settings);
        assert!(config.settings.same_values(&dwm_settings::validate_document(&saved).unwrap().settings));
        profiles.push(config.settings);
    }
    assert!(profiles[0].same_values(&profiles[1]));
    assert_ne!(profiles[1].theme.panel,profiles[2].theme.panel);
}

#[test]
fn profile_widget_catalog_is_bounded_and_round_trips() {
    let base=dwm_settings::validate_document("[widgets]\nenabled=false\n").unwrap();
    assert_eq!(base.settings.widgets.directory.as_str(),dwm_settings::WIDGETS_DIR);
    let doc="[widgets]\ndirectory=\"/assets/dwm/profiles/iceland/widgets\"\nenabled=true\n";
    let config=dwm_settings::validate_document(doc).unwrap();
    assert_eq!(config.settings.widgets.directory.as_str(),"/assets/dwm/profiles/iceland/widgets");
    let canonical=dwm_settings::to_toml(&config.settings);
    let restored=dwm_settings::validate_document(&canonical).unwrap();
    assert!(config.settings.same_values(&restored.settings));
    for path in ["", "/", "relative", "/assets/../widgets", "/assets//widgets",
                 "/assets/./widgets", "/assets/widgets/"] {
        assert!(dwm_settings::validate_document(&format!("[widgets]\ndirectory=\"{path}\"\n")).is_err());
    }
    let long=format!("/{}","a".repeat(128));
    assert!(dwm_settings::validate_document(&format!("[widgets]\ndirectory=\"{long}\"\n")).is_err());
}

#[test]
fn bundled_iceland_profile_has_six_widgets_without_search() {
    use std::{fs,path::Path};
    let root=Path::new(env!("DUNIT_ROOT"));
    let source=fs::read_to_string(root.join("assets/dwm/iceland-desktop.toml")).unwrap();
    let config=dwm_settings::validate_document(&source).unwrap();
    assert!(config.settings.widgets.enabled);
    assert!(!config.settings.scripts.enabled);
    assert_eq!(config.settings.scripts.motion.as_str(), "/assets/dwm/scripts/motion/desktop.lua");
    let path=config.settings.widgets.directory.as_str();
    assert_eq!(path,"/assets/dwm/profiles/iceland/widgets");
    let mut names=fs::read_dir(root.join(path.trim_start_matches('/'))).unwrap()
        .map(|entry|entry.unwrap().file_name().into_string().unwrap()).collect::<Vec<_>>();
    names.sort();
    assert_eq!(names,["01-calendar.toml","02-world-clock.toml","03-reminders.toml",
        "04-system.toml","05-photo.toml","06-clock.toml"]);
    for name in names {
        let doc=fs::read_to_string(root.join(path.trim_start_matches('/')).join(&name)).unwrap();
        assert_eq!(dwm_settings::widget_tree::document_version(&doc).unwrap(),Some(2));
        assert!(dwm_settings::widget_tree::WidgetSpec::parse(name.trim_end_matches(".toml"),&doc,|_|false).is_ok(), "{name}");
    }
    assert!(root.join(config.settings.desktop.wallpaper.as_str().trim_start_matches('/')).is_file());
    assert!(root.join(config.settings.desktop.sdk_theme.as_str().trim_start_matches('/')).is_file());
}
