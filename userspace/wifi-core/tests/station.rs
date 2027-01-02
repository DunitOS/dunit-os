use dunit_wifi_core::{
    AccessPoint, Address, Credentials, Error, Event, JoinAck, Link, ScanCache, Security, Ssid,
    Station, MAX_MPDU_BYTES,
};

const STA: Address = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
const OTHER_STA: Address = [0x02, 0x11, 0x22, 0x33, 0x44, 0x56];
const AP: Address = [0x02, 0xaa, 0xbb, 0xcc, 0xdd, 0xee];
const WIRED: Address = [0x02, 0x90, 1, 2, 3, 4];
const BROADCAST: Address = [0xff; 6];
const SSID: &[u8] = b"Dunit-Fi";
const CHANNEL: u8 = 6;
const RSNE: [u8; 22] = [
    48, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];
const SNAP: [u8; 6] = [0xaa, 0xaa, 0x03, 0, 0, 0];
const ARP: [u8; 28] = [
    0, 1, 8, 0, 6, 4, 0, 1, 2, 0x90, 1, 2, 3, 4, 192, 0, 2, 1, 0, 0, 0, 0, 0, 0, 192, 0, 2, 2,
];

fn mpdu(control: u16, a1: Address, a2: Address, a3: Address, body: &[u8]) -> Vec<u8> {
    let mut frame = Vec::new();
    frame.extend_from_slice(&control.to_le_bytes());
    frame.extend_from_slice(&[0, 0]);
    frame.extend_from_slice(&a1);
    frame.extend_from_slice(&a2);
    frame.extend_from_slice(&a3);
    frame.extend_from_slice(&[0x30, 0]);
    frame.extend_from_slice(body);
    frame
}

fn beacon(bssid: Address, name: &[u8], capabilities: u16, extra: &[u8]) -> Vec<u8> {
    let mut body = vec![0; 8];
    body.extend_from_slice(&100u16.to_le_bytes());
    body.extend_from_slice(&capabilities.to_le_bytes());
    body.extend_from_slice(&[0, name.len() as u8]);
    body.extend_from_slice(name);
    body.extend_from_slice(&[1, 4, 0x82, 0x84, 0x8b, 0x96, 3, 1, CHANNEL]);
    body.extend_from_slice(extra);
    mpdu(0x0080, BROADCAST, bssid, bssid, &body)
}

fn selected_ap(secure: bool) -> AccessPoint {
    let (capabilities, extra) = if secure {
        (0x11, &RSNE[..])
    } else {
        (1, &[][..])
    };
    ScanCache::<1>::new()
        .observe(&beacon(AP, SSID, capabilities, extra), CHANNEL, -45, 0)
        .unwrap()
}

fn auth_reply(bssid: Address, status: u16) -> Vec<u8> {
    let [lo, hi] = status.to_le_bytes();
    mpdu(0x00b0, STA, bssid, bssid, &[0, 0, 2, 0, lo, hi])
}

fn assoc_reply(capabilities: u16, aid: u16) -> Vec<u8> {
    let [cap_lo, cap_hi] = capabilities.to_le_bytes();
    let [aid_lo, aid_hi] = aid.to_le_bytes();
    mpdu(0x0010, STA, AP, AP, &[cap_lo, cap_hi, 0, 0, aid_lo, aid_hi])
}

fn downlink(receiver: Address, source: Address, protocol: u16, payload: &[u8]) -> Vec<u8> {
    let mut frame = mpdu(0x0208, receiver, AP, source, &SNAP);
    frame.extend_from_slice(&protocol.to_be_bytes());
    frame.extend_from_slice(payload);
    frame
}

fn ethernet(destination: Address, source: Address) -> Vec<u8> {
    let mut frame = Vec::new();
    frame.extend_from_slice(&destination);
    frame.extend_from_slice(&source);
    frame.extend_from_slice(&0x0806u16.to_be_bytes());
    frame.extend_from_slice(&ARP);
    frame
}

fn assert_forwarded(frame: &[u8], destination: Address) {
    let expected = ethernet(destination, WIRED);
    assert_eq!(&frame[..expected.len()], expected);
    assert_eq!(&frame[expected.len()..60], [0; 18]);
}

