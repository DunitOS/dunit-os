//! Native Settings artwork: original configured icon-theme assets and a small
//! raster desktop preview derived from a validated Settings candidate.
//! This is an illustrative scene, not a live compositor capture. No candidate
//! is applied or saved while previewing.
use super::{log, Settings};
use alloc::{sync::Arc, vec, vec::Vec};
use dunit::canvas::{Color, Font, Surface};
use dunit::ui::RasterImage;
use dwm_settings::Edge;

pub(super) type Art = Arc<RasterImage>;
pub(super) const PREVIEW_W:u32=106;
pub(super) const PREVIEW_H:u32=66;
const ICON_SIDE:u32=24;
const PATHS:[&str;13]=[
    "preferences/32/preferences-desktop-theme.svg",
    "preferences/32/preferences-desktop-effects.svg",
    "preferences/32/preferences-desktop-wallpaper.svg",
    "preferences/32/preferences-desktop-display.svg",
    "preferences/32/preferences-system-services.svg",
    "preferences/32/preferences-desktop-theme-global.svg",
    "preferences/32/preferences-desktop-plasma.svg",
    "preferences/32/preferences-desktop-font.svg",
    "preferences/32/preferences-plugin.svg",
    "preferences/32/preferences-desktop-keyboard.svg",
    "preferences/32/preferences-system-windows.svg",
    "preferences/32/preferences-system-windows-actions.svg",
    "preferences/32/preferences-system-backup.svg",
];
const DOCK_ICONS:[&str;3]=["gui_files","gui_terminal","gui_settings"];
fn raster(img:&dunit_image::Image)->Option<Art>{
    Some(Arc::new(RasterImage::new(img.width.try_into().ok()?,img.height.try_into().ok()?,img.rgba())?))
}

