//! Host tests exercise the production component tree, DSS and native SDK
//! renderer instead of replacing the settings UI with a mock.
use super::*;
use dunit::ui::{Application,Font,Renderer,Theme as SdkTheme,PointerEvent};
use alloc::vec;

const DOCUMENT:&str=include_str!("../../../../assets/dwm/default.toml");
const LIGHT:&str=include_str!("../../../../assets/dwm/light-desktop.toml");
const CATALOG:&str=include_str!("../../../../assets/dwm/themes/catalog.toml");
const ICELAND_PATH:&str="/assets/dwm/iceland-desktop.toml";
const ICELAND:&str=include_str!("../../../../assets/dwm/iceland-desktop.toml");
const THEMES:&[(&str,&str)]=&[
    ("Dunit-Frost.toml",include_str!("../../../../assets/dwm/themes/Dunit-Frost.toml")),
    ("green-tea.toml",include_str!("../../../../assets/dwm/themes/green-tea.toml")),
    ("macos-light.toml",include_str!("../../../../assets/dwm/themes/macos-light.toml")),
    ("mojave-dark.toml",include_str!("../../../../assets/dwm/themes/mojave-dark.toml")),
    ("nord.toml",include_str!("../../../../assets/dwm/themes/nord.toml")),
    ("symbolic-dark.toml",include_str!("../../../../assets/dwm/themes/symbolic-dark.toml")),
];
#[test]
fn shipped_catalog_references_valid_complete_profiles_and_overlays() {
    // This is the exact runtime catalog parser, not the DWM theme parser.
    let entries=theme_catalog::parse(CATALOG).unwrap();
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let baseline=dwm_settings::validate_document(DOCUMENT).unwrap().settings;
    assert!(!entries.is_empty());
    for entry in entries {
        let path=root.join(entry.path.trim_start_matches('/'));
        let source=std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("catalog target {}: {e}",path.display()));
        if entry.complete {
            dwm_settings::validate_document(&source)
                .unwrap_or_else(|e| panic!("catalog complete {}: {e:?}",entry.path));
        } else {
            dwm_settings::apply_overlay(&baseline,&source)
                .unwrap_or_else(|e| panic!("catalog overlay {}: {e:?}",entry.path));
        }
    }
}
fn palette()->Vec<u32>{
    include_str!("../../../../assets/dwm/palettes/default.toml").split('"').filter_map(|s|{
        let hex=s.strip_prefix('#')?;
        let n=u32::from_str_radix(hex,16).ok()?;
        Some(if hex.len()==6{n|0xff000000}else{n})
    }).collect()
}
fn fixture(document:&str)->App{
    let config=dwm_settings::validate_document(document).unwrap();
    let s=config.settings;
    let mut palette=palette();
    for i in 0..NCOLORS{
        let color=color_get(&s.theme,i);
        if !palette.contains(&color){palette.push(color);}
    }
    let color_idx=core::array::from_fn(|i|palette.iter().position(|&p|p==color_get(&s.theme,i)).unwrap());
    let mut themes:Vec<String>=THEMES.iter().map(|(name,_)|alloc::format!("/assets/dwm/themes/{name}")).collect();
    let catalog=theme_catalog::parse(CATALOG).unwrap();
    let mut featured_themes=Vec::new();
    for entry in &catalog {
        let i=if let Some(i)=themes.iter().position(|p|p==&entry.path){i}else{themes.push(entry.path.clone());themes.len()-1};
        if entry.featured {featured_themes.push(i);}
    }
    let theme_labels=themes.iter().map(|p|catalog.iter().find(|e|&e.path==p).map(|e|e.name.clone()).unwrap_or_else(||theme_catalog::fallback_name(p))).collect();
    let full_sources=[("/assets/dwm/light-desktop.toml",LIGHT),("/assets/dwm/default.toml",DOCUMENT),(ICELAND_PATH,ICELAND)];
    type Cache=(Vec<Option<settings_view::ThemePreview>>,Vec<Option<settings_art::Art>>);
    static CACHE:std::sync::OnceLock<std::sync::Mutex<std::collections::BTreeMap<String,Cache>>>=std::sync::OnceLock::new();
    let mut cache=CACHE.get_or_init(||std::sync::Mutex::new(std::collections::BTreeMap::new())).lock().unwrap();
    let (previews,icons)=cache.entry(document.into()).or_insert_with(||{
        let previews=themes.iter().map(|p|{
            let candidate=if let Some((_,source))=full_sources.iter().find(|(path,_)|p==path){
                dwm_settings::validate_document(source).ok().map(|cfg|cfg.settings)
            }else{
                THEMES.iter().find(|(name,_)|p.rsplit('/').next()==Some(name)).and_then(|(_,src)|dwm_settings::apply_overlay(&s,src).ok())
            };
            candidate.map(|candidate|settings_view::ThemePreview::new(&candidate,None))
        }).collect();
        (previews,settings_art::sidebar_icons(&s))
    }).clone();
    let full=themes.iter().map(|p|full_sources.iter().any(|(path,_)|p==path)).collect();
    let full_active=themes.iter().map(|p|full_sources.iter().any(|(path,src)|p==path&&*src==document)).collect();
    let active_profile=full_sources.iter().find(|(_,src)|*src==document).map(|(p,_)|String::from(*p)).unwrap_or_default();
    App{s,palette,color_idx,res_idx:0,page:0,advanced_colors:false,icons,search:String::new(),
        status:"Changes apply to the active desktop profile.",document_error:String::new(),error:false,
        scripts_directory:"/assets/dwm/scripts".into(),
        script_layouts:vec!["/assets/dwm/scripts/columns.lua".into(),"/assets/dwm/scripts/frost.lua".into(),"/assets/dwm/scripts/monocle.lua".into()],
        scripts_listing_status:"Folder and runner can be changed in terminal setup.",
        themes,theme_labels,featured_themes,theme_previews:previews,theme_full_desktop:full,theme_full_active:full_active,active_profile,style_colors:Vec::new(),
        themes_listing_status:"Choose a theme to validate, save and apply it.",
        editor:Some(Editor::new(document.into())),editor_page:0,
        profiles:vec!["/assets/dwm/default.toml".into(),ICELAND_PATH.into(),"/assets/dwm/light-desktop.toml".into(),"/assets/dwm/night-desktop.toml".into()],
        profile_path:"/assets/dwm/light-desktop.toml".into(),reload:false,pending:None}
}
fn renderer(app:&mut App,document:&str)->Renderer{
    let cfg=dwm_settings::validate_document(document).unwrap();
    let profile=match cfg.settings.desktop.sdk_theme.as_str(){
        "/assets/dwm/sdk/iris/light.dss"=>include_str!("../../../../assets/dwm/sdk/iris/light.dss"),
        "/assets/dwm/sdk/iris/dark.dss"=>include_str!("../../../../assets/dwm/sdk/iris/dark.dss"),
        "/assets/dwm/sdk/light.dss"=>include_str!("../../../../assets/dwm/sdk/light.dss"),
        "/assets/dwm/sdk/iceland-dark.dss"=>include_str!("../../../../assets/dwm/sdk/iceland-dark.dss"),
        _=>include_str!("../../../../assets/dwm/sdk/dark.dss"),
    };
    let profile=dwm_settings::appearance::profile(profile,&cfg);
    let overlay=settings_view::prepare_style(app);
    let theme=SdkTheme::parse_shell(&profile,include_str!("../../../../assets/dwm/sdk/shell.dss"),
        include_str!("../../../../assets/dwm/sdk/base.dss"),&overlay).expect("production app style parses with the shared SDK token contract");
    let font=Font::parse(include_bytes!("../../../../assets/fonts/DejaVuSans.ttf").to_vec()).unwrap();
    Renderer::new(font,theme.cascade,theme.background)
}
fn has(view:&View<Message>,key:&str)->bool{
    view.key()==key||view.children().iter().any(|child|has(child,key))
}
#[test]
fn actual_13_pages_validate_and_render_with_original_semantic_ids(){
    for page in 0..PAGES.len(){
        let mut model=fixture(DOCUMENT);model.page=page;
        let mut r=renderer(&mut model,DOCUMENT);
        let app=Application::new(model).unwrap_or_else(|e|panic!("page {page}: {e:?}"));
        let key=alloc::format!("content{page}");assert!(has(app.view(),&key));
        for n in 0..PAGES.len(){assert!(has(app.view(),&alloc::format!("page{n}")));}
        r.render_application(&app,W,H).unwrap_or_else(|e|panic!("page {page}: {e:?}"));
        assert_eq!(r.pixels().len(),W as usize*H as usize);
        assert!(r.widget_rect("sidebar").is_some());
        assert!(r.widget_rect("heading").is_some());
    }
}
#[test]
fn search_filters_real_pages_and_not_unimplemented_services(){
    let mut a=fixture(DOCUMENT);
    a.update(Message::Search("blur".into()));
    let view=a.view();assert!(has(&view,"page0"));assert!(has(&view,"page1"));assert!(!has(&view,"page12"));
    a.update(Message::Search("resolution".into()));let view=a.view();assert!(has(&view,"page3"));assert!(!has(&view,"page4"));
    a.update(Message::Search("Bluetooth".into()));let view=a.view();assert!(has(&view,"no-search-results"));assert!(!has(&view,"page3"));
    a.update(Message::Search(String::new()));assert!(has(&a.view(),"page12"));
}
#[test]
fn changes_use_existing_model_and_sparse_config_patch(){
    // Exercise a real schema-2 profile with components, not the schema-1
    // default which intentionally has no explicit [components.*] tables.
    let source=include_str!("../../../../tests/fixtures/dwm-engine-v2/assets/dwm/multi-panel-desktop.toml");
    let mut a=fixture(source);
    let before=a.s;
    a.apply(Action::ColorChoose(8,0));assert_eq!(a.s.theme.launcher,a.palette[0]);
    a.apply(Action::IntSet(0,44));assert_eq!(a.s.layout.panel_h,44);
    a.apply(Action::Toggle(0));assert_ne!(a.s.effects.blur,before.effects.blur);
    a.apply(Action::ResSelect(3));assert_eq!((a.s.display.width,a.s.display.height),(1600,900));
    a.apply(Action::ScriptSelect(2));assert_eq!(a.s.scripts.layout.as_str(),"/assets/dwm/scripts/monocle.lua");
    a.apply(Action::ScriptTimeoutSet(1234));assert_eq!(a.s.scripts.timeout_ms,1234);
    let patch=dwm_settings::scalar_changes(&before,&a.s).unwrap();
    let after=dwm_settings::apply_scalar_overlay(source,&patch).unwrap();
    let cfg=dwm_settings::validate_document(&after).unwrap();assert!(cfg.valid);
    assert_eq!(cfg.settings.layout.panel_h,44);assert_eq!(cfg.settings.display.width,1600);
    assert!(after.contains("[application.gui_files]"));assert!(after.contains("[components."));
}
#[test]
fn native_pointer_hit_activates_entire_sidebar_and_theme_tile(){
    let mut a=fixture(DOCUMENT);let mut r=renderer(&mut a,DOCUMENT);
    let mut app=Application::new(a).unwrap();r.render_application(&app,W,H).unwrap();
    let rect=r.widget_rect("page3").unwrap();
    let target=r.hit_key(rect.x+rect.w/2.,rect.y+rect.h/2.).unwrap().to_string();
    assert_eq!(target,"page3");
    app.pointer(PointerEvent::Down,Some(&target)).unwrap();
    app.pointer(PointerEvent::Up,Some(&target)).unwrap();
    assert!(matches!(app.component().pending,Some(Action::SelectPage(3))));
    let light=app.component().featured_themes[0];
    let tile=alloc::format!("overlay{light}");
    let rect=r.widget_rect(&tile).unwrap();
    let target=r.hit_key(rect.x+rect.w/2.,rect.y+20.).unwrap().to_string();
    assert_eq!(target,tile);
    app.pointer(PointerEvent::Down,Some(&target)).unwrap();
    app.pointer(PointerEvent::Up,Some(&target)).unwrap();
    assert!(matches!(app.component().pending,Some(Action::ImportTheme(i)) if i==light));
    assert!(matches!(app.component().theme_import_action(Action::ImportTheme(light)),Action::ImportDesktop(i) if i==light));
}
#[test]
fn actual_theme_card_palette_and_light_theme_are_not_mocked(){
    let mut a=fixture(DOCUMENT);
    assert_eq!(a.theme_previews[2].as_ref().unwrap().candidate.theme.menu,0xfff4f1fb);
    assert_eq!(a.theme_previews[3].as_ref().unwrap().candidate.theme.menu,0xff252234);
    let mut r=renderer(&mut a,DOCUMENT);let app=Application::new(a).unwrap();r.render_application(&app,W,H).unwrap();
    let dark=r.pixels().to_vec();
    let patch=dwm_settings::normalize_overlay(&fixture(DOCUMENT).s,THEMES[2].1).unwrap();
    let doc=dwm_settings::apply_scalar_overlay(DOCUMENT,&patch).unwrap();
    let mut light=fixture(&doc);assert_eq!(light.s.desktop.sdk_theme.as_str(),"/assets/dwm/sdk/iris/light.dss");
    let mut render=renderer(&mut light,&doc);render.render_application(&Application::new(light).unwrap(),W,H).unwrap();
    assert_ne!(dark,render.pixels());
    assert!(app.component().icons.iter().all(Option::is_some));
    assert!(fixture(&doc).icons.iter().all(Option::is_some));
    assert!(fixture(DOCUMENT).theme_previews[2].as_ref().unwrap().artwork.is_some());
}
#[test]
fn export_host_review_frames(){
    let Ok(out)=std::env::var("DUNIT_SETTINGS_REVIEW")else{return;};
    let out=std::path::Path::new(&out);std::fs::create_dir_all(out).unwrap();
    let source=fixture(DOCUMENT);
    let light_patch=dwm_settings::normalize_overlay(&source.s,THEMES[2].1).unwrap();
    let light_doc=dwm_settings::apply_scalar_overlay(DOCUMENT,&light_patch).unwrap();
    for(name,page,doc,query)in[
        ("appearance-iceland",0,ICELAND,""),("appearance-dark",0,DOCUMENT,""),("appearance-light",0,light_doc.as_str(),""),
        ("effects-dark",1,DOCUMENT,""),("displays-dark",3,DOCUMENT,""),
        ("themes-dark",5,DOCUMENT,""),("source-dark",6,DOCUMENT,""),
        ("search-dark",0,DOCUMENT,"resolution"),("advanced-dark",0,DOCUMENT,""),
    ]{
        let mut model=fixture(doc);model.page=page;model.search=query.into();model.advanced_colors=name=="advanced-dark";
        let mut renderer=renderer(&mut model,doc);
        let app=Application::new(model).unwrap();renderer.render_application(&app,W,H).unwrap();
        let mut rgba=Vec::with_capacity(W as usize*H as usize*4);
        for &p in renderer.pixels(){rgba.extend_from_slice(&[(p>>16)as u8,(p>>8)as u8,p as u8,(p>>24)as u8]);}
        std::fs::write(out.join(format!("{name}.rgba")),rgba).unwrap();
        for key in ["page0","page1","page3","page5","page6","search","overlay2","overlay3","advanced-colors","back-appearance","quick-effect0","effect0","geometryslider3","resprev","resolutionvalue","layoutvalue","colorvalue0"]{
            if let Some(rect)=renderer.widget_rect(key){std::println!("{name} {key} {rect:?}");}
        }
    }
}