#[test]
fn scan_parses_binary_ssids_and_rsn_and_respects_cache_bounds() {
    let raw_name = b"dunit\0\xff";
    assert_eq!(Ssid::new(raw_name).unwrap().as_bytes(), raw_name);
    assert_eq!(Ssid::new(&[0; 33]), Err(Error::Invalid));

    let mut cache = ScanCache::<1>::new();
    let open = beacon(AP, raw_name, 1, &[]);
    let seen = cache.observe(&open, CHANNEL, -72, 10).unwrap();
    assert_eq!(seen.ssid.as_bytes(), raw_name);
    assert_eq!(seen.security, Security::Open);
    assert_eq!(cache.entries(15, 5).count(), 1);
    assert_eq!(cache.entries(16, 5).count(), 0);
    assert_eq!(cache.observe(&open, 11, -70, 20), Err(Error::Invalid));
    assert_eq!(
        cache.observe(&beacon(AP, SSID, 1, &[0, 1, b'x']), CHANNEL, -60, 20),
        Err(Error::Malformed)
    );

    let second_ap = beacon(WIRED, SSID, 0x11, &RSNE);
    let seen = cache.observe(&second_ap, CHANNEL, -50, 20).unwrap();
    assert_eq!(seen.security, Security::Wpa2Personal);
    assert_eq!(cache.entries(20, 20).count(), 1);
    assert_eq!(cache.entries(20, 20).next().unwrap().bssid, WIRED);
    assert_eq!(cache.entries(20, 20).next().unwrap().signal_dbm, -50);

    let mut pmf_required = RSNE;
    pmf_required[20] = 0xc0;
    let seen = cache
        .observe(&beacon(AP, SSID, 0x11, &pmf_required), CHANNEL, -41, 21)
        .unwrap();
    assert_eq!(seen.security, Security::Unsupported);
    assert_eq!(
        Station::new(STA)
            .unwrap()
            .begin(&seen, Credentials::Open, 30, &mut [0; MAX_MPDU_BYTES]),
        Err(Error::Unsupported)
    );
}

#[test]
fn open_association_moves_ethernet_in_both_directions_and_disassociates() {
    let mut station = Station::new(STA).unwrap();
    let mut output = [0; MAX_MPDU_BYTES];
    let ap = selected_ap(false);
    let first = station
        .begin(&ap, Credentials::Open, 0, &mut output)
        .unwrap();
    assert_eq!(first, 30);
    let mut expected = mpdu(0x00b0, AP, STA, AP, &[0, 0, 1, 0, 0, 0]);
    expected[22..24].fill(0);
    assert_eq!(&output[..first], expected);
    let incoming = downlink(STA, WIRED, 0x0806, &ARP);
    assert_eq!(
        station.receive(CHANNEL, &incoming, 1, &mut output),
        Ok(Event::Ignored)
    );
    let out = station
        .receive(CHANNEL, &auth_reply(AP, 0), 2, &mut output)
        .unwrap();
    let Event::Transmit { bytes, join: None } = out else {
        panic!("unexpected event {out:?}")
    };
    assert_eq!(&output[..2], &[0, 0]);
    assert_eq!(&output[4..10], &AP);
    assert_eq!(&output[10..16], &STA);
    assert_eq!(&output[16..22], &AP);
    assert_eq!(&output[28..30], &[0, SSID.len() as u8]);
    assert_eq!(&output[30..30 + SSID.len()], SSID);
    assert!(bytes > 30 + SSID.len());

    let link = station
        .receive(CHANNEL, &assoc_reply(1, 0xc005), 3, &mut output)
        .unwrap();
    let Event::Connected(link) = link else {
        panic!("unexpected event {link:?}")
    };
    assert_eq!(
        link,
        Link {
            bssid: AP,
            channel: CHANNEL,
            association_id: 5,
            security: Security::Open,
        }
    );
    assert_eq!(station.association(), Some(link));
    assert_eq!(station.link(), Some(link));
    let tx = station
        .transmit_ethernet(&ethernet(WIRED, STA), &mut output)
        .unwrap();
    assert_eq!(&output[..2], &[0x08, 0x01]);
    assert_eq!(&output[4..10], &AP);
    assert_eq!(&output[10..16], &STA);
    assert_eq!(&output[16..22], &WIRED);
    assert_eq!(&output[24..30], &SNAP);
    assert_eq!(&output[30..32], &[8, 6]);
    assert_eq!(&output[32..tx], &ARP);

    assert_eq!(
        station.receive(CHANNEL, &incoming, 4, &mut output),
        Ok(Event::Ethernet { bytes: 60 })
    );
    assert_forwarded(&output, STA);
    let mut retry = incoming.clone();
    retry[1] |= 1 << 3;
    assert_eq!(
        station.receive(CHANNEL, &retry, 5, &mut output),
        Ok(Event::Ignored)
    );
    assert_eq!(
        station.receive(
            CHANNEL,
            &downlink(STA, AP, 0x888e, &[2, 3, 0, 0]),
            6,
            &mut output
        ),
        Ok(Event::Ignored)
    );
    let disassoc = mpdu(0x00a0, STA, AP, AP, &[8, 0]);
    assert_eq!(
        station.receive(CHANNEL, &disassoc, 7, &mut output),
        Ok(Event::Disconnected { reason: 8 })
    );
    assert_eq!(station.association(), None);
    assert_eq!(station.link(), None);
    assert_eq!(
        station.transmit_ethernet(&ethernet(WIRED, STA), &mut output),
        Err(Error::State)
    );
}

