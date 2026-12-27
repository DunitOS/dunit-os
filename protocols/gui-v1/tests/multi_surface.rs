mod common;
use common::*;
use gui_protocol_v1::control::{Input, IN_KEY};
use gui_protocol_v1::server::{ConnId, Server, SurfaceRelation};
use gui_protocol_v1::{ErrorCode, Event, Header, Opcode, Rect, Request};
use gui_protocol_v1::wire::*;

const MULTI: u64 = FEATURE_MULTI_SURFACE_V1;
const RELATED: u64 = FEATURE_RELATED_SURFACE_V1;
const LEGACY: u64 = FEATURE_INPUT_LIFECYCLE | FEATURE_POINTER_MODE | FEATURE_DATA_TRANSFER;
fn hello_with(s: &mut Server, offered: u64, required: u64) -> (ConnId, Vec<Vec<u8>>) {
    let c = s.connect().unwrap();
    let replies = s.deliver(c, &Request::Hello {
        min_minor: 0, max_minor: 0, offered_features: offered, required_features: required,
    }.encode(0, 1), None);
    (c, replies)
}
fn packet_event(bytes: &[u8]) -> (u64, Event) {
    let h = Header::decode(bytes).unwrap();
    (h.object, Event::decode(Opcode::from_u16(h.opcode_raw).unwrap(), &bytes[HEADER_LEN..]).unwrap())
}
fn send(s: &mut Server, c: ConnId, serial: &mut u64, id: u64, r: Request, cap: Option<u64>) -> Vec<Vec<u8>> {
    *serial += 1;
    s.deliver(c, &r.encode(id, *serial), cap)
}
fn ok(out: &[Vec<u8>]) {
    assert!(matches!(packet_event(out.first().unwrap()).1, Event::Result{..}));
}
fn err(out: Vec<Vec<u8>>, code: ErrorCode) {
    assert_eq!(error_of(&out[0]), (code.code(),0));
}
fn top() -> Request { Request::CreateSurface { role: ROLE_TOPLEVEL, width: 16, height: 16,format: FORMAT_XRGB8888 } }
fn child(parent:u64) -> Request { Request::CreateRelatedSurface { role: ROLE_POPUP, parent, width:16,height:16,format:FORMAT_XRGB8888,x:-5,y:8 } }
fn setup() -> (Server, ConnId, u64) {
    let mut s=Server::new();
    s.enable_surface_extensions(true,true);
    let (c,out)=hello_with(&mut s,MULTI|RELATED,MULTI|RELATED);
    assert_eq!(s.negotiated_features(c),Some(MULTI|RELATED));
    assert_eq!(out.len(),1);
    (s,c,1)
}
fn new_surface(s:&mut Server,c:ConnId,serial:&mut u64,id:u64,req:Request)->u64 {
    let out=send(s,c,serial,id,req,None);
    ok(&out);
    assert!(matches!(packet_event(&out[1]),(i,Event::Configure{..}) if i==id));
    Header::decode(&out[1]).unwrap().serial
}
fn prepare_map(s:&mut Server,c:ConnId,serial:&mut u64,id:u64,buf:u64,cfg:u64) {
    ok(&send(s,c,serial,id,Request::AckConfigure{configure:cfg},None));
    ok(&send(s,c,serial,buf,Request::ImportBuffer{width:16,height:16,stride:64,format:FORMAT_XRGB8888,offset:0},Some(1024)));
    ok(&send(s,c,serial,id,Request::AttachBuffer{buffer:buf,damage:vec![]},None));
}
fn commit_req(cfg:u64)->Request { Request::Commit{configure:cfg,frame_callback:0} }