#[test]
fn compact_profile_transfer_geometry() {
    let mut model=fixture(DOCUMENT);model.page=12;model.profile_path="0".into();
    let mut render=renderer(&mut model,DOCUMENT);
    let app=Application::new(model).unwrap();
    render.render_application(&app,500,600).unwrap();
    // The production matrix resizes both windows to 500x600. Ensure its
    // real pointer gestures target visible controls, not adjacent pages.
    assert_eq!(render.hit_key(60.,501.),Some("page12"));
    assert_eq!(render.hit_key(280.,100.),Some("profilepath"));
    assert_eq!(render.hit_key(269.,100.),Some("profilepath"));
    assert_eq!(render.input_index_at("profilepath",269.,100.),Some(0));
}


#[test]
fn glass_controls_render_and_save_as_validated_scalar_changes(){
    let mut model=fixture(DOCUMENT);model.page=1;
    let old=model.s;
    model.apply(Action::Toggle(3));
    model.apply(Action::IntSet(6,14));model.apply(Action::IntSet(7,18));
    model.apply(Action::IntSet(8,84));
    let patch=dwm_settings::scalar_changes(&old,&model.s).unwrap();
    let doc=dwm_settings::apply_scalar_overlay(DOCUMENT,&patch).unwrap();
    let actual=dwm_settings::validate_document(&doc).unwrap().settings;
    assert!(actual.effects.round_window_content);
    assert_eq!(actual.effects.menu_corner_radius,14);
    assert_eq!(actual.effects.widget_corner_radius,18);
    assert_eq!(actual.effects.glass_edge_alpha,84);
    let mut render=renderer(&mut model,DOCUMENT);
    let app=Application::new(model).unwrap();
    for key in ["effect0","effect1","effect2","effect3","geometryslider3","geometryslider6","geometryslider7","geometryslider8"] {
        assert!(has(app.view(),key),"missing {}",key);
    }
    render.render_application(&app,W,H).unwrap();
    assert!(has(app.view(),"content1"));
}