#[test]
fn wrong_peer_and_channel_cannot_join_and_timeout_discards_pending_auth() {
    let mut station = Station::new(STA).unwrap();
    let mut output = [0; MAX_MPDU_BYTES];
    let ap = selected_ap(false);
    station
        .begin(&ap, Credentials::Open, 1_000, &mut output)
        .unwrap();
    assert_eq!(
        station.receive(CHANNEL, &auth_reply(WIRED, 0), 1_010, &mut output),
        Ok(Event::Ignored)
    );
    assert_eq!(
        station.receive(11, &auth_reply(AP, 0), 1_020, &mut output),
        Ok(Event::Ignored)
    );
    assert_eq!(
        station.receive(CHANNEL, &assoc_reply(1, 0xc007), 1_030, &mut output),
        Ok(Event::Ignored)
    );
    assert_eq!(station.link(), None);
    assert_eq!(station.expire(5_999), Ok(()));
    assert_eq!(station.expire(6_000), Err(Error::Timeout));
    assert_eq!(
        station.receive(CHANNEL, &auth_reply(AP, 0), 6_001, &mut output),
        Ok(Event::Ignored)
    );

    station
        .begin(&ap, Credentials::Open, 6_002, &mut output)
        .unwrap();
    assert_eq!(
        station.receive(CHANNEL, &auth_reply(AP, 13), 6_003, &mut output),
        Err(Error::Rejected(13))
    );
    assert_eq!(station.link(), None);
    station
        .begin(&ap, Credentials::Open, 6_004, &mut output)
        .unwrap();
    assert!(matches!(
        station.receive(CHANNEL, &auth_reply(AP, 0), 6_005, &mut output),
        Ok(Event::Transmit { .. })
    ));
    assert_eq!(
        station.receive(CHANNEL, &assoc_reply(1, 0xc000), 6_006, &mut output),
        Err(Error::Malformed)
    );
    assert_eq!(station.link(), None);
}

#[test]
fn open_association_rejects_a_response_with_privacy_enabled() {
    let mut station = Station::new(STA).unwrap();
    let mut output = [0; MAX_MPDU_BYTES];
    station
        .begin(&selected_ap(false), Credentials::Open, 0, &mut output)
        .unwrap();
    assert!(matches!(
        station.receive(CHANNEL, &auth_reply(AP, 0), 1, &mut output),
        Ok(Event::Transmit { .. })
    ));
    assert_eq!(
        station.receive(CHANNEL, &assoc_reply(0x11, 0xc005), 2, &mut output),
        Err(Error::Unsupported)
    );
    assert_eq!(station.link(), None);
    assert_eq!(
        station.transmit_ethernet(&ethernet(WIRED, STA), &mut output),
        Err(Error::State)
    );
}

