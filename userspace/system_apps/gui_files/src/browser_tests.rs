use super::*;
use crate::file_model::Item;
use alloc::vec;
fn palette()->(Palette,Color){
    let mut cfg=dwm_settings::FilesCfg::baseline();
    cfg.apply(include_str!("../../../../assets/dwm/apps/gui_files.toml")).unwrap();
    palette_from_cfg(&cfg)
}
fn item(name:&str,kind:IconKind,bytes:Option<u64>)->Item{Item{name:name.into(),kind,bytes}}
fn fixture(path:&str)->Files{
    let(p,bg)=palette();
    Files::fixture(p,bg,path,vec![
        item("music",IconKind::Folder,None),item("Downloads",IconKind::Folder,None),
        item("readme.txt",IconKind::Text,Some(12)),
        item("wallpaper.png",IconKind::Image,Some(50_002)),
        item(".cache",IconKind::Folder,None),
    ])
}
fn font()->Font{Font::parse(include_bytes!("../../../../assets/fonts/DejaVuSans.ttf").to_vec()).unwrap()}
fn test_chrome()->Chrome{let mut c=Chrome::new();c.available=[true;PLACES.len()];c}
#[test]
fn compact_layout_drops_side_panels_and_split(){
    let l=Layout::new(480,380,true,true,1);
    assert_eq!(l.places.w,0);assert_eq!(l.info.w,0);assert_eq!(l.right.w,0);
    assert_eq!(l.left.w,480);assert_eq!(l.tabs.h,0);assert_eq!(l.left.y,TOOL_H);
}
#[test]
fn wide_split_geometry_never_overlaps(){
    let l=Layout::new(1020,620,true,true,3);
    assert_eq!(l.left.x+l.left.w+1,l.right.x);
    assert_eq!(l.right.x+l.right.w,1020);assert_eq!(l.info.w,0);
    assert_eq!(l.left.y,TOOL_H+TAB_H);assert!(l.left.h>200);
}
#[test]
fn sizes_are_binary_and_do_not_overflow(){
    assert_eq!(format_size(999),"999 B");assert_eq!(format_size(1536),"1.5 KiB");
    assert!(format_size(u64::MAX).ends_with("GiB"));
}
#[test]
fn hidden_filter_sort_change_visible_selection_without_retargeting(){
    let mut f=fixture("/");
    assert_eq!(f.total,5);assert_eq!(f.items.len(),4);assert_eq!(f.items[0].name,"Downloads");
    f.selection.selected.insert("readme.txt".into());
    f.filter="PNG".into();f.apply_view();
    assert_eq!(f.items.len(),1);assert_eq!(f.items[0].name,"wallpaper.png");assert!(f.selection.selected.is_empty());
    f.filter.clear();f.show_hidden=true;f.sort=SortKind::Size;f.descending=true;f.apply_view();
    assert_eq!(f.items.len(),5);assert!(f.items[..3].iter().all(Item::is_dir));
    assert_eq!(f.items[3].name,"wallpaper.png");
}
#[test]
fn tabs_and_panes_swap_owned_state_and_preserve_view_configuration(){
    let mut f=fixture("/");f.view=ViewKind::Details;
    let mut c=test_chrome();let mut other=fixture("/assets");
    other.filter="wall".into();other.zoom=4;other.apply_view();
    c.tabs.push(Tab{parked:Some(other),other:None,right_active:false});
    c.apply(&mut f,Command::SelectTab(1));assert_eq!(f.path,"/assets");assert_eq!(f.zoom,4);
    c.current_mut().other=Some(fixture("/system"));c.update_layout(&mut f,980,620);
    let prior=f.viewport.x;c.apply(&mut f,Command::FocusOther);
    assert_eq!(f.path,"/system");assert!(f.viewport.x>prior);
    c.apply(&mut f,Command::FocusOther);assert_eq!(f.filter,"wall");assert_eq!(f.viewport.x,prior);
    c.apply(&mut f,Command::SelectTab(0));assert_eq!(f.path,"/");assert_eq!(f.view,ViewKind::Details);
    c.apply(&mut f,Command::CloseTab);assert_eq!(f.path,"/assets");assert_eq!(c.tabs.len(),1);
}
#[test]
fn same_geometry_controls_and_cells_are_disjoint(){
    let mut f=fixture("/");f.view=ViewKind::Details;
    let mut c=test_chrome();c.current_mut().other=Some(fixture("/persist"));c.update_layout(&mut f,980,620);
    let font=font();
    assert!(matches!(hit_cell(&f,f.viewport.x+5,f.viewport.y+3),Some(Hit::Item(0))));
    assert!(hit_cell(&f,c.layout.right.x+5,f.viewport.y+3).is_none());
    assert_eq!(c.hit(&f,&font,c.layout.right.x+5,f.viewport.y+3),Some(Command::FocusOther));
    assert_eq!(c.hit(&f,&font,c.layout.left.x+c.layout.left.w*78/100,f.viewport.y-3),Some(Command::Sort(SortKind::Kind)));
    assert!(hit_cell(&f,f.viewport.x+3,f.viewport.y-2).is_none());
}
#[test]
fn zoom_changes_actual_grid_and_hit_geometry_without_parent_cell(){
    let mut f=fixture("/assets");let mut c=test_chrome();c.update_layout(&mut f,980,620);
    let old=(f.cols(),f.rows());let font=font();
    let z=c.zoom_rect(&f);
    let cmd=c.begin_zoom(&f,z.x+z.w-4,z.y+5).unwrap();
    c.apply(&mut f,cmd);assert_eq!(f.zoom,3);
    let cmd=c.move_zoom(&f,z.x+z.w-4).unwrap();c.apply(&mut f,cmd);
    assert_eq!(f.zoom,4);assert!(c.finish_zoom());assert!(c.move_zoom(&f,0).is_none());
    assert!(f.cols()<old.0);assert!(f.rows()<=old.1);
    assert!(matches!(hit_cell(&f,f.viewport.x+f.cell_width()+2,f.viewport.y+3),Some(Hit::Item(1))));
    let button=c.toolbar_buttons(&f).into_iter().find(|b|b.command==Command::ToggleMenu(MenuKind::View)).unwrap();
    assert_eq!(c.hit(&f,&font,button.rect.x+3,button.rect.y+5),Some(Command::ToggleMenu(MenuKind::View)));
}
#[test]
fn menu_entries_are_real_commands_and_consume_outside_clicks(){
    let mut f=fixture("/");let mut c=test_chrome();let font=font();
    c.apply(&mut f,Command::ToggleMenu(MenuKind::View));
    let entries=c.menu_entries(&f,MenuKind::View);let r=c.menu_rect(MenuKind::View,entries.len());
    assert_eq!(c.hit(&f,&font,r.x+10,r.y+4+24+5),Some(Command::Compact));
    assert_eq!(c.hit(&f,&font,400,300),Some(Command::DismissMenu));
    c.apply(&mut f,Command::Compact);assert_eq!(f.view,ViewKind::Compact);
    assert_eq!(c.menu,None);assert!(f.cols()>1);
    c.available[1]=false;
    assert!(!c.place_rows().iter().any(|(_,_,p)|p.is_some_and(|p|p.path=="/persist")));
}
#[test]
fn same_native_renderer_draws_three_modes_with_real_font(){
    let mut f=fixture("/");let font=font();let mut c=test_chrome();
    let icons=Icons{folder:None,text:None,exec:None,image:None,archive:None,unknown:None};
    let(w,h)=(980,620);let mut a=vec![0;w*h];let mut b=a.clone();let mut d=a.clone();
    c.update_layout(&mut f,w as i32,h as i32);c.render(&mut a,w as u32,h as u32,&font,&f,&icons,&Mode::Browse);
    f.view=ViewKind::Details;c.update_layout(&mut f,w as i32,h as i32);c.render(&mut b,w as u32,h as u32,&font,&f,&icons,&Mode::Browse);
    f.view=ViewKind::Compact;c.update_layout(&mut f,w as i32,h as i32);c.render(&mut d,w as u32,h as u32,&font,&f,&icons,&Mode::Browse);
    assert_ne!(a,b);assert_ne!(a,d);assert_ne!(b,d);assert!(a.iter().all(|p|p>>24>0));
    c.update_layout(&mut f,390,300);let mut small=vec![0;390*300];
    c.render(&mut small,390,300,&font,&f,&icons,&Mode::Browse);assert!(small.iter().all(|p|p>>24>0));
}
#[test]
fn icon_cache_accepts_native_legacy_32_and_resolves_all_zoom_sizes(){
    let image=dunit_image::Image{width:32,height:32,pixels:vec![0xff3daee9;1024]};
    let raster=IconRaster::from_image(image).unwrap();
    for level in ICON_LEVELS{assert_eq!(raster.get(level).unwrap().len(),level*level*4);}
    assert_eq!(raster.get(16).unwrap()[..4],[0x3d,0xae,0xe9,255]);
}

