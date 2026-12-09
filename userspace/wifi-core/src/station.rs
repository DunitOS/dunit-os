use crate::{
    ccmp,
    frame::{
        self, le16, Header, ASSOC_REQUEST, ASSOC_RESPONSE, AUTH, DATA, DEAUTH, DISASSOC, EAPOL,
        HEADER_BYTES, PROTECTED, RETRY, TO_DS,
    },
    scan::{AccessPoint, Security, PRIVACY, WPA2_RSN},
    unicast,
    wpa2::{derive_pmk, Supplicant},
    Address, Error, MAX_ETHERNET_BYTES, MAX_MPDU_BYTES,
};
use zeroize::Zeroizing;

const JOIN_TIMEOUT_MS: u64 = 5_000;
const EAPOL_REPLY_BYTES: usize = 128;
const LLC_BYTES: usize = 8;
const LLC_MAX_BYTES: usize = LLC_BYTES + MAX_ETHERNET_BYTES - 14;

pub enum Credentials<'a> {
    Open,
    /// Supply a new cryptographically random SNonce on every join.
    Wpa2Personal {
        passphrase: &'a [u8],
        snonce: [u8; 32],
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct JoinAck {
    station: Address,
    bssid: Address,
    generation: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Link {
    pub bssid: Address,
    pub channel: u8,
    pub association_id: u16,
    pub security: Security,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    Ignored,
    Transmit { bytes: usize, join: Option<JoinAck> },
    Connected(Link),
    Ethernet { bytes: usize },
    Disconnected { reason: u16 },
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Authentication,
    Association,
    FourWay,
    ConfirmKey,
    Online,
}

struct Session {
    access_point: AccessPoint,
    phase: Phase,
    deadline_ms: u64,
    association_id: u16,
    supplicant: Option<Supplicant>,
    pairwise: Option<ccmp::Key>,
    group: Option<ccmp::Key>,
    last_open_rx: [Option<u16>; 17],
}

impl Session {
    fn link(&self) -> Link {
        Link {
            bssid: self.access_point.bssid,
            channel: self.access_point.channel,
            association_id: self.association_id,
            security: self.access_point.security,
        }
    }
}

/// Managed station using driver-supplied MPDUs on a selected 2.4/5 GHz channel.
pub struct Station {
    mac: Address,
    sequence: u16,
    generation: u64,
    session: Option<Session>,
}

impl Station {
    pub fn new(mac: Address) -> Result<Self, Error> {
        if !unicast(mac) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            mac,
            sequence: 0,
            generation: 0,
            session: None,
        })
    }

    /// Start open-system authentication with the selected AP on its channel.
    /// `out` receives an MPDU without an FCS.
    pub fn begin(
        &mut self,
        ap: &AccessPoint,
        credentials: Credentials<'_>,
        now_ms: u64,
        out: &mut [u8],
    ) -> Result<usize, Error> {
        if self.session.is_some() {
            return Err(Error::State);
        }
        if !unicast(ap.bssid) || ap.bssid == self.mac || ap.ssid.as_bytes().is_empty() {
            return Err(Error::Invalid);
        }
        let generation = self.generation.checked_add(1).ok_or(Error::State)?;
        let bytes = HEADER_BYTES + 6;
        let out = out.get_mut(..bytes).ok_or(Error::BufferTooSmall)?;
        let supplicant = match (ap.security, credentials) {
            (Security::Open, Credentials::Open) => None,
            (Security::Wpa2Personal, Credentials::Wpa2Personal { passphrase, snonce }) => {
                let mut exchange = Supplicant::new(
                    derive_pmk(ap.ssid.as_bytes(), passphrase)?,
                    self.mac,
                    ap.bssid,
                    snonce,
                )?;
                exchange.expect_ap_rsn(ap.rsn())?;
                Some(exchange)
            }
            _ => return Err(Error::Unsupported),
        };
        frame::write_header(
            out,
            AUTH,
            ap.bssid,
            self.mac,
            ap.bssid,
            next_seq(&mut self.sequence),
        )?;
        out[HEADER_BYTES..].copy_from_slice(&[0, 0, 1, 0, 0, 0]);
        self.generation = generation;
        self.session = Some(Session {
            access_point: *ap,
            phase: Phase::Authentication,
            deadline_ms: now_ms.saturating_add(JOIN_TIMEOUT_MS),
            association_id: 0,
            supplicant,
            pairwise: None,
            group: None,
            last_open_rx: [None; 17],
        });
        Ok(bytes)
    }

    /// Return the AP and AID once the association response has been accepted.
    /// This lets the driver configure the radio during the WPA2 key exchange.
    pub fn association(&self) -> Option<Link> {
        let session = self.session.as_ref()?;
        match session.phase {
            Phase::Authentication | Phase::Association => None,
            Phase::FourWay | Phase::ConfirmKey | Phase::Online => Some(session.link()),
        }
    }

    /// Return the link once the data port is open.
    pub fn link(&self) -> Option<Link> {
        self.session
            .as_ref()
            .filter(|s| s.phase == Phase::Online)
            .map(Session::link)
    }

    pub fn cancel(&mut self) {
        self.session = None;
    }

    pub fn expire(&mut self, now_ms: u64) -> Result<(), Error> {
        if self
            .session
            .as_ref()
            .is_some_and(|s| s.phase != Phase::Online && now_ms >= s.deadline_ms)
        {
            self.cancel();
            return Err(Error::Timeout);
        }
        Ok(())
    }

    /// Confirm that the radio reported an acknowledged TX for the pairwise M4.
    pub fn confirm_join(&mut self, ack: JoinAck, now_ms: u64) -> Result<Link, Error> {
        self.expire(now_ms)?;
        let session = self.session.as_mut().ok_or(Error::State)?;
        if ack.station != self.mac
            || ack.bssid != session.access_point.bssid
            || ack.generation != self.generation
            || session.phase != Phase::ConfirmKey
            || session.pairwise.is_none()
            || session.group.is_none()
        {
            return Err(Error::State);
        }
        session.phase = Phase::Online;
        Ok(session.link())
    }

    /// Receive a validated-FCS MPDU on the indicated channel. For a transmit
    /// event, `out` holds an MPDU. For an Ethernet event it holds a frame for netd.
    pub fn receive(
        &mut self,
        channel: u8,
        mpdu: &[u8],
        now_ms: u64,
        out: &mut [u8],
    ) -> Result<Event, Error> {
        self.expire(now_ms)?;
        let Some(session) = self.session.as_mut() else {
            return Ok(Event::Ignored);
        };
        if channel != session.access_point.channel {
            return Ok(Event::Ignored);
        }
        let header = Header::parse(mpdu)?;
        let event = if header.kind() & 0x0c == 0 {
            receive_management(session, self.mac, &mut self.sequence, header, mpdu, out)
        } else if mpdu.len() > MAX_MPDU_BYTES {
            Err(Error::Malformed)
        } else {
            receive_data(
                session,
                self.mac,
                &mut self.sequence,
                self.generation,
                header,
                mpdu,
                out,
            )
        };
        if matches!(
            event,
            Err(Error::Rejected(_)) | Ok(Event::Disconnected { .. })
        ) {
            self.cancel();
        }
        event
    }

    pub fn transmit_ethernet(&mut self, ethernet: &[u8], out: &mut [u8]) -> Result<usize, Error> {
        let session = self
            .session
            .as_mut()
            .filter(|s| s.phase == Phase::Online)
            .ok_or(Error::State)?;
        if session.supplicant.is_some() && session.pairwise.is_none() {
            return Err(Error::State);
        }
        if !(14..=MAX_ETHERNET_BYTES).contains(&ethernet.len()) || ethernet[6..12] != self.mac {
            return Err(Error::Invalid);
        }
        let protocol = u16::from_be_bytes([ethernet[12], ethernet[13]]);
        if protocol == EAPOL {
            return Err(Error::Unsupported);
        }
        data_frame(
            self.mac,
            session.access_point.bssid,
            ethernet[..6].try_into().unwrap(),
            next_seq(&mut self.sequence),
            protocol,
            &ethernet[14..],
            session.pairwise.as_mut(),
            out,
        )
    }
}