// Reference AP packets, response MICs and CCMP payloads generated independently
// with OpenSSL PBKDF2, HMAC-SHA1, RFC 3394 AES Wrap and AES-CCM through Node.js.
// The fixed credentials and nonces belong only to this transcript.
const M3: &str = concat!(
    "020300970213ca001000000000000000024142434445464748494a4b4c4d4e4f",
    "505152535455565758595a5b5c5d5e5f60000000000000000000000000000000",
    "0007000000000000000000000000000000ef6544f2b575ffc824c3129bedb646",
    "980038e4bf17a3ebdfd133c9d9ecc7505749923d1b2cc9a2126937d3962d1a04",
    "147c7baa4b9088a1e7dbaa8f36817503de26a8595853826b29bb9f",
);
const M3_RETRY: &str = concat!(
    "020300970213ca001000000000000000034142434445464748494a4b4c4d4e4f",
    "505152535455565758595a5b5c5d5e5f60000000000000000000000000000000",
    "0007000000000000000000000000000000b2d80cb8f6fbafcc76ed16fc20cade",
    "450038e4bf17a3ebdfd133c9d9ecc7505749923d1b2cc9a2126937d3962d1a04",
    "147c7baa4b9088a1e7dbaa8f36817503de26a8595853826b29bb9f",
);
const OTHER_STA_M3: &str = concat!(
    "020300970213ca001000000000000000024142434445464748494a4b4c4d4e4f",
    "505152535455565758595a5b5c5d5e5f60000000000000000000000000000000",
    "0007000000000000000000000000000000e31132a3d1d88dc80e5afc91a09d3a",
    "6e00388dc219203b921c9bd82da779bfa4640740d3e83703c635903e0f0d09c2",
    "f1f540c7ab004ba368bb671d3929cf137d75b805b90a668f3a6c4a",
);
const AP_DATA_1: &str = concat!(
    "01000020000000009932ccbff4385b6a0496758c1c38eb78cdf229a9902ceaae",
    "eab54f7cdac4d4e2ec1f47b9802056eb3debfd5d",
);
const AP_DATA_2: &str = concat!(
    "0200002000000000e3eaa5d40c8701484e5a96bdc966e2a9a4b498251bdd7291",
    "5c07dad57358a5e5f881411b07c7a6c2085ac592",
);
const AP_GROUP_7: &str = concat!(
    "0700006000000000c6d80bef4790bbae4a1131b2a3c7f62c595610c0385d726f",
    "c64aeb3051a93332da67b84d009d9728bd223568",
);
const AP_GROUP_8: &str = concat!(
    "0800006000000000dbc312a255c5263d89a17a034ad91ae1b359505f5fc22448",
    "740397eb07d6fa6e62ab52e92eb62570b20cb1fc",
);
const STA_DATA_1: &str = concat!(
    "01000020000000002a8eb714c42482435da94f4a4f52b367ca94e0a0f0240d18",
    "5ad748c24cacd70e85c3687df96ae6f1e6241eee",
);
const STA_DATA_2: &str = concat!(
    "02000020000000000c6087beb8bee54257f3171eba2abd04b92ea779ee64e678",
    "c6ce92c067c6fc56dcbfa190a46c9de0402cace5",
);

fn hex(encoded: &str) -> Vec<u8> {
    assert_eq!(encoded.len() % 2, 0);
    encoded
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
        .collect()
}

fn assert_eapol(event: Event, output: &[u8], info: u16, mic: &str) -> Option<JoinAck> {
    let Event::Transmit { bytes, join } = event else {
        panic!("unexpected event {event:?}")
    };
    assert_eq!(&output[..2], &[0x08, 0x01]);
    assert_eq!(&output[4..10], &AP);
    assert_eq!(&output[10..16], &STA);
    assert_eq!(&output[16..22], &AP);
    assert_eq!(&output[24..30], &SNAP);
    assert_eq!(&output[30..32], &[0x88, 0x8e]);
    let eapol = &output[32..bytes];
    assert_eq!(&eapol[5..7], &info.to_be_bytes());
    assert_eq!(&eapol[81..97], hex(mic));
    assert_eq!(
        usize::from(u16::from_be_bytes([eapol[2], eapol[3]])) + 4,
        eapol.len()
    );
    join
}

fn ap_pairwise(ciphertext: &str) -> Vec<u8> {
    let mut frame = mpdu(0x4288, STA, AP, WIRED, &[3, 0]);
    frame.extend_from_slice(&hex(ciphertext));
    frame
}

fn wpa2_credentials() -> Credentials<'static> {
    Credentials::Wpa2Personal {
        passphrase: b"test passphrase",
        snonce: std::array::from_fn(|i| 0x21 + i as u8),
    }
}

#[test]
fn wpa2_association_is_visible_before_eapol_and_cleared_on_timeout() {
    let mut station = Station::new(STA).unwrap();
    let mut output = [0; MAX_MPDU_BYTES];
    station
        .begin(&selected_ap(true), wpa2_credentials(), 0, &mut output)
        .unwrap();
    assert_eq!(station.association(), None);
    assert!(matches!(
        station.receive(CHANNEL, &auth_reply(AP, 0), 1, &mut output),
        Ok(Event::Transmit { join: None, .. })
    ));
    assert_eq!(station.association(), None);
    assert_eq!(
        station.receive(CHANNEL, &assoc_reply(0x11, 0xc007), 2, &mut output),
        Ok(Event::Ignored)
    );
    assert_eq!(
        station.association(),
        Some(Link {
            bssid: AP,
            channel: CHANNEL,
            association_id: 7,
            security: Security::Wpa2Personal,
        })
    );
    assert_eq!(station.link(), None);
    assert_eq!(station.expire(5_000), Err(Error::Timeout));
    assert_eq!(station.association(), None);
    assert_eq!(station.link(), None);
}

fn message_one(station_mac: Address) -> Vec<u8> {
    let mut m1 = [0; 99];
    m1[..9].copy_from_slice(&[2, 3, 0, 95, 2, 0, 0x8a, 0, 16]);
    m1[16] = 1;
    for (i, byte) in m1[17..49].iter_mut().enumerate() {
        *byte = 0x41 + i as u8;
    }
    downlink(station_mac, AP, 0x888e, &m1)
}

