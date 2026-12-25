use dunit_component::{Attrs, Font, RasterImage, Renderer, Sizing, Theme, View};
use std::sync::Arc;
const DARK:&str=include_str!("../../../assets/dwm/sdk/dark.dss");
const BASE:&str=include_str!("../../../assets/dwm/sdk/base.dss");
fn renderer()->Renderer{
    let theme=Theme::parse(DARK,BASE,"Box, Column, Row, Stack {padding:0;gap:0;} Scroll {padding:0; radius:0; border-width:0; scrollbar-width:0;} Image {background:#00000000;}").unwrap();
    Renderer::new(Font::parse(include_bytes!("../../../assets/fonts/DejaVuSans.ttf").to_vec()).unwrap(),theme.cascade,theme.background)
}
fn raster(c:[u8;4])->Arc<RasterImage>{
    Arc::new(RasterImage::new(16,16,c.repeat(16*16)).unwrap())
}
fn scene(c:[u8;4])->View<()>{
    let leaf=View::<()>::image("art","Descriptive image",raster(c));
    View::column("root",vec![View::scroll("scroll","Clip",vec![leaf]).layout(Attrs{
        width:Sizing::Px(16.),height:Sizing::Px(8.),..Default::default()
    })])
}
#[test]
fn image_is_bounded_and_checked(){
    assert!(RasterImage::new(0,1,vec![]).is_none());
    assert!(RasterImage::new(1025,1,vec![0;4100]).is_none());
    assert!(RasterImage::new(1,1,vec![0;3]).is_none());
    assert_eq!(raster([1,2,3,4]).rgba().len(),1024);
}
#[test]
fn image_respects_scroll_clip_alpha_and_damage(){
    let mut r=renderer();
    r.render(&scene([255,0,0,255]),32,32).unwrap();
    let before=r.pixels().to_vec();
    let rect=r.widget_rect("art").unwrap();
    let pos=(rect.y as usize)*32+rect.x as usize;
    assert_eq!(before[pos],0xffff0000);
    assert_ne!(before[pos+10*32],0xffff0000);
    let st=r.render(&scene([0,255,0,128]),32,32).unwrap();
    assert!(st.damaged_pixels>0&&st.damaged_pixels<1024);
    let mut full=renderer();full.render(&scene([0,255,0,128]),32,32).unwrap();
    assert_eq!(r.pixels(),full.pixels());
    assert_ne!(r.pixels()[pos],0xff00ff00);
    assert_eq!(r.pixels()[pos+10*32],before[pos+10*32]);
    assert_eq!(r.render(&scene([0,255,0,128]),32,32).unwrap().damaged_pixels,0);
}