#[test]
fn opt_in_and_legacy_negotiation() {
    let mut s=Server::new();
    let (c,old)=hello_with(&mut s,LEGACY,0);
    assert_eq!(s.negotiated_features(c),Some(LEGACY));
    let (c,optional)=hello_with(&mut s,LEGACY|MULTI|RELATED,0);
    assert_eq!(s.negotiated_features(c),Some(LEGACY));
    // Apart from assigned client ID, response to an unknown optional bit is identical.
    assert_eq!(&old[0][48..],&optional[0][48..]);
    let (_,required)=hello_with(&mut s,MULTI,MULTI);
    assert_eq!(error_of(&required[0]),(ErrorCode::Unsupported.code(),1));
    s.enable_surface_extensions(false,true);
    let (c,_)=hello_with(&mut s,MULTI|RELATED,0);
    assert_eq!(s.negotiated_features(c),Some(0));
    s.enable_surface_extensions(true,false);
    let (c,_)=hello_with(&mut s,MULTI|RELATED|LEGACY,0);
    assert_eq!(s.negotiated_features(c),Some(MULTI));
    s.enable_surface_extensions(true,true);
    let (c,_)=hello_with(&mut s,RELATED,0);
    assert_eq!(s.negotiated_features(c),Some(0));
    let (c,_)=hello_with(&mut s,MULTI|RELATED|LEGACY,FEATURE_INPUT_LIFECYCLE);
    assert_eq!(s.negotiated_features(c),Some(LEGACY));
    let (_,bad)=hello_with(&mut s,MULTI|LEGACY,MULTI|FEATURE_INPUT_LIFECYCLE);
    assert_eq!(error_of(&bad[0]),(ErrorCode::Unsupported.code(),1));
}
#[test]
fn related_requires_negotiation_and_preserves_legacy_top_level() {
    let mut s=Server::new();
    let c=active_conn(&mut s);
    let mut ser=1;
    new_surface(&mut s,c,&mut ser,1,top());
    err(send(&mut s,c,&mut ser,2,child(1),None),ErrorCode::Unsupported);
    new_surface(&mut s,c,&mut ser,2,top()); // legacy pure headless already supported 2
    assert_eq!(s.surface_relation(c,2),None);
}
#[test]
fn exact_wire_sizes_and_reserved_words() {
    let req=child(1);
    let bytes=req.encode(2,2);
    assert_eq!(bytes.len(),HEADER_LEN+40);
    assert_eq!(Request::decode(Opcode::CreateRelatedSurface,&bytes[HEADER_LEN..]),Ok(req));
    for len in 0..40 { assert!(Request::decode(Opcode::CreateRelatedSurface,&bytes[HEADER_LEN..HEADER_LEN+len]).is_err()); }
    let mut trailing=bytes[HEADER_LEN..].to_vec(); trailing.push(0);
    assert!(Request::decode(Opcode::CreateRelatedSurface,&trailing).is_err());
    for off in [4,36] {
        let mut b=bytes[HEADER_LEN..].to_vec(); b[off]=1;
        assert_eq!(Request::decode(Opcode::CreateRelatedSurface,&b).unwrap_err().code,ErrorCode::Malformed);
    }
    let info=SurfaceGeometry{content:Rect{x:-20,y:12,w:16,h:16},scale_milli:1000,mapped:false};
    let ev=Event::SurfaceGeometry(info);
    let bytes=ev.encode(1,2);
    assert_eq!(bytes.len(),HEADER_LEN+32);
    assert_eq!(packet_event(&bytes),(1,ev));
    for len in 0..32 { assert!(Event::decode(Opcode::SurfaceGeometry,&bytes[HEADER_LEN..HEADER_LEN+len]).is_err()); }
    for off in [0,24,28] {
        let mut b=bytes[HEADER_LEN..].to_vec(); b[off]=2;
        assert!(Event::decode(Opcode::SurfaceGeometry,&b).is_err());
    }
}
#[test]
fn relation_is_local_immutable_and_bounded() {
    let (mut s,c,mut ser)=setup();
    let (foreign,_) = hello_with(&mut s,MULTI|RELATED,0);
    let mut other_ser=1;
    new_surface(&mut s,foreign,&mut other_ser,50,top());
    err(send(&mut s,c,&mut ser,1,child(50),None),ErrorCode::StaleObject);
    new_surface(&mut s,c,&mut ser,1,top());
    ok(&send(&mut s,c,&mut ser,2,Request::ImportBuffer{width:16,height:16,stride:64,format:FORMAT_XRGB8888,offset:0},Some(1024)));
    err(send(&mut s,c,&mut ser,3,child(2),None),ErrorCode::WrongObjectType);
    let invalid=Request::CreateRelatedSurface{role:ROLE_POPUP,parent:1,width:16,height:16,format:FORMAT_XRGB8888,x:i32::MAX,y:0};
    err(send(&mut s,c,&mut ser,3,invalid,None),ErrorCode::BadValue);
    new_surface(&mut s,c,&mut ser,3,child(1));
    assert_eq!(s.surface_relation(c,3),Some(SurfaceRelation{role:ROLE_POPUP,parent:1,x:-5,y:8}));
    assert_eq!(s.surface_relation(foreign,3),None);
    err(send(&mut s,c,&mut ser,1,Request::DestroySurface,None),ErrorCode::Busy);
    ok(&send(&mut s,c,&mut ser,3,Request::DestroySurface,None));
    ok(&send(&mut s,c,&mut ser,1,Request::DestroySurface,None));
    err(send(&mut s,c,&mut ser,4,child(1),None),ErrorCode::StaleObject);
    new_surface(&mut s,c,&mut ser,4,top());
    for depth in 1..=MAX_RELATED_DEPTH as u64 {new_surface(&mut s,c,&mut ser,4+depth,child(3+depth));}
    err(send(&mut s,c,&mut ser,5+MAX_RELATED_DEPTH as u64,child(4+MAX_RELATED_DEPTH as u64),None),ErrorCode::LimitExceeded);
    s.disconnect_peer(c);
    assert_eq!(s.surface_relation(c,5),None);
    assert_eq!(s.negotiated_features(foreign),Some(MULTI|RELATED));
}
#[test]
fn independent_surfaces_route_real_events_and_frames() {
    let (mut s,c,mut ser)=setup();
    let a=new_surface(&mut s,c,&mut ser,1,top());
    let b=new_surface(&mut s,c,&mut ser,2,top());
    prepare_map(&mut s,c,&mut ser,1,3,a);
    prepare_map(&mut s,c,&mut ser,2,4,b);
    ok(&send(&mut s,c,&mut ser,1,commit_req(a),None));
    ok(&send(&mut s,c,&mut ser,2,commit_req(b),None));
    assert_eq!(s.frame(c,1).unwrap().buffer,3);
    assert_eq!(s.frame(c,2).unwrap().buffer,4);
    let out=s.set_pointer_focus(Some((c,1)),4,5);
    assert_eq!(packet_event(&out[0].1),(1,Event::PointerEnter{x:4,y:5}));
    let out=s.set_pointer_focus(Some((c,2)),2,3);
    assert_eq!(packet_event(&out[0].1),(1,Event::PointerLeave));
    assert_eq!(packet_event(&out[1].1),(2,Event::PointerEnter{x:2,y:3}));
    let out=s.pointer_motion(9,8);
    assert!(matches!(packet_event(&out[0].1),(2,Event::PointerMotion{x:9,y:8,..})));
    let out=s.set_keyboard_focus(Some((c,2)),0);
    assert!(matches!(packet_event(&out[0].1),(2,Event::KeyEnter{..})));
    let out=s.key(4,true,0,false);
    assert!(matches!(packet_event(&out[0].1),(2,Event::Key{usage:4,..})));
    assert_eq!(packet_event(&s.surface_close_packet(c,1).unwrap()),(1,Event::RequestClose));
    assert!(s.surface_close_packet(c,99).is_none());
    let inp=Input{kind:IN_KEY,x:4,y:0,value:0};
    assert!(inp.encode_for_features(MULTI).is_none());
    assert!(Input::decode_for_features(&inp.encode(),MULTI).is_none());
    assert!(inp.encode_for_features(LEGACY).is_some());
}
#[test]
fn related_mapping_obeys_parent_lifetime_and_measured_geometry() {
    let (mut s,c,mut ser)=setup();
    let a=new_surface(&mut s,c,&mut ser,1,top());
    let b=new_surface(&mut s,c,&mut ser,2,child(1));
    prepare_map(&mut s,c,&mut ser,1,3,a);
    prepare_map(&mut s,c,&mut ser,2,4,b);
    err(send(&mut s,c,&mut ser,2,commit_req(b),None),ErrorCode::BadState);
    ok(&send(&mut s,c,&mut ser,1,commit_req(a),None));
    ok(&send(&mut s,c,&mut ser,2,commit_req(b),None));
    let info=SurfaceGeometry{content:Rect{x:410,y:206,w:16,h:16},scale_milli:1000,mapped:true};
    assert_eq!(packet_event(&s.surface_geometry_packet(c,2,info).unwrap().unwrap()),(2,Event::SurfaceGeometry(info)));
    assert_eq!(s.surface_geometry_packet(c,2,SurfaceGeometry{mapped:false,..info}),Err(ErrorCode::BadValue));
    assert_eq!(s.surface_geometry_packet(c,2,SurfaceGeometry{content:Rect{x:i32::MAX,..info.content},..info}),Err(ErrorCode::BadValue));
    assert_eq!(s.surface_geometry_packet(c,99,info),Err(ErrorCode::StaleObject));
    ok(&send(&mut s,c,&mut ser,1,Request::AttachBuffer{buffer:0,damage:vec![]},None));
    err(send(&mut s,c,&mut ser,1,commit_req(a),None),ErrorCode::Busy);
    ok(&send(&mut s,c,&mut ser,2,Request::AttachBuffer{buffer:0,damage:vec![]},None));
    ok(&send(&mut s,c,&mut ser,2,commit_req(b),None));
    ok(&send(&mut s,c,&mut ser,1,commit_req(a),None));
    assert!(s.frame(c,1).is_none());
    assert!(s.frame(c,2).is_none());
    // Geometry is an event only: client attempts to inject it are rejected.
    ser+=1;
    let out=s.deliver(c,&Event::SurfaceGeometry(info).encode(2,ser),None);
    assert_eq!(error_of(&out[0]),(ErrorCode::BadOpcode.code(),1));
}
#[test]
fn shared_surface_quota_and_geometry_feature_gate() {
    let (mut s,c,mut ser)=setup();
    new_surface(&mut s,c,&mut ser,1,top());
    // One top-level plus 63 children consumes the same bounded global
    // per-connection surface quota, not an additional popup quota.
    for id in 2..=64 { new_surface(&mut s,c,&mut ser,id,child(1)); }
    err(send(&mut s,c,&mut ser,65,top(),None),ErrorCode::LimitExceeded);
    err(send(&mut s,c,&mut ser,65,child(1),None),ErrorCode::LimitExceeded);
    ok(&send(&mut s,c,&mut ser,64,Request::DestroySurface,None));
    new_surface(&mut s,c,&mut ser,65,child(1));
    let (old,_)=hello_with(&mut s,LEGACY,0);
    let mut old_ser=1;
    new_surface(&mut s,old,&mut old_ser,1,top());
    let info=SurfaceGeometry{content:Rect{x:5,y:5,w:16,h:16},scale_milli:1000,mapped:false};
    assert_eq!(s.surface_geometry_packet(old,1,info),Ok(None));
    assert!(s.surface_close_packet(old,1).is_none());
}