fn pending_join(station: &mut Station, mac: Address, m3: &str, now: u64) -> JoinAck {
    let mut output = [0; MAX_MPDU_BYTES];
    station
        .begin(&selected_ap(true), wpa2_credentials(), now, &mut output)
        .unwrap();
    let auth = mpdu(0x00b0, mac, AP, AP, &[0, 0, 2, 0, 0, 0]);
    assert!(matches!(
        station.receive(CHANNEL, &auth, now + 1, &mut output),
        Ok(Event::Transmit { join: None, .. })
    ));
    let assoc = mpdu(0x0010, mac, AP, AP, &[0x11, 0, 0, 0, 5, 0xc0]);
    assert_eq!(
        station.receive(CHANNEL, &assoc, now + 2, &mut output),
        Ok(Event::Ignored)
    );
    assert!(matches!(
        station.receive(CHANNEL, &message_one(mac), now + 3, &mut output),
        Ok(Event::Transmit { join: None, .. })
    ));
    let m3 = downlink(mac, AP, 0x888e, &hex(m3));
    let event = station.receive(CHANNEL, &m3, now + 4, &mut output).unwrap();
    let Event::Transmit {
        join: Some(ack), ..
    } = event
    else {
        panic!("unexpected event {event:?}")
    };
    ack
}

#[test]
fn m4_confirmation_rejects_another_station_and_a_stale_attempt() {
    let mut station = Station::new(STA).unwrap();
    let mut other = Station::new(OTHER_STA).unwrap();
    let ack = pending_join(&mut station, STA, M3, 0);
    let other_ack = pending_join(&mut other, OTHER_STA, OTHER_STA_M3, 0);
    assert_eq!(other.confirm_join(ack, 5), Err(Error::State));
    assert_eq!(other.link(), None);
    assert!(station.confirm_join(ack, 5).is_ok());

    other.cancel();
    let next_ack = pending_join(&mut other, OTHER_STA, OTHER_STA_M3, 6);
    assert_eq!(other.confirm_join(other_ack, 11), Err(Error::State));
    assert_eq!(other.link(), None);
    assert!(other.confirm_join(next_ack, 11).is_ok());
}

