//! Exercise the actual DWM related-surface scene policy with minimal host
//! stand-ins for the native window/input/paint layer. Native QEMU separately
//! demonstrates actual composition, client protocol and user interaction.
#![allow(dead_code)]
extern crate alloc;
mod policy { #[derive(Clone,Copy)] pub enum Direction {Next,Prev} }
#[path="../userspace/dwm_settings/src/window_navigation.rs"]
mod window_navigation;
use gui_protocol_v1::server::{Server,SurfaceRelation};
use gui_protocol_v1::wire::{ROLE_POPUP,ROLE_TRANSIENT,ROLE_WINDOW_MODAL,ROLE_APPLICATION_MODAL};
mod surface_image {
    #[derive(Clone,Copy,Debug,Eq,PartialEq)]
    pub struct SurfaceKey(u32,u64);
    impl SurfaceKey {
        pub fn new(c:u32,o:u64)->Option<Self>{(c!=0&&o!=0).then_some(Self(c,o))}
        pub fn connection(self)->u32{self.0}
        pub fn object(self)->u64{self.1}
    }
}
use surface_image::SurfaceKey;
#[path="../userspace/system_apps/gui_server/src/related_surface.rs"]
mod related_surface;
use related_surface::Relation;
#[derive(Clone,Debug)]
struct Win {
    surface:Option<SurfaceKey>,related:Option<Relation>,alive:bool,minimized:bool,ws:usize,
    cx:i32,cy:i32,sw:i32,sh:i32,surface_w:i32,surface_h:i32,title_h:i32,border:i32
}
impl Win {
    fn shell_id(&self)->u32{0}
    fn is_related(&self)->bool{self.related.is_some()}
    fn is_popup(&self)->bool{self.related.is_some_and(|r|r.popup)}
    fn in_title(&self,x:i32,y:i32)->bool{x>=self.cx&&x<self.cx+self.sw&&y>=self.cy-self.title_h&&y<self.cy}
    fn in_close(&self,_x:i32,_y:i32,_:&dunit_style::shell::Visuals)->bool{false}
    fn in_min(&self,_x:i32,_y:i32,_:&dunit_style::shell::Visuals)->bool{false}
    fn in_max(&self,_x:i32,_y:i32,_:&dunit_style::shell::Visuals)->bool{false}
    fn contains(&self,x:i32,y:i32)->bool{x>=self.cx&&x<self.cx+self.sw&&y>=self.cy-self.title_h&&y<self.cy+self.sh}
}
mod window_effects {
    pub struct Effects;
    impl Effects { pub fn input_geometry(&self,w:&super::Win,_:u64)->super::Win{w.clone()} pub fn covers(&self,_:u32,_:u64)->bool{false} }
}
struct Insets{left:i32,right:i32,top:i32,bottom:i32}
struct Theme;
struct Effects;
struct ClientState;
fn request_window_close(_: &mut Server,_:&mut [ClientState],_:&Win){}
mod window_painter {
    use super::*;
    pub fn accepts_point(_: &window_effects::Effects,w:&Win,_:u64,_:&Theme,_:&Effects,x:i32,y:i32,_:bool)->bool{w.contains(x,y)}
}
fn top(c:u32,id:u64,x:i32,y:i32,w:i32,h:i32)->Win{
    Win{surface:SurfaceKey::new(c,id),related:None,alive:true,minimized:false,ws:0,cx:x,cy:y,
        sw:w,sh:h,surface_w:w,surface_h:h,title_h:24,border:1}
}
fn child(c:u32,id:u64,parent:u64,role:u32,x:i32,y:i32,w:i32,h:i32)->Win{
    let mut win=top(c,id,0,0,w,h);
    win.related=Relation::new(c,SurfaceRelation{role,parent,x,y});
    if role==ROLE_POPUP {win.title_h=0;win.border=0;}
    win
}
fn sync(wins:&mut[Win],z:&mut Vec<usize>) {
    related_surface::sync(wins,z,&window_effects::Effects,0,800,600,&Insets{left:10,right:10,top:26,bottom:40})
}
#[test]
fn popup_parent_motion_and_workspace_are_inherited(){
    let mut w=vec![top(1,1,100,100,400,300),child(1,3,1,ROLE_POPUP,96,70,200,130)];
    let mut z=vec![0,1];sync(&mut w,&mut z);
    assert_eq!((w[1].cx,w[1].cy),(196,170));
    w[0].cx+=120;w[0].cy+=70;w[0].ws=2;sync(&mut w,&mut z);
    assert_eq!((w[1].cx,w[1].cy,w[1].ws),(316,240,2));
    assert!(related_surface::visible(&w,1,2));
    assert!(!related_surface::visible(&w,1,0));
}
#[test]
fn nested_child_inherits_parent_hidden_before_and_after_scene_sync(){
    let mut w=vec![top(1,1,100,100,400,300),child(1,3,1,ROLE_TRANSIENT,30,40,150,100),child(1,5,3,ROLE_POPUP,12,16,80,40)];
    let mut z=vec![0,1,2];sync(&mut w,&mut z);
    assert_eq!((w[2].cx,w[2].cy),(142,156));
    w[0].minimized=true;
    assert!(!related_surface::visible(&w,2,0));
    sync(&mut w,&mut z);assert!(w[1].minimized&&w[2].minimized);
    w[0].minimized=false;sync(&mut w,&mut z);assert!(related_surface::visible(&w,2,0));
    w[0].alive=false;assert!(!related_surface::visible(&w,2,0));
}
#[test]
fn raise_group_preserves_ancestor_order_and_unrelated_surface(){
    let mut w=vec![top(1,1,100,100,400,300),child(1,3,1,ROLE_POPUP,30,40,150,100),
        top(2,1,150,120,400,300),child(1,5,3,ROLE_POPUP,10,10,80,40)];
    let mut z=vec![0,1,3,2];sync(&mut w,&mut z);assert_eq!(z,[0,1,3,2]);
    // Raising parent raises the whole group, no descendant below parent.
    z.retain(|&i|i!=0);z.push(0);sync(&mut w,&mut z);assert_eq!(z,[2,0,1,3]);
    // A close of ancestor targets highest live descendant, not the unrelated surface.
    assert_eq!(related_surface::close_target(&w,&z,0),3);
    w[3].alive=false;assert_eq!(related_surface::close_target(&w,&z,0),1);
    w[1].alive=false;assert_eq!(related_surface::close_target(&w,&z,0),0);
}
#[test]
fn popup_clamps_and_scales_to_real_workarea(){
    let mut w=vec![top(1,1,680,480,100,80),child(1,3,1,ROLE_POPUP,96,70,250,130)];
    let mut z=vec![0,1];sync(&mut w,&mut z);
    assert_eq!((w[1].cx,w[1].cy,w[1].sw,w[1].sh),(540,430,250,130));
    w[1].surface_w=1024;w[1].surface_h=768;sync(&mut w,&mut z);
    assert_eq!((w[1].cx,w[1].cy,w[1].sw,w[1].sh),(10,26,780,534));
    assert_eq!((w[1].surface_w,w[1].surface_h),(1024,768));
}
#[test]
fn unrelated_numeric_object_does_not_replace_missing_parent(){
    let mut w=vec![top(2,1,100,100,400,300),child(1,3,1,ROLE_POPUP,30,40,150,100)];
    let mut z=vec![0,1];sync(&mut w,&mut z);
    assert!(w[1].minimized);
    assert!(!related_surface::visible(&w,1,0));
}
#[test]
fn foreground_group_owns_popup_and_root_cycle_cannot_be_undone(){
    let mut w=vec![top(1,1,100,100,400,300),child(1,3,1,ROLE_POPUP,30,40,150,100),top(2,1,150,120,400,300)];
    let mut z=vec![2,0,1];sync(&mut w,&mut z);
    assert_eq!(related_surface::active_popup(&w,&z,0),Some(1));
    // Native FocusCycle rotates only root slots. Child must be regrouped
    // underneath its root before the next keyboard event.
    z.swap(0,1);
    related_surface::reorder_after_root_cycle(&w,&mut z);
    assert_eq!(z,[0,1,2]);
    assert_eq!(related_surface::active_popup(&w,&z,0),None);
    sync(&mut w,&mut z);assert_eq!(z,[0,1,2]);
    // Raising the underlying parent group restores its popup policy.
    z.retain(|&i|i!=0);z.push(0);sync(&mut w,&mut z);
    assert_eq!(z,[2,0,1]);
    assert_eq!(related_surface::active_popup(&w,&z,0),Some(1));
}


#[test]
fn explicit_window_modal_scope_survives_sibling_and_peer_input() {
    let mut w=vec![top(1,1,100,100,400,300),top(1,3,200,100,400,300),
        top(2,1,300,100,400,300),child(1,5,1,ROLE_WINDOW_MODAL,30,40,150,100),
        child(1,7,5,ROLE_POPUP,10,10,80,40)];
    let mut z=vec![0,3,4,1,2];sync(&mut w,&mut z);
    assert_eq!(related_surface::modal_blocker(&w,&z,0),Some(3));
    for i in [1,2,3,4] {assert_eq!(related_surface::modal_blocker(&w,&z,i),None);}
    w[0].minimized=true;sync(&mut w,&mut z);
    assert_eq!(related_surface::modal_blocker(&w,&z,0),None);
}
#[test]
fn app_modal_blocks_only_connection_and_keeps_modal_group_above_own_sibling() {
    let mut w=vec![top(1,1,100,100,400,300),top(1,3,200,100,400,300),
        top(2,1,300,100,400,300),child(1,5,1,ROLE_APPLICATION_MODAL,30,40,150,100),
        child(1,7,5,ROLE_POPUP,10,10,80,40)];
    let mut z=vec![0,3,4,1,2];sync(&mut w,&mut z);
    assert_eq!(related_surface::modal_blocker(&w,&z,0),Some(3));
    assert_eq!(related_surface::modal_blocker(&w,&z,1),Some(3));
    for i in [2,3,4] {assert_eq!(related_surface::modal_blocker(&w,&z,i),None);}
    assert_eq!(z,[1,0,3,4,2]);
    w[1].ws=1;sync(&mut w,&mut z);
    assert_eq!(related_surface::modal_blocker(&w,&z,1),Some(3));
    assert!(!related_surface::visible(&w,3,1));
    assert_eq!(related_surface::keyboard_target(&w,&z,1,1),None);
    w[3].alive=false;sync(&mut w,&mut z);
    assert_eq!(related_surface::modal_blocker(&w,&z,1),None);
}
#[test]
fn nested_window_modal_blocks_ancestor_modal_only_inside_active_app_scope(){
    let mut w=vec![top(1,1,100,100,400,300),top(1,3,200,100,400,300),
        child(1,5,1,ROLE_APPLICATION_MODAL,30,40,150,100),
        child(1,7,5,ROLE_WINDOW_MODAL,10,10,80,40),
        child(1,9,1,ROLE_WINDOW_MODAL,20,20,80,40)];
    let mut z=vec![0,2,3,4,1];sync(&mut w,&mut z);
    assert_eq!(related_surface::modal_blocker(&w,&z,0),Some(2));
    assert_eq!(related_surface::modal_blocker(&w,&z,1),Some(2));
    assert_eq!(related_surface::modal_blocker(&w,&z,2),Some(3));
    assert_eq!(related_surface::modal_blocker(&w,&z,3),None);
    assert_eq!(related_surface::modal_blocker(&w,&z,4),Some(2));
    assert_eq!(z,[1,0,4,2,3]);
    assert_eq!(related_surface::keyboard_target(&w,&z,1,0),Some(3));
    assert_eq!(related_surface::keyboard_target(&w,&z,0,0),Some(3));
}


#[test]
fn focus_cycle_skips_application_modal_blocked_sibling_in_both_directions(){
    // [X,S,P,M] = unrelated X, blocked same-app sibling S, owner P, modal M.
    let mut w=vec![top(2,1,100,100,400,300),top(1,3,200,100,400,300),
        top(1,1,300,100,400,300),child(1,5,1,ROLE_APPLICATION_MODAL,30,40,150,100)];
    for direction in [policy::Direction::Next,policy::Direction::Prev]{
        let mut z=vec![0,1,2,3];sync(&mut w,&mut z);
        assert_eq!(z,[0,1,2,3]);
        assert_eq!(related_surface::keyboard_target(&w,&z,*z.last().unwrap(),0),Some(3));
        for expected in [0,2,0,2]{
            let eligible:Vec<bool>=(0..w.len()).map(|i|related_surface::focus_cycle_eligible(&w,&z,i,0)).collect();
            assert_eq!(eligible,[true,false,true,false]);
            assert_eq!(window_navigation::cycle_focus(&mut z,&eligible,direction),Some(expected));
            related_surface::reorder_after_root_cycle(&w,&mut z);
            sync(&mut w,&mut z);
            let actual=related_surface::keyboard_target(&w,&z,*z.last().unwrap(),0);
            assert_eq!(actual,Some(if expected==0{0}else{3}));
        }
    }
    w[3].alive=false;let mut z=vec![0,1,2,3];sync(&mut w,&mut z);
    assert!(related_surface::focus_cycle_eligible(&w,&z,1,0));
}