fn next_seq(sequence: &mut u16) -> u16 {
    let current = *sequence;
    *sequence = (current + 1) & 0x0fff;
    current
}

fn receive_management(
    session: &mut Session,
    station: Address,
    seq: &mut u16,
    header: Header,
    mpdu: &[u8],
    out: &mut [u8],
) -> Result<Event, Error> {
    let ap = &session.access_point;
    if header.protected() || header.transmitter != ap.bssid || header.third != ap.bssid {
        return Ok(Event::Ignored);
    }
    let body = &mpdu[header.bytes..];
    if matches!(header.kind(), DEAUTH | DISASSOC)
        && (header.receiver == station || header.receiver == [0xff; 6])
    {
        return Ok(Event::Disconnected {
            reason: le16(body.get(..2).ok_or(Error::Malformed)?),
        });
    }
    if header.receiver != station {
        return Ok(Event::Ignored);
    }
    match (session.phase, header.kind()) {
        (Phase::Authentication, AUTH) => {
            let fixed = body.get(..6).ok_or(Error::Malformed)?;
            if le16(fixed) != 0 || le16(&fixed[2..]) != 2 {
                return Err(Error::Malformed);
            }
            check_status(le16(&fixed[4..]))?;
            let bytes = association(ap, station, next_seq(seq), out)?;
            session.phase = Phase::Association;
            Ok(Event::Transmit { bytes, join: None })
        }
        (Phase::Association, ASSOC_RESPONSE) => {
            let fixed = body.get(..6).ok_or(Error::Malformed)?;
            check_status(le16(&fixed[2..]))?;
            if ap.security == Security::Open && le16(fixed) & PRIVACY != 0 {
                return Err(Error::Unsupported);
            }
            let aid = le16(&fixed[4..]) & 0x3fff;
            if !(1..=2007).contains(&aid) {
                return Err(Error::Malformed);
            }
            session.association_id = aid;
            if session.supplicant.is_some() {
                session.phase = Phase::FourWay;
                Ok(Event::Ignored)
            } else {
                session.phase = Phase::Online;
                Ok(Event::Connected(session.link()))
            }
        }
        _ => Ok(Event::Ignored),
    }
}