#[test]
fn configured_live_surface_admission_reuses_released_slots() {
    let mut s=Server::new();
    assert!(s.configure_surface_admission(1,2,3));
    s.enable_surface_extensions(true,false);
    let (a,_)=hello_with(&mut s,MULTI,MULTI);
    let (b,_)=hello_with(&mut s,LEGACY,0);
    assert!(!s.configure_surface_admission(2,2,4));
    let (mut sa,mut sb)=(1,1);
    new_surface(&mut s,a,&mut sa,1,top());
    new_surface(&mut s,a,&mut sa,2,top());
    err(send(&mut s,a,&mut sa,3,top(),None),ErrorCode::LimitExceeded);
    new_surface(&mut s,b,&mut sb,1,top());
    err(send(&mut s,b,&mut sb,2,top(),None),ErrorCode::LimitExceeded);
    let (c,_)=hello_with(&mut s,MULTI,MULTI);
    let mut sc=1;
    err(send(&mut s,c,&mut sc,1,top(),None),ErrorCode::LimitExceeded);
    ok(&send(&mut s,a,&mut sa,1,Request::DestroySurface,None));
    new_surface(&mut s,c,&mut sc,1,top());
    s.disconnect_peer(b);
    new_surface(&mut s,a,&mut sa,3,top());
}