#[cfg(not(test))]
fn original_icons(theme:&str,names:&[&str],side:u32)->Vec<Option<Art>>{
    let mut source=dunit_image::IconTheme::open(theme).ok();
    // Not every installed theme contains a full preferences family. Use the
    // existing vendored full Breeze/Chameleon theme as an explicit fallback.
    let mut fallback=None;
    names.iter().map(|name|{
        if let Some(img)=source.as_mut().and_then(|s|s.icon(name,side).ok()).and_then(|img|raster(&img)){return Some(img);}
        if fallback.is_none(){fallback=dunit_image::IconTheme::open("breeze-round-chameleon-dark").ok();}
        let result=fallback.as_mut().and_then(|s|s.icon(name,side).ok()).and_then(|img|raster(&img));
        if result.is_none(){log(&alloc::format!("gui_settings: icon unavailable {theme}/{name}"));}
        result
    }).collect()
}
#[cfg(test)]
fn original_icons(theme:&str,names:&[&str],side:u32)->Vec<Option<Art>>{
    use dunit_icons::archive::{Archive,ReadAt};
    use std::{fs::File,io::{Read,Seek,SeekFrom}};
    struct Host(File);
    impl ReadAt for Host{
        fn len(&mut self)->dunit_icons::Result<u64>{self.0.metadata().map(|m|m.len()).map_err(|_|dunit_icons::Error::Io)}
        fn read_at(&mut self,offset:u64,bytes:&mut[u8])->dunit_icons::Result<()>{
            self.0.seek(SeekFrom::Start(offset)).and_then(|_|self.0.read_exact(bytes)).map_err(|_|dunit_icons::Error::Io)
        }
    }
    let light=theme.contains("light");let suffix=if light{"light"}else{"dark"};
    let path=asset_path(&alloc::format!("/assets/icons/chameleon/breeze-round-chameleon-{suffix}.zip"));
    let root=if light{"Breeze-Round-Chameleon Light Icons"}else{"Breeze-Round-Chameleon Dark Icons"};
    let mut a=Archive::open(Host(File::open(path).unwrap())).unwrap();
    let index=a.read(&alloc::format!("{root}/index.theme"),65536).unwrap();
    let index=dunit_icons::theme::Index::parse(core::str::from_utf8(&index).unwrap()).unwrap();
    names.iter().map(|name|{
        let alias=match *name {"gui_files"=>"system-file-manager","gui_terminal"=>"utilities-terminal","gui_settings"=>"preferences-system",name=>name};
        let candidate=if alias.contains('/') {alloc::format!("{root}/{alias}")} else {
            index.candidates(side).iter().map(|d|alloc::format!("{root}/{d}/{alias}.svg")).find(|p|a.contains(p))?
        };
        let bytes=match a.read(&candidate,1024*1024){Ok(bytes)=>bytes,Err(e)=>{std::eprintln!("icon {candidate} read {e:?}");return None;}};
        let pixels=match dunit_svg::render(core::str::from_utf8(&bytes).ok()?,side,side){Ok(p)=>p,Err(e)=>{std::eprintln!("icon {candidate} render {e:?}");return None;}};
        raster(&dunit_image::Image{width:side as usize,height:side as usize,pixels})
    }).collect()
}
#[cfg(test)]
fn asset_path(path:&str)->std::path::PathBuf{
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").join(path.trim_start_matches('/'))
}
#[inline(never)]
pub(super) fn sidebar_icons(s:&Settings)->Vec<Option<Art>>{
    original_icons(s.desktop.icon_theme.as_str(),&PATHS,ICON_SIDE)
}
#[cfg(not(test))]
fn wallpaper(path:&str)->Option<dunit_image::Image>{dunit_image::load(path,PREVIEW_W,PREVIEW_H).ok()}
#[cfg(test)]
fn wallpaper(path:&str)->Option<dunit_image::Image>{
    let bytes=std::fs::read(asset_path(path)).ok()?;
    if path.ends_with(".svg"){
        let pixels=dunit_svg::render(core::str::from_utf8(&bytes).ok()?,PREVIEW_W,PREVIEW_H).ok()?;
        Some(dunit_image::Image{width:PREVIEW_W as usize,height:PREVIEW_H as usize,pixels})
    }else{dunit_image::decode(&bytes).ok()}
}
#[cfg(not(test))]
fn load_font(path:&str)->Option<Font>{Font::load(&[path]).ok()}
#[cfg(test)]
fn load_font(path:&str)->Option<Font>{Font::parse(std::fs::read(asset_path(path)).ok()?).ok()}
fn color(argb:u32)->Color{Color::rgba((argb>>16)as u8,(argb>>8)as u8,argb as u8,(argb>>24)as u8)}
fn edge_rect(edge:Edge,thick:f32)->(f32,f32,f32,f32){
    let(w,h)=(PREVIEW_W as f32,PREVIEW_H as f32);
    match edge{Edge::Top=>(0.,0.,w,thick),Edge::Bottom=>(0.,h-thick,w,thick),Edge::Left=>(0.,0.,thick,h),Edge::Right=>(w-thick,0.,thick,h)}
}
fn fill(s:&mut Surface,r:(f32,f32,f32,f32),c:u32){s.fill_rect(r.0,r.1,r.2,r.3,color(c));}
fn scaled_wallpaper(s:&mut Surface,img:&dunit_image::Image){
    if img.width==0||img.height==0{return;}
    let mut bytes=Vec::with_capacity((PREVIEW_W*PREVIEW_H*4)as usize);
    for y in 0..PREVIEW_H as usize{
        for x in 0..PREVIEW_W as usize{
            let p=img.pixels[y*img.height/PREVIEW_H as usize*img.width+x*img.width/PREVIEW_W as usize];
            bytes.extend_from_slice(&[(p>>16)as u8,(p>>8)as u8,p as u8,(p>>24)as u8]);
        }
    }
    s.blit_image(0,0,&bytes,PREVIEW_W as usize,PREVIEW_H as usize);
}
fn window(s:&mut Surface,cfg:&Settings,r:(f32,f32,f32,f32),active:bool,font:Option<&Font>){
    let (x,y,w,h)=r;
    let shadow=(cfg.effects.shadow as f32*0.2).clamp(0.,6.);
    let radius = if cfg.effects.round_window_content {
        (cfg.effects.corner_radius as f32 * 0.19).min(w.min(h) / 2.).max(0.)
    } else { 0. };
    if shadow>0. {
        let shadow_rect=dunit::ui::Rect{x:x+shadow/2.,y:y+shadow/2.,w,h};
        s.rounded_box(shadow_rect,radius,Some(color(0x65000000)),None,0.,color(0));
    }
    if radius > 0. {
        // Use the native renderer's group clip: border, title, controls and
        // illustrative client content are clipped together exactly once.
        let _=s.with_rounded_clip(dunit::ui::Rect{x,y,w,h},radius,|canvas|{
            window_ink(canvas,cfg,r,active,font);
            Ok(())
        });
    } else {
        window_ink(s,cfg,r,active,font);
    }
}
#[inline(never)]
fn window_ink(s:&mut Surface,cfg:&Settings,r:(f32,f32,f32,f32),active:bool,font:Option<&Font>){
    let t=&cfg.theme;let l=&cfg.layout;
    let (x,y,w,h)=r;let title=(l.title_h as f32*0.19).clamp(4.,12.);
    let border=(l.border as f32*0.25).clamp(1.,3.);
    fill(s,r,if active{t.border_focused}else{t.border_unfocused});
    fill(s,(x+border,y+border,w-border*2.,h-border*2.),t.menu);
    fill(s,(x+border,y+border,w-border*2.,title),if active{t.title_focused}else{t.title_unfocused});
    let dot=title*0.43;
    for (i,c) in [t.close,t.minimize,t.maximize].iter().enumerate(){
        let dx=if l.traffic_lights {x+border+2.+i as f32*(dot+1.)}else{x+w-border-2.-(i+1)as f32*(dot+1.)};
        fill(s,(dx,y+border+(title-dot)/2.,dot,dot),*c);
    }
    if let Some(font)=font {
        font.draw_baseline(s,(x+w*0.53) as i32,(y+border+title-1.) as i32,(l.title_font_px as f32*0.32).clamp(3.,7.),"Files",color(t.title_text_focused));
    }
    let cy=y+border+title+1.;
    fill(s,(x+border+1.,cy,w*0.27,h-title-border*2.-2.),t.taskbtn);
    fill(s,(x+border+2.,cy+3.,w*0.22,3.),t.launcher);
    fill(s,(x+w*0.4,cy+3.,w*0.43,2.),t.menu_hover);
    for j in 0..3{fill(s,(x+w*0.43,cy+8.+j as f32*4.,w*0.29,1.),t.title_text_unfocused);}
}
#[inline(never)]
pub(super) fn preview(cfg:&Settings)->Option<Art>{
    let path=cfg.desktop.wallpaper.as_str();
    // Unavailable nonempty wallpaper is a real resource error, not a
    // substitute thumbnail represented as the requested environment.
    let image=if path.is_empty(){None}else{Some(wallpaper(path)?)};
    let icons=original_icons(cfg.desktop.icon_theme.as_str(),&DOCK_ICONS,9);
    let font=load_font(cfg.desktop.font.as_str());
    let p=render_preview(cfg,image.as_ref(),&icons,font.as_ref());
    let rgba=p.iter().flat_map(|&p|[(p>>16)as u8,(p>>8)as u8,p as u8,(p>>24)as u8]).collect();
    Some(Arc::new(RasterImage::new(PREVIEW_W,PREVIEW_H,rgba)?))
}
#[inline(never)]
fn render_preview(cfg:&Settings,img:Option<&dunit_image::Image>,icons:&[Option<Art>],font:Option<&Font>)->Vec<u32>{
    let w=PREVIEW_W as f32;let h=PREVIEW_H as f32;
    let mut pixels=vec![cfg.theme.desktop;(PREVIEW_W*PREVIEW_H)as usize];
    let mut surface=Surface::new(&mut pixels,w as usize,h as usize);
    if let Some(img)=img{scaled_wallpaper(&mut surface,img);}
    let panel=(cfg.layout.panel_h as f32*0.18).clamp(3.,12.);
    let pr=edge_rect(cfg.panel.pos,panel);fill(&mut surface,pr,cfg.theme.panel);
    if cfg.panel.pos.is_horizontal(){
        fill(&mut surface,(pr.0+2.,pr.1+1.,8.,(panel-2.).max(1.)),cfg.theme.launcher);
        if let Some(font)=font {font.draw_baseline(&mut surface,82,(pr.1+panel-1.)as i32,4.,"Dunit",color(cfg.theme.panel_text));}
    }
    // Two illustrative app windows painted using the candidate geometry,
    // border, title colors, traffic-light placement and menu colors.
    window(&mut surface,cfg,(30.,11.,65.,39.),false,font);
    window(&mut surface,cfg,(9.,20.,69.,36.),true,font);
    let side=(cfg.layout.dock_w as f32*0.17).clamp(7.,16.);
    let gap=(cfg.layout.dock_gap as f32*0.18).clamp(0.,4.);
    let margin=(cfg.layout.dock_margin as f32*0.16).clamp(0.,5.);
    let extent=side*3.+gap*2.;
    let main=if cfg.layout.dock_centered { if cfg.layout.dock_edge.is_horizontal(){(w-extent)/2.}else{(h-extent)/2.} }else{margin};
    let origin=match cfg.layout.dock_edge{Edge::Top=>(main,margin),Edge::Bottom=>(main,h-side-margin),Edge::Left=>(margin,main),Edge::Right=>(w-side-margin,main)};
    for(i,icon)in icons.iter().take(3).enumerate(){
        let d=i as f32*(side+gap);let(x,y)=if cfg.layout.dock_edge.is_horizontal(){(origin.0+d,origin.1)}else{(origin.0,origin.1+d)};
        if cfg.layout.dock_tile_alpha>0{fill(&mut surface,(x,y,side,side),(cfg.theme.taskbtn&0xffffff)|(cfg.layout.dock_tile_alpha.min(255)<<24));}
        if let Some(art)=icon {surface.with_clip(dunit::ui::Rect{x,y,w:side,h:side},|s|s.blit_image((x+(side-art.width()as f32)/2.)as i32,(y+(side-art.height()as f32)/2.)as i32,art.rgba(),art.width()as usize,art.height()as usize));}
    }
    pixels
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn preview_masks_full_window_only_when_enabled(){
        let mut cfg=Settings::defaults();
        cfg.theme.desktop=0xff112233;cfg.theme.border_focused=0xffaaccee;
        cfg.effects.shadow=0;cfg.effects.corner_radius=32;
        let mut pixels=vec![cfg.theme.desktop;100*70];
        window(&mut Surface::new(&mut pixels,100,70),&cfg,(10.,10.,60.,40.),true,None);
        let square=pixels[49*100+10];
        assert_eq!(square,cfg.theme.border_focused);
        cfg.effects.round_window_content=true;
        pixels.fill(cfg.theme.desktop);
        window(&mut Surface::new(&mut pixels,100,70),&cfg,(10.,10.,60.,40.),true,None);
        assert_eq!(pixels[49*100+10],cfg.theme.desktop);
        assert_eq!(pixels[49*100+40],square);
    }
    #[test]fn preview_tracks_real_wallpaper_and_configuration(){
        let cfg=dwm_settings::validate_document(include_str!("../../../../assets/dwm/default.toml")).unwrap().settings;
        let art=preview(&cfg).unwrap();
        let mut changed=cfg;changed.theme.title_focused^=0x00ffffff;changed.layout.panel_h=54;changed.panel.pos=Edge::Left;changed.layout.dock_edge=Edge::Right;
        assert_ne!(art.rgba(),preview(&changed).unwrap().rgba());
        changed.desktop.wallpaper=dwm_settings::ConfigStr::new("/assets/wallpapers/wallpaper.bmp");
        assert_ne!(preview(&changed).unwrap().rgba(),art.rgba());
        changed.desktop.wallpaper=dwm_settings::ConfigStr::new("/assets/does-not-exist.svg");
        assert!(preview(&changed).is_none());
        let icons=sidebar_icons(&cfg);
        assert!(icons.iter().all(Option::is_some),"Original preference artwork failed to decode");
    }
}