#[test]
fn wpa2_authorizes_after_m4_confirmation_and_preserves_ccmp_replay_state() {
    let mut station = Station::new(STA).unwrap();
    let mut output = [0; MAX_MPDU_BYTES];
    let ap = selected_ap(true);
    station
        .begin(&ap, wpa2_credentials(), 0, &mut output)
        .unwrap();
    let out = station
        .receive(CHANNEL, &auth_reply(AP, 0), 1, &mut output)
        .unwrap();
    let Event::Transmit { bytes, join: None } = out else {
        panic!("unexpected event {out:?}")
    };
    assert_eq!(&output[bytes - RSNE.len()..bytes], &RSNE);
    assert_eq!(
        station.receive(CHANNEL, &assoc_reply(0x11, 0xc005), 2, &mut output),
        Ok(Event::Ignored)
    );
    let m1 = message_one(STA);
    let out = station.receive(CHANNEL, &m1, 3, &mut output).unwrap();
    assert_eq!(
        assert_eapol(out, &output, 0x010a, "85d6677d3f66db542b20c70b4ff3f59c"),
        None
    );
    assert_eq!(station.link(), None);

    let mut wrong_mic = hex(M3);
    wrong_mic[81] ^= 1;
    assert_eq!(
        station.receive(
            CHANNEL,
            &downlink(STA, AP, 0x888e, &wrong_mic),
            4,
            &mut output
        ),
        Err(Error::Integrity)
    );
    assert_eq!(station.link(), None);
    let m3 = downlink(STA, AP, 0x888e, &hex(M3));
    let out = station.receive(CHANNEL, &m3, 5, &mut output).unwrap();
    let ack = assert_eapol(out, &output, 0x030a, "e59e4ba9bad5c75e0c0dadf890fea4f5").unwrap();
    let association = station.association().unwrap();
    assert_eq!(station.link(), None);
    let outgoing = ethernet(WIRED, STA);
    assert_eq!(
        station.transmit_ethernet(&outgoing, &mut output),
        Err(Error::State)
    );
    assert_eq!(
        station.receive(CHANNEL, &ap_pairwise(AP_DATA_1), 6, &mut output),
        Ok(Event::Ignored)
    );
    let link = station.confirm_join(ack, 7).unwrap();
    assert_eq!(link.security, Security::Wpa2Personal);
    assert_eq!(link, association);
    assert_eq!(station.link(), Some(link));

    let bytes = station.transmit_ethernet(&outgoing, &mut output).unwrap();
    assert_eq!(&output[..2], &[0x08, 0x41]);
    assert_eq!(&output[24..bytes], hex(STA_DATA_1));
    assert_eq!(
        station.receive(CHANNEL, &downlink(STA, WIRED, 0x0806, &ARP), 8, &mut output),
        Ok(Event::Ignored)
    );
    let ap_data = ap_pairwise(AP_DATA_2);
    let mut bad_ccmp = ap_data.clone();
    *bad_ccmp.last_mut().unwrap() ^= 1;
    assert_eq!(
        station.receive(CHANNEL, &bad_ccmp, 9, &mut output),
        Err(Error::Integrity)
    );
    assert_eq!(
        station.receive(CHANNEL, &ap_data, 10, &mut output),
        Ok(Event::Ethernet { bytes: 60 })
    );
    assert_forwarded(&output, STA);
    assert_eq!(
        station.receive(CHANNEL, &ap_data, 11, &mut output),
        Err(Error::Replay)
    );

    let retry = downlink(STA, AP, 0x888e, &hex(M3_RETRY));
    let out = station.receive(CHANNEL, &retry, 12, &mut output).unwrap();
    assert_eq!(
        assert_eapol(out, &output, 0x030a, "fdba9886ca2dcef461c7544892714b04"),
        None
    );
    let bytes = station.transmit_ethernet(&outgoing, &mut output).unwrap();
    assert_eq!(&output[24..bytes], hex(STA_DATA_2));
    assert_eq!(
        station.receive(CHANNEL, &ap_data, 13, &mut output),
        Err(Error::Replay)
    );

    let group = mpdu(0x4208, BROADCAST, AP, WIRED, &hex(AP_GROUP_7));
    assert_eq!(
        station.receive(CHANNEL, &group, 14, &mut output),
        Err(Error::Replay)
    );
    let group = mpdu(0x4208, BROADCAST, AP, WIRED, &hex(AP_GROUP_8));
    assert_eq!(
        station.receive(CHANNEL, &group, 15, &mut output),
        Ok(Event::Ethernet { bytes: 60 })
    );
    assert_forwarded(&output, BROADCAST);
    assert_eq!(
        station.receive(CHANNEL, &group, 16, &mut output),
        Err(Error::Replay)
    );
}

#[test]
fn selects_fresh_exact_wpa2_without_open_downgrade(){
    let mut cache=ScanCache::<4>::new();
    let other=[0x02,0xaa,0xbb,0xcc,0xdd,0xef];
    let wrong=[0x02,0xaa,0xbb,0xcc,0xdd,0xf0];
    cache.observe(&beacon(AP,SSID,0x11,&RSNE),CHANNEL,-46,10).unwrap();
    cache.observe(&beacon(WIRED,SSID,1,&[]),CHANNEL,-10,11).unwrap();
    cache.observe(&beacon(other,SSID,0x11,&RSNE),CHANNEL,-40,12).unwrap();
    cache.observe(&beacon(wrong,b"Different",0x11,&RSNE),CHANNEL,-5,13).unwrap();
    let name=Ssid::new(SSID).unwrap();
    assert_eq!(cache.select_wpa2(name,None,14,20).unwrap().bssid,other);
    assert_eq!(cache.select_wpa2(name,Some(AP),14,20).unwrap().bssid,AP);
    assert_eq!(cache.select_wpa2(name,Some(WIRED),14,20),Err(Error::State));
    assert_eq!(cache.select_wpa2(name,None,100,20),Err(Error::State));
    assert_eq!(cache.select_wpa2(name,Some(other),11,20),Err(Error::State));
    assert_eq!(cache.select_wpa2(name,Some(BROADCAST),14,20),Err(Error::Invalid));
    assert_eq!(cache.select_wpa2(Ssid::new(b"").unwrap(),None,14,20),Err(Error::Invalid));
}