#[test]
fn configured_live_backing_admission_tracks_import_lifetime() {
    let mut s=Server::new();
    assert!(s.configure_surface_admission(1,4,32));
    s.enable_surface_extensions(true,false);
    let (a,_)=hello_with(&mut s,MULTI,MULTI);
    let (b,_)=hello_with(&mut s,MULTI,MULTI);
    let (c,_)=hello_with(&mut s,MULTI,MULTI);
    let (mut sa,mut sb,mut sc)=(1,1,1);
    let large=64*1024*1024;
    let import=||Request::ImportBuffer{width:16,height:16,stride:64,format:FORMAT_XRGB8888,offset:0};
    ok(&send(&mut s,a,&mut sa,1,import(),Some(large)));
    err(send(&mut s,a,&mut sa,2,import(),Some(1024)),ErrorCode::LimitExceeded);
    ok(&send(&mut s,b,&mut sb,1,import(),Some(large)));
    err(send(&mut s,c,&mut sc,1,import(),Some(1024)),ErrorCode::LimitExceeded);
    ok(&send(&mut s,a,&mut sa,1,Request::DestroyBuffer,None));
    ok(&send(&mut s,c,&mut sc,1,import(),Some(large)));
}

#[test]
fn normal_pointer_reset_cancels_the_model_grab() {
    let (mut s,c,mut ser)=setup();
    let cfg=new_surface(&mut s,c,&mut ser,1,top());
    prepare_map(&mut s,c,&mut ser,1,2,cfg);
    ok(&send(&mut s,c,&mut ser,1,commit_req(cfg),None));
    let cfg_b=new_surface(&mut s,c,&mut ser,3,top());
    prepare_map(&mut s,c,&mut ser,3,4,cfg_b);
    ok(&send(&mut s,c,&mut ser,3,commit_req(cfg_b),None));
    s.set_pointer_focus(Some((c,1)),0,0);
    s.pointer_button(2,true);
    assert_eq!(s.pointer_grab(),Some((c,1)));
    assert!(s.set_pointer_focus(Some((c,3)),100,100).is_empty());
    let leave=s.cancel_pointer_focus();
    assert_eq!(leave.len(),1);
    assert_eq!(packet_event(&leave[0].1),(1,Event::PointerLeave));
    assert_eq!(s.pointer_grab(),None);
    let enter=s.set_pointer_focus(Some((c,3)),100,100);
    assert_eq!(packet_event(&enter[0].1),(3,Event::PointerEnter{x:100,y:100}));
    assert!(s.pointer_button(2,false).is_empty());
}