#[test]
fn export_host_review_frames(){
    let Ok(out)=std::env::var("DUNIT_FILES_REVIEW")else{return;};
    let icon_dir=std::env::var("DUNIT_FILES_ICON_ROOT").expect("Extract the original configured theme SVGs into this directory");
    let root=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let output=std::path::Path::new(&out);std::fs::create_dir_all(output).unwrap();
    let font=font();
    let icon=|name:&str|{
        let data=std::fs::read(std::path::Path::new(&icon_dir).join(format!("{name}.svg"))).unwrap();
        IconRaster::from_image(dunit_image::decode(&data).unwrap())
    };
    let icons=Icons{folder:icon("mime_folder"),text:icon("mime_text"),exec:icon("mime_exec"),
        image:icon("mime_image"),archive:icon("mime_archive"),unknown:icon("mime_unknown")};
    let (pal,bg)=palette();
    let native_apps=["init","gui_server","gui_client","gui_demo","gui_shbuf_peer","gui_terminal","gui_files",
      "gui_calc","gui_settings","gui_stat","gui_browser","gui_editor","gui_image","gui_reader","rock","dsh",
      "dufetch","nmcli","calc","fsck_dunit","setup","dwm_lua","play"];
    let apps=native_apps.iter().filter_map(|name|{
        let metadata=std::fs::metadata(root.join("build/userspace").join(name)).ok()?;
        Some(item(name,IconKind::Exec,Some(metadata.len())))
    }).collect();
    // These are actual selected release-profile asset directories, not KDE
    // Home folders. All listing entries are present in the checkout.
    let mut assets:Vec<_>=["audio","dwm","fonts","icons","images","legal","tcc","wallpapers"].iter().filter_map(|name|
        root.join("assets").join(name).is_dir().then(||item(name,IconKind::Folder,None))).collect();
    if let Ok(stat)=std::fs::metadata(root.join("assets/exec-path")){
        assets.push(item("exec-path",IconKind::Unknown,Some(stat.len())));
    }
    let mut files=Files::fixture(pal,bg,"/assets",assets);
    // Matches guest discovery observed in the real QEMU /assets screenshot.
    let mut chrome=test_chrome();
    let(w,h)=(980usize,620usize);
    let render=|name:&str,c:&mut Chrome,f:&mut Files|{
        c.update_layout(f,w as i32,h as i32);f.reveal_current();
        let mut pixels=vec![0u32;w*h];c.render(&mut pixels,w as u32,h as u32,&font,f,&icons,&Mode::Browse);
        let mut rgba=Vec::with_capacity(w*h*4);
        for p in pixels{rgba.extend_from_slice(&[(p>>16)as u8,(p>>8)as u8,p as u8,(p>>24)as u8]);}
        std::fs::write(output.join(name),rgba).unwrap();
    };
    render("icons.rgba",&mut chrome,&mut files);
    chrome.info=true;files.selection.selected.insert("fonts".into());files.selection.current=Some("fonts".into());
    render("info.rgba",&mut chrome,&mut files);
    let mut other=Files::fixture(pal,bg,"/app",apps);other.view=ViewKind::Details;
    chrome.current_mut().other=Some(other);
    render("split.rgba",&mut chrome,&mut files);
    chrome.apply(&mut files,Command::ToggleMenu(MenuKind::View));
    render("menu.rgba",&mut chrome,&mut files);
}