fn find<'a>(view:&'a View<Message>,key:&str)->Option<&'a View<Message>> {
    if view.key()==key { return Some(view); }
    view.children().iter().find_map(|child|find(child,key))
}
#[test]
fn theme_selection_rejects_same_colors_with_different_wallpaper_and_geometry() {
    let patch=dwm_settings::normalize_overlay(&fixture(DOCUMENT).s,THEMES[2].1).unwrap();
    let selected=dwm_settings::apply_scalar_overlay(DOCUMENT,&patch).unwrap();
    let mut a=fixture(&selected);a.page=5;
    assert!(find(&a.view(),"overlay2").unwrap().classes().iter().any(|c|c=="preview-picked"));

    for change in [
        r#"[desktop]
wallpaper = "/assets/wallpapers/wallpaper.bmp"
"#,
        "[layout]\npanel_h = 40\n",
        "[effects]\ncorner_radius = 18\n",
    ] {
        let changed=dwm_settings::apply_scalar_overlay(&selected,change).unwrap();
        let mut b=fixture(&changed);b.page=5;
        assert!(b.s.theme==a.s.theme && b.s.desktop.sdk_theme==a.s.desktop.sdk_theme);
        assert!(!find(&b.view(),"overlay2").unwrap().classes().iter().any(|c|c=="preview-picked"),
                "theme card incorrectly selected after {change}");
    }
}