#[test]
fn explicit_modal_profile_depends_on_related_and_multi() {
    let modal=FEATURE_MODAL_SURFACE_V1;
    let mut s=Server::new();
    assert!(!s.enable_modal_surface(true));
    s.enable_surface_extensions(true,true);
    assert!(s.enable_modal_surface(true));
    let (a,_)=hello_with(&mut s,MULTI|RELATED|modal,MULTI);
    assert_eq!(s.negotiated_features(a),Some(MULTI|RELATED|modal));
    let (b,_)=hello_with(&mut s,MULTI|modal,MULTI);
    assert_eq!(s.negotiated_features(b),Some(MULTI));
    let (c,_)=hello_with(&mut s,RELATED|modal,0);
    assert_eq!(s.negotiated_features(c),Some(0));
    let (d,_)=hello_with(&mut s,MULTI|RELATED|modal|LEGACY,LEGACY);
    assert_eq!(s.negotiated_features(d),Some(LEGACY));
    assert!(!s.enable_modal_surface(false));
}
#[test]
fn negotiated_modal_roles_are_immutable_related_objects_and_child_first() {
    let mut s=Server::new();
    s.enable_surface_extensions(true,true);
    assert!(s.enable_modal_surface(true));
    let (c,_)=hello_with(&mut s,MULTI|RELATED|FEATURE_MODAL_SURFACE_V1,MULTI|RELATED|FEATURE_MODAL_SURFACE_V1);
    let mut serial=1;
    new_surface(&mut s,c,&mut serial,1,top());
    for (id,role) in [(2,ROLE_WINDOW_MODAL),(3,ROLE_APPLICATION_MODAL)] {
        new_surface(&mut s,c,&mut serial,id,Request::CreateRelatedSurface{role,parent:1,width:16,height:16,format:FORMAT_XRGB8888,x:2,y:4});
        assert_eq!(s.surface_relation(c,id),Some(SurfaceRelation{role,parent:1,x:2,y:4}));
    }
    err(send(&mut s,c,&mut serial,1,Request::DestroySurface,None),ErrorCode::Busy);
    ok(&send(&mut s,c,&mut serial,3,Request::DestroySurface,None));
    ok(&send(&mut s,c,&mut serial,2,Request::DestroySurface,None));
    ok(&send(&mut s,c,&mut serial,1,Request::DestroySurface,None));
    let (legacy,_)=hello_with(&mut s,MULTI|RELATED,MULTI|RELATED);
    let mut ser=1;
    new_surface(&mut s,legacy,&mut ser,1,top());
    new_surface(&mut s,legacy,&mut ser,2,child(1));
    // The old profile may still use ordinary related roles unchanged.
    assert_eq!(s.surface_relation(legacy,2).unwrap().role,ROLE_POPUP);
}