fn check_status(status: u16) -> Result<(), Error> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error::Rejected(status))
    }
}

fn association(
    ap: &AccessPoint,
    station: Address,
    seq: u16,
    out: &mut [u8],
) -> Result<usize, Error> {
    let name = ap.ssid.as_bytes();
    let rates = ap.rates();
    let (base, extended) = rates.split_at(rates.len().min(8));
    let rsn = if ap.security == Security::Wpa2Personal {
        &WPA2_RSN[..]
    } else {
        &[]
    };
    let bytes = HEADER_BYTES
        + 4
        + 2
        + name.len()
        + 2
        + base.len()
        + usize::from(!extended.is_empty()) * (2 + extended.len())
        + rsn.len();
    let out = out.get_mut(..bytes).ok_or(Error::BufferTooSmall)?;
    frame::write_header(out, ASSOC_REQUEST, ap.bssid, station, ap.bssid, seq)?;
    let capabilities = 1u16 | if rsn.is_empty() { 0 } else { PRIVACY };
    out[24..26].copy_from_slice(&capabilities.to_le_bytes());
    out[26..28].copy_from_slice(&10u16.to_le_bytes());
    let mut ies = &mut out[28..];
    ies = write_ie(ies, 0, name);
    ies = write_ie(ies, 1, base);
    if !extended.is_empty() {
        ies = write_ie(ies, 50, extended);
    }
    ies.copy_from_slice(rsn);
    Ok(bytes)
}

fn write_ie<'a>(out: &'a mut [u8], id: u8, data: &[u8]) -> &'a mut [u8] {
    out[..2].copy_from_slice(&[id, data.len() as u8]);
    out[2..2 + data.len()].copy_from_slice(data);
    &mut out[2 + data.len()..]
}