#[test]
fn theme_preview_inherits_latest_unassigned_panel_position() {
    // The light overlay owns selected values but does not choose panel.pos.
    // Regeneration must pick up the actual edited base, not stale card art.
    let patch=dwm_settings::normalize_overlay(&fixture(DOCUMENT).s,THEMES[2].1).unwrap();
    let selected=dwm_settings::apply_scalar_overlay(DOCUMENT,&patch).unwrap();
    let first=fixture(&selected);
    let next_source=dwm_settings::apply_scalar_overlay(&selected,"[panel]\npos = \"left\"\n").unwrap();
    let next=fixture(&next_source);
    let old=first.theme_previews[2].as_ref().unwrap();
    let new=next.theme_previews[2].as_ref().unwrap();
    assert!(old.matches_current(&first.s) && new.matches_current(&next.s));
    assert_ne!(old.artwork.as_ref().unwrap().rgba(),new.artwork.as_ref().unwrap().rgba());
}

#[test]
fn unchanged_resolved_theme_reuses_actual_art_but_changed_inputs_repaint() {
    use alloc::sync::Arc;
    let base=fixture(DOCUMENT).s;
    let candidate=dwm_settings::apply_overlay(&base,THEMES[2].1).unwrap();
    let first=settings_view::ThemePreview::new(&candidate,None);
    // Changing an explicitly assigned field does not change the candidate.
    // Updating selection must not re-decode the candidate wallpaper/icons.
    let mut active=candidate;active.effects.blur=!candidate.effects.blur;
    let same=dwm_settings::apply_overlay(&active,THEMES[2].1).unwrap();
    let second=settings_view::ThemePreview::new(&same,Some(&first));
    assert!(Arc::ptr_eq(first.artwork.as_ref().unwrap(),second.artwork.as_ref().unwrap()));
    assert!(!second.matches_current(&active));
    assert!(second.matches_current(&candidate));

    // An inherited panel position changes the real candidate and pixels.
    active.panel.pos=dwm_settings::Edge::Left;
    let changed=dwm_settings::apply_overlay(&active,THEMES[2].1).unwrap();
    let third=settings_view::ThemePreview::new(&changed,Some(&second));
    assert!(!Arc::ptr_eq(second.artwork.as_ref().unwrap(),third.artwork.as_ref().unwrap()));
    assert_ne!(second.artwork.as_ref().unwrap().rgba(),third.artwork.as_ref().unwrap().rgba());

    // Manual refresh bypasses cache even when paths/values are unchanged.
    let fresh=settings_view::ThemePreview::new(&changed,None);
    assert!(!Arc::ptr_eq(third.artwork.as_ref().unwrap(),fresh.artwork.as_ref().unwrap()));
    assert_eq!(third.artwork.as_ref().unwrap().rgba(),fresh.artwork.as_ref().unwrap().rgba());
}

