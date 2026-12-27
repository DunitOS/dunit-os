use gui_protocol_v1::{Event, Header, Opcode, Rect, Request};
use gui_protocol_v1::server::Server;
use gui_protocol_v1::wire::{ScreenInfo, FEATURE_SCREEN_INFO_V1, HEADER_LEN, ErrorCode};

fn sample() -> ScreenInfo {
    ScreenInfo {
        screen: Rect { x: 0, y: 0, w: 1920, h: 1080 },
        work_area: Rect { x: 12, y: 26, w: 1908, h: 986 },
        scale_milli: 1000,
    }
}
fn hello(offered_features: u64, required_features: u64) -> Vec<u8> {
    Request::Hello { min_minor: 0, max_minor: 0, offered_features, required_features }.encode(0,1)
}
fn decode(packet: &[u8]) -> (Header, Event) {
    let h = Header::decode(packet).unwrap();
    let event = Event::decode(Opcode::from_u16(h.opcode_raw).unwrap(), &packet[HEADER_LEN..]).unwrap();
    (h,event)
}

#[test]
fn screen_info_is_available_before_create_and_legacy_gets_none() {
    let mut server = Server::new();
    let info = sample();
    assert_eq!(server.set_screen_info(info), Ok(()));
    let legacy = server.connect().unwrap();
    let client = server.connect().unwrap();
    let pending = server.connect().unwrap();
    let legacy_packets = server.deliver(legacy, &hello(0,0), None);
    assert_eq!(legacy_packets.len(),1);
    let initial = server.deliver(client,&hello(FEATURE_SCREEN_INFO_V1, FEATURE_SCREEN_INFO_V1),None);
    assert_eq!(initial.len(),2);
    assert!(matches!(decode(&initial[0]).1,Event::Welcome {features: FEATURE_SCREEN_INFO_V1,..}));
    let (h,event)=decode(&initial[1]);
    assert_eq!(h.object,0);
    assert_eq!(h.serial,2);
    assert_eq!(event,Event::ScreenInfo(info));
    assert_eq!(initial[1].len(),72);
    assert!(server.screen_info_packet(legacy).is_none());
    assert!(server.screen_info_packet(pending).is_none());

    let changed = ScreenInfo { screen: Rect{x:0,y:0,w:1280,h:720},
        work_area:Rect{x:0,y:44,w:1280,h:616}, scale_milli: 1000 };
    server.set_screen_info(changed).unwrap();
    let update=server.screen_info_packet(client).unwrap();
    assert_eq!(decode(&update).1,Event::ScreenInfo(changed));
    assert_eq!(decode(&update).0.serial,3);
    assert_eq!(decode(&server.screen_info_packet(client).unwrap()).0.serial,4);
    assert!(server.screen_info_packet(legacy).is_none());
    let initial2=server.deliver(pending,&hello(FEATURE_SCREEN_INFO_V1,0),None);
    assert_eq!(decode(&initial2[1]).1,Event::ScreenInfo(changed));
    server.disconnect_peer(client);
    assert!(server.screen_info_packet(client).is_none());
}

#[test]
fn absent_or_invalid_geometry_never_advertises_feature() {
    let mut server=Server::new();
    assert_eq!(server.set_screen_info(ScreenInfo{scale_milli:0,..sample()}),Err(ErrorCode::BadValue));
    let c=server.connect().unwrap();
    let out=server.deliver(c,&hello(FEATURE_SCREEN_INFO_V1,0),None);
    assert_eq!(out.len(),1);
    assert!(matches!(decode(&out[0]).1, Event::Welcome{features:0,..}));
    let c2=server.connect().unwrap();
    let out=server.deliver(c2,&hello(FEATURE_SCREEN_INFO_V1,FEATURE_SCREEN_INFO_V1),None);
    assert!(matches!(decode(&out[0]).1,Event::Error{code:9,fatal:1,..}));
    server.set_screen_info(sample()).unwrap();
    assert!(server.screen_info_packet(c).is_none()); // no mid-session negotiation
    let invalid=ScreenInfo {work_area: Rect{x:i32::MAX,y:i32::MIN,w:u32::MAX,h:0},..sample()};
    assert_eq!(server.set_screen_info(invalid),Err(ErrorCode::BadValue));
    assert_eq!(server.screen_info(),Some(sample()));
}

#[test]
fn strict_payload_version_bounds_and_length() {
    let good = Event::ScreenInfo(sample()).encode(0,1);
    let payload=&good[HEADER_LEN..];
    for n in 0..payload.len() { assert!(Event::decode(Opcode::ScreenInfo,&payload[..n]).is_err()); }
    let mut trailing=payload.to_vec();trailing.push(0);
    assert!(Event::decode(Opcode::ScreenInfo,&trailing).is_err());
    let mut version=payload.to_vec();version[0]=2;
    assert!(Event::decode(Opcode::ScreenInfo,&version).is_err());
    for bad in [
        ScreenInfo{screen:Rect{x:0,y:0,w:0,h:800},..sample()},
        ScreenInfo{screen:Rect{x:0,y:0,w:u32::MAX,h:800},..sample()},
        ScreenInfo{work_area:Rect{x:-1,y:0,w:10,h:10},..sample()},
        ScreenInfo{work_area:Rect{x:1900,y:0,w:21,h:10},..sample()},
        ScreenInfo{scale_milli:8001,..sample()},
    ] {
        let packet=Event::ScreenInfo(bad).encode(0,1);
        assert!(Event::decode(Opcode::ScreenInfo,&packet[HEADER_LEN..]).is_err());
    }
}

#[test]
fn request_direction_does_not_allow_clients_to_publish_geometry() {
    let mut server=Server::new();
    server.set_screen_info(sample()).unwrap();
    let c=server.connect().unwrap();
    server.deliver(c,&hello(FEATURE_SCREEN_INFO_V1,0),None);
    let out=server.deliver(c,&Event::ScreenInfo(ScreenInfo{scale_milli:2000,..sample()}).encode(0,2),None);
    assert!(matches!(decode(&out[0]).1,Event::Error{code:3,fatal:1,..}));
    assert_eq!(server.screen_info(),Some(sample()));
}