use dunit_wifi_core::{FrameTransport,ManagedError,ManagedEvent,ManagedStation};
#[derive(Debug,Eq,PartialEq)]
enum RadioStep{
    Tune(u8,Address), Associate(Link), Submit(u64,Vec<u8>), Clear,
}
#[derive(Default)]
struct FixtureRadio{steps:Vec<RadioStep>,fail_associate:bool,fail_clear:bool}
impl FrameTransport for FixtureRadio{
    type Error=&'static str;
    fn tune(&mut self,c:u8,b:Address)->Result<(),Self::Error>{
        self.steps.push(RadioStep::Tune(c,b));Ok(())
    }
    fn associate(&mut self,l:Link)->Result<(),Self::Error>{
        self.steps.push(RadioStep::Associate(l));
        if self.fail_associate{Err("association")}else{Ok(())}
    }
    fn submit(&mut self,t:u64,mpdu:&[u8])->Result<(),Self::Error>{
        self.steps.push(RadioStep::Submit(t,mpdu.to_vec()));Ok(())
    }
    fn clear(&mut self)->Result<(),Self::Error>{
        self.steps.push(RadioStep::Clear);
        if self.fail_clear{Err("clear")}else{Ok(())}
    }
}
#[test]
fn managed_wpa2_requires_exact_ack_and_configures_radio_before_data(){
    let mut managed=ManagedStation::new(STA,FixtureRadio::default()).unwrap();
    let mut out=[0;MAX_MPDU_BYTES];
    assert_eq!(managed.transmit_ethernet(&ethernet(WIRED,STA),0,&mut out),Err(ManagedError::Protocol(Error::State)));
    let auth=managed.begin(&selected_ap(true),wpa2_credentials(),0,&mut out).unwrap();
    assert!(matches!(managed.radio().steps.as_slice(),[RadioStep::Tune(CHANNEL,AP),RadioStep::Submit(t,_) ] if *t==auth));
    let ManagedEvent::Submitted(assoc)=managed.receive(CHANNEL,&auth_reply(AP,0),1,&mut out).unwrap() else {panic!("association request")};
    assert_eq!(managed.link(),None);
    assert_eq!(managed.receive(CHANNEL,&assoc_reply(0x11,0xc007),2,&mut out),Ok(ManagedEvent::Ignored));
    let link=managed.association().unwrap();
    assert_eq!(link.association_id,7);
    assert!(matches!(managed.radio().steps.last(),Some(RadioStep::Associate(l)) if *l==link));
    assert_eq!(managed.link(),None);
    let ManagedEvent::Submitted(m2)=managed.receive(CHANNEL,&message_one(STA),3,&mut out).unwrap() else {panic!("M2")};
    let ManagedEvent::Submitted(m4)=managed.receive(CHANNEL,&downlink(STA,AP,0x888e,&hex(M3)),4,&mut out).unwrap() else {panic!("M4")};
    assert_eq!(managed.link(),None);
    for ticket in [auth,assoc,m2]{
        assert_eq!(managed.complete_tx(ticket,true,5),Ok(ManagedEvent::TxDelivered(ticket)));
        assert_eq!(managed.link(),None);
    }
    assert_eq!(managed.complete_tx(m4+100,true,5),Ok(ManagedEvent::Ignored));
    assert_eq!(managed.complete_tx(m4,false,6),Ok(ManagedEvent::TxFailed(m4)));
    assert_eq!(managed.link(),None);
    let ManagedEvent::Submitted(retry)=managed.receive(CHANNEL,&downlink(STA,AP,0x888e,&hex(M3_RETRY)),7,&mut out).unwrap() else {panic!("retry M4")};
    assert_ne!(retry,m4);
    assert_eq!(managed.complete_tx(m4,true,8),Ok(ManagedEvent::Ignored));
    assert_eq!(managed.complete_tx(retry,true,9),Ok(ManagedEvent::Connected(link)));
    assert_eq!(managed.link(),Some(link));
    assert_eq!(managed.complete_tx(retry,true,10),Ok(ManagedEvent::Ignored));
    let first=managed.transmit_ethernet(&ethernet(WIRED,STA),10,&mut out).unwrap();
    for _ in 1..7{managed.transmit_ethernet(&ethernet(WIRED,STA),10,&mut out).unwrap();}
    assert_eq!(managed.transmit_ethernet(&ethernet(WIRED,STA),10,&mut out),Err(ManagedError::Busy));
    assert_eq!(managed.complete_tx(first,true,10),Ok(ManagedEvent::TxDelivered(first)));
    assert!(managed.transmit_ethernet(&ethernet(WIRED,STA),10,&mut out).is_ok());
    let data=managed.receive(CHANNEL,&ap_pairwise(AP_DATA_1),11,&mut out).unwrap();
    assert_eq!(data,ManagedEvent::Ethernet{bytes:60});
    assert_forwarded(&out,STA);
    managed.clear().unwrap();
    assert_eq!(managed.link(),None);
    assert_eq!(managed.association(),None);
    let later=managed.begin(&selected_ap(true),wpa2_credentials(),12,&mut out).unwrap();
    assert!(later>retry);
    assert_eq!(managed.complete_tx(retry,true,13),Ok(ManagedEvent::Ignored));
    assert_eq!(managed.link(),None);
    assert_eq!(managed.expire(5012),Err(ManagedError::Protocol(Error::Timeout)));
    assert!(matches!(managed.radio().steps.last(),Some(RadioStep::Clear)));
}
#[test]
fn managed_radio_failure_never_opens_port_and_failed_clear_fences_retry(){
    let mut managed=ManagedStation::new(STA,FixtureRadio{fail_associate:true,fail_clear:true,..Default::default()}).unwrap();
    let mut out=[0;MAX_MPDU_BYTES];
    managed.begin(&selected_ap(true),wpa2_credentials(),0,&mut out).unwrap();
    managed.receive(CHANNEL,&auth_reply(AP,0),1,&mut out).unwrap();
    assert_eq!(managed.receive(CHANNEL,&assoc_reply(0x11,0xc007),2,&mut out),Err(ManagedError::Radio("association")));
    assert_eq!(managed.association(),None);assert_eq!(managed.link(),None);
    assert_eq!(managed.begin(&selected_ap(true),wpa2_credentials(),3,&mut out),Err(ManagedError::Protocol(Error::State)));
    assert_eq!(managed.clear(),Err(ManagedError::Radio("clear")));
    assert!(matches!(managed.radio().steps.last(),Some(RadioStep::Clear)));
}