#[test]
fn iceland_is_a_selectable_complete_profile_not_an_overlay(){
    let mut model=fixture(DOCUMENT);
    let i=model.themes.iter().position(|path|path==ICELAND_PATH).unwrap();
    let nord=model.themes.iter().position(|path|path.ends_with("/nord.toml")).unwrap();
    let tile=alloc::format!("overlay{i}");
    let nord_tile=alloc::format!("overlay{nord}");
    let candidate=model.theme_previews[i].as_ref().unwrap();
    assert!(model.theme_full_desktop[i] && !model.theme_full_active[i]);
    for &featured in &model.featured_themes[..2] {
        assert!(model.theme_full_desktop[featured]);
        assert!(!model.theme_previews[featured].as_ref().unwrap().candidate.widgets.enabled);
    }
    assert!(candidate.candidate.widgets.enabled);
    assert_eq!(candidate.candidate.widgets.directory.as_str(),"/assets/dwm/profiles/iceland/widgets");
    assert_eq!(candidate.candidate.desktop.wallpaper.as_str(),"/assets/wallpapers/iceland.jpg");
    assert!(candidate.artwork.is_some());
    let mut r=renderer(&mut model,DOCUMENT);let mut app=Application::new(model).unwrap();
    let view=app.view();
    let light=app.component().featured_themes[0];
    let dark=app.component().featured_themes[1];
    assert_eq!(app.component().featured_themes,vec![light,dark,i]);
    assert!(has(&view,&alloc::format!("overlay{light}")) && has(&view,&alloc::format!("overlay{dark}")) && has(&view,&tile));
    assert!(!has(&view,&nord_tile) && !has(&view,"desktop-profile-apply"));
    r.render_application(&app,W,H).unwrap();
    let rect=r.widget_rect(&tile).unwrap();
    let dark=r.widget_rect(&alloc::format!("overlay{dark}")).unwrap();
    assert_eq!((rect.y,rect.w,rect.h),(dark.y,dark.w,dark.h));
    assert!(rect.x>dark.x);
    let target=r.hit_key(rect.x+rect.w/2.,rect.y+rect.h/2.).unwrap().to_string();
    assert_eq!(target,tile);
    app.pointer(PointerEvent::Down,Some(&target)).unwrap();
    app.pointer(PointerEvent::Up,Some(&target)).unwrap();
    assert!(matches!(app.component().pending,Some(Action::ImportTheme(j)) if j==i));
    assert!(matches!(app.component().theme_import_action(Action::ImportTheme(i)),Action::ImportDesktop(j) if j==i));

    // The full library retains the Nord overlay and Iceland complete profile.
    let mut library=fixture(DOCUMENT);library.page=5;
    let view=library.view();
    assert!(has(&view,&nord_tile) && has(&view,&tile));
    assert!(matches!(library.theme_import_action(Action::ImportTheme(nord)),Action::ImportTheme(j) if j==nord));
    assert!(!has(&view,&alloc::format!("import{i}")));

    let mut active=fixture(ICELAND);
    assert!(active.theme_full_active[i]);
    assert_eq!(active.active_profile,ICELAND_PATH);
    assert!(find(&active.view(),&tile).unwrap().classes().iter().any(|c|c=="preview-picked"));
    let mut r=renderer(&mut active,ICELAND);let mut app=Application::new(active).unwrap();
    r.render_application(&app,W,H).unwrap();
    let rect=r.widget_rect(&tile).unwrap();
    let cx=(rect.x+rect.w/2.) as usize;
    let top=rect.y as usize;
    assert_eq!(r.pixels()[top*W as usize+cx],app.component().s.theme.launcher,
               "selected complete profile must retain its visible accent outline");
    let target=r.hit_key(rect.x+rect.w/2.,rect.y+rect.h/2.).unwrap().to_string();
    app.pointer(PointerEvent::Down,Some(&target)).unwrap();
    app.pointer(PointerEvent::Up,Some(&target)).unwrap();
    assert!(app.component().pending.is_none());
}