#[test]
fn compact_matrix_anchor_and_first_tile_hit() {
    let (pal,bg)=palette();
    let mut files=Files::fixture(pal,bg,"/tmp/matrix-rename-target",vec![
        item(".anchor",IconKind::Text,Some(6)),
    ]);
    let mut chrome=test_chrome();
    chrome.update_layout(&mut files,500,600);
    assert!(hit_cell(&files,63,66).is_none());
    chrome.apply(&mut files,Command::ToggleHidden);
    assert!(matches!(hit_cell(&files,63,66),Some(Hit::Item(0))));
    files.choose(0,0);
    assert_eq!(files.single_index().map(|idx|files.items[idx].name.as_str()),Some(".anchor"));
}

#[test]
fn preview_copy_preserves_text_and_hex_encodes_nul_and_invalid_utf8() {
    use crate::file_model::format_preview_bytes;
    use dunit::transfer::Payload;
    let ordinary="Привет 👩‍💻 e\u{301}\n";
    let text=format_preview_bytes(ordinary.as_bytes().to_vec());
    assert_eq!(text,ordinary);
    assert_eq!(Payload::text(&text).unwrap().text_value(),Some(ordinary));

    // The previous direct UTF-8 conversion produced this invalid clipboard
    // value; real XFR1 text validation rejects NUL.
    let bytes=b"hello\0world\n";
    assert!(Payload::text(core::str::from_utf8(bytes).unwrap()).is_err());
    let hex=format_preview_bytes(bytes.to_vec());
    assert_eq!(hex,"68 65 6c 6c 6f 00 77 6f 72 6c 64 0a \n");
    assert_eq!(Payload::text(&hex).unwrap().text_value(),Some(hex.as_str()));

    let invalid=format_preview_bytes(alloc::vec![0xff,0x80,0x41]);
    assert_eq!(invalid,"ff 80 41 \n");
    assert_eq!(Payload::text(&invalid).unwrap().text_value(),Some(invalid.as_str()));
}

#[test]
fn theme_change_updates_active_parked_and_split_surfaces_without_replacing_state() {
    let mut files=fixture("/");
    let mut chrome=test_chrome();
    files.filter="readme".into();
    chrome.tabs[0].other=Some(fixture("/system"));
    chrome.tabs.push(Tab{parked:Some(fixture("/assets")),other:Some(fixture("/persist")),right_active:false});
    let mut cfg=dwm_settings::FilesCfg::baseline();
    cfg.bg=0xFFFAFAFA;
    cfg.label=0xFF101010;
    let (pal,bg)=palette_from_cfg(&cfg);
    chrome.apply_palette(&mut files,pal,bg);
    let matches=|f:&Files| {
        assert!(f.pal.label==pal.label);
        assert!(f.clear_bg==bg);
    };
    matches(&files);
    assert_eq!(files.filter,"readme");
    assert_eq!(files.path,"/");
    for tab in &chrome.tabs {
        if let Some(f)=&tab.parked {matches(f);}
        if let Some(f)=&tab.other {matches(f);}
    }
    chrome.apply(&mut files, Command::SelectTab(1));
    matches(&files);
    assert_eq!(files.path,"/assets");
}