fn receive_data(
    session: &mut Session,
    station: Address,
    seq: &mut u16,
    generation: u64,
    header: Header,
    mpdu: &[u8],
    out: &mut [u8],
) -> Result<Event, Error> {
    let bssid = session.access_point.bssid;
    if !matches!(
        session.phase,
        Phase::FourWay | Phase::ConfirmKey | Phase::Online
    ) || !header.data_from(bssid, station)
    {
        return Ok(Event::Ignored);
    }
    let (mac_header, ciphertext) = mpdu.split_at(header.bytes);
    let mut decrypted = Zeroizing::new([0; LLC_MAX_BYTES]);
    let body = if header.protected() {
        let key = if header.receiver[0] & 1 == 0 {
            &mut session.pairwise
        } else {
            &mut session.group
        };
        let bytes = key.as_mut().ok_or(Error::State)?.decrypt(
            mac_header,
            header,
            ciphertext,
            &mut decrypted[..],
        )?;
        &decrypted[..bytes]
    } else {
        ciphertext
    };
    let (protocol, payload) = frame::read_llc(body)?;
    if protocol == EAPOL {
        if header.receiver != station || header.third != bssid || session.supplicant.is_none() {
            return Ok(Event::Ignored);
        }
        return receive_key(session, station, seq, generation, payload, out);
    }
    if session.phase != Phase::Online || (session.supplicant.is_some() && !header.protected()) {
        return Ok(Event::Ignored);
    }
    let open_unicast = !header.protected() && header.receiver == station;
    let sequence_slot = header.qos_tid.map_or(16, usize::from);
    if open_unicast
        && header.control & RETRY != 0
        && session.last_open_rx[sequence_slot] == Some(header.sequence)
    {
        return Ok(Event::Ignored);
    }
    let bytes = frame::ethernet(out, header, protocol, payload)?;
    if open_unicast {
        session.last_open_rx[sequence_slot] = Some(header.sequence);
    }
    Ok(Event::Ethernet { bytes })
}

fn receive_key(
    session: &mut Session,
    station: Address,
    seq: &mut u16,
    generation: u64,
    eapol: &[u8],
    out: &mut [u8],
) -> Result<Event, Error> {
    // Group exchange is admitted after pairwise authorization only.
    let pairwise_message = eapol.get(6).ok_or(Error::Malformed)? & 8 != 0;
    if !pairwise_message && session.phase != Phase::Online {
        return Ok(Event::Ignored);
    }
    if out.len() < HEADER_BYTES + LLC_BYTES + EAPOL_REPLY_BYTES + ccmp::OVERHEAD {
        return Err(Error::BufferTooSmall);
    }
    let mut reply_bytes = Zeroizing::new([0; EAPOL_REPLY_BYTES]);
    let supplicant = session.supplicant.as_mut().ok_or(Error::State)?;
    let reply = supplicant.receive(eapol, &mut reply_bytes[..])?;
    if let Some(install) = reply.install.as_ref() {
        if let Some(pairwise) = install.pairwise.as_ref() {
            session.pairwise = Some(ccmp::Key::new(pairwise, 0, 0)?);
        }
        session.group = Some(ccmp::Key::new(
            &install.group,
            install.group_id,
            install.group_receive_pn,
        )?);
    }
    if reply.completes_pairwise {
        session.phase = Phase::ConfirmKey;
    }
    let bssid = session.access_point.bssid;
    let join = (session.phase == Phase::ConfirmKey).then_some(JoinAck {
        station,
        bssid,
        generation,
    });
    let cipher = if pairwise_message {
        None
    } else {
        session.pairwise.as_mut()
    };
    let bytes = data_frame(
        station,
        bssid,
        bssid,
        next_seq(seq),
        EAPOL,
        &reply_bytes[..reply.bytes],
        cipher,
        out,
    )?;
    Ok(Event::Transmit { bytes, join })
}

fn data_frame(
    station: Address,
    bssid: Address,
    destination: Address,
    seq: u16,
    protocol: u16,
    payload: &[u8],
    key: Option<&mut ccmp::Key>,
    out: &mut [u8],
) -> Result<usize, Error> {
    let control = DATA | TO_DS | if key.is_some() { PROTECTED } else { 0 };
    frame::write_header(out, control, bssid, station, destination, seq)?;
    let (header, body) = out.split_at_mut(HEADER_BYTES);
    let bytes = if let Some(key) = key {
        let mut plain = Zeroizing::new([0; LLC_MAX_BYTES]);
        let bytes = frame::write_llc(&mut plain[..], protocol, payload)?;
        key.encrypt(header, Header::parse(header)?, &plain[..bytes], body)?
    } else {
        frame::write_llc(body, protocol, payload)?
    };
    Ok(HEADER_BYTES + bytes)
}