#[test]
fn joined_sidebar_has_square_edges_and_one_continuous_divider(){
    for doc in [DOCUMENT,ICELAND]{
        let mut model=fixture(doc);
        let mut render=renderer(&mut model,doc);
        let app=Application::new(model).unwrap();
        render.render_application(&app,W,H).unwrap();
        let sidebar=render.widget_rect("sidebar").unwrap();
        let divider=render.widget_rect("sidebar-divider").unwrap();
        let detail=render.widget_rect("detail").unwrap();
        assert_eq!(sidebar.x+sidebar.w,divider.x);
        assert_eq!(divider.x+divider.w,detail.x);
        assert_eq!(divider.w,1.);
        assert_eq!(divider.y,sidebar.y);
        assert_eq!(divider.h,sidebar.h);
        let pixel=|x:usize,y:usize|render.pixels()[y*W as usize+x];
        let x=divider.x as usize;
        let y=divider.y as usize;
        let end=(divider.y+divider.h) as usize-1;
        let expected=app.component().s.theme.border_unfocused;
        assert_eq!(pixel(x,y),expected);
        assert_eq!(pixel(x,end),expected);
        assert_eq!(pixel(x,(y+end)/2),expected);
        // No rounded cutouts or specular rim in the empty sidebar corners.
        for yy in [y,y+1,end-1,end] {
            assert_eq!(pixel(x-1,yy),pixel(x-8,yy));
        }
    }
}