#[test]
fn scoped_clipboard_negotiates_only_with_multi_and_preserves_legacy() {
    let scoped=FEATURE_SCOPED_TEXT_CLIPBOARD_V1;
    let mut s=Server::new();
    assert!(!s.enable_scoped_text_clipboard(true));
    s.enable_surface_extensions(true,true);
    assert!(s.enable_scoped_text_clipboard(true));
    let (a,_)=hello_with(&mut s,MULTI|scoped,MULTI);
    assert_eq!(s.negotiated_features(a),Some(MULTI|scoped));
    let (b,_)=hello_with(&mut s,scoped,0);
    assert_eq!(s.negotiated_features(b),Some(0));
    let (c,_)=hello_with(&mut s,MULTI|scoped|LEGACY,LEGACY);
    assert_eq!(s.negotiated_features(c),Some(LEGACY));
    let (d,_)=hello_with(&mut s,MULTI|RELATED,MULTI);
    assert_eq!(s.negotiated_features(d),Some(MULTI|RELATED));
}
#[test]
fn scoped_text_normal_copy_paste_connection_owner_and_empty_lifetime() {
    let f=MULTI|FEATURE_SCOPED_TEXT_CLIPBOARD_V1;
    let mut s=Server::new();s.enable_surface_extensions(true,false);
    assert!(s.enable_scoped_text_clipboard(true));
    let (a,_)=hello_with(&mut s,f,f);let (b,_)=hello_with(&mut s,f,f);
    let mut aa=1;let mut bb=1;
    for (c,serial,id,buf) in [(a,&mut aa,1,2),(b,&mut bb,1,2)] {
        let cfg=new_surface(&mut s,c,serial,id,top());
        prepare_map(&mut s,c,serial,id,buf,cfg);
        ok(&send(&mut s,c,serial,id,commit_req(cfg),None));
    }
    s.set_keyboard_focus(Some((a,1)),0);
    let text="é".repeat(MAX_CLIPBOARD_TEXT_BYTES/2);
    ok(&send(&mut s,a,&mut aa,1,Request::SetClipboardText(text.clone()),None));
    // Ordinary focus change to another connection, same graphical seat.
    s.set_keyboard_focus(Some((b,1)),0);
    let out=send(&mut s,b,&mut bb,1,Request::GetClipboardText,None);
    assert_eq!(packet_event(&out[0]),(1,Event::ClipboardText{request:bb,text:Some(text)}));
    ok(&send(&mut s,a,&mut aa,0,Request::Disconnect,None));
    let out=send(&mut s,b,&mut bb,1,Request::GetClipboardText,None);
    assert_eq!(packet_event(&out[0]),(1,Event::ClipboardText{request:bb,text:None}));
    // Empty text explicitly clears a selection published by a focused app.
    ok(&send(&mut s,b,&mut bb,1,Request::SetClipboardText("new".into()),None));
    ok(&send(&mut s,b,&mut bb,1,Request::SetClipboardText(String::new()),None));
    let out=send(&mut s,b,&mut bb,1,Request::GetClipboardText,None);
    assert_eq!(packet_event(&out[0]),(1,Event::ClipboardText{request:bb,text:None}));
}