fn managed_open_join(managed:&mut ManagedStation<FixtureRadio>,now:u64,out:&mut[u8])->u64{
    let auth=managed.begin(&selected_ap(false),Credentials::Open,now,out).unwrap();
    assert_eq!(managed.complete_tx(auth,true,now),Ok(ManagedEvent::TxDelivered(auth)));
    let ManagedEvent::Submitted(assoc)=managed.receive(CHANNEL,&auth_reply(AP,0),now+1,out).unwrap()
        else{panic!("association request")};
    assert_eq!(managed.complete_tx(assoc,true,now+1),Ok(ManagedEvent::TxDelivered(assoc)));
    let ManagedEvent::Connected(link)=managed.receive(CHANNEL,&assoc_reply(1,0xc007),now+2,out).unwrap()
        else{panic!("open association")};
    assert_eq!(managed.link(),Some(link));assoc
}

#[test]
fn managed_lost_data_completion_expires_and_verified_clear_allows_fresh_join(){
    let mut managed=ManagedStation::new(STA,FixtureRadio::default()).unwrap();
    let mut out=[0;MAX_MPDU_BYTES];
    managed_open_join(&mut managed,0,&mut out);
    let stale=managed.transmit_ethernet(&ethernet(WIRED,STA),3,&mut out).unwrap();
    assert_eq!(managed.expire(5002),Ok(()));assert!(managed.link().is_some());
    // At the deadline even a late acknowledgement cannot revive the link.
    assert_eq!(managed.complete_tx(stale,true,5003),Err(ManagedError::Protocol(Error::Timeout)));
    assert_eq!(managed.link(),None);assert_eq!(managed.association(),None);
    assert!(matches!(managed.radio().steps.last(),Some(RadioStep::Clear)));
    let next=managed_open_join(&mut managed,5004,&mut out);assert!(next>stale);
    assert_eq!(managed.complete_tx(stale,true,5007),Ok(ManagedEvent::Ignored));
    let live=managed.transmit_ethernet(&ethernet(WIRED,STA),5007,&mut out).unwrap();
    assert!(live>next);
    assert_eq!(managed.complete_tx(live,true,10006),Ok(ManagedEvent::TxDelivered(live)));
    assert_eq!(managed.expire(10007),Ok(()));assert!(managed.link().is_some());
}

#[test]
fn managed_lost_completion_and_failed_clear_fence_retry(){
    let mut managed=ManagedStation::new(STA,FixtureRadio{fail_clear:true,..Default::default()}).unwrap();
    let mut out=[0;MAX_MPDU_BYTES];
    managed_open_join(&mut managed,0,&mut out);
    let stale=managed.transmit_ethernet(&ethernet(WIRED,STA),3,&mut out).unwrap();
    assert_eq!(managed.transmit_ethernet(&ethernet(WIRED,STA),5003,&mut out),Err(ManagedError::Radio("clear")));
    assert_eq!(managed.link(),None);assert_eq!(managed.association(),None);
    assert_eq!(managed.complete_tx(stale,true,5004),Ok(ManagedEvent::Ignored));
    assert_eq!(managed.begin(&selected_ap(false),Credentials::Open,5004,&mut out),Err(ManagedError::Protocol(Error::State)));
    assert!(matches!(managed.radio().steps.last(),Some(RadioStep::Clear)));
}
