use crate::{
    frame::{le16, Header},
    unicast, Address, Error,
};

const BEACON: u16 = 0x80;
const PROBE_RESPONSE: u16 = 0x50;
const ESS: u16 = 1;
const IBSS: u16 = 2;
pub(crate) const PRIVACY: u16 = 1 << 4;
const CCMP: [u8; 4] = [0, 0x0f, 0xac, 4];
const PSK: [u8; 4] = [0, 0x0f, 0xac, 2];
pub(crate) const WPA2_RSN: [u8; 22] = [
    48, 20, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 4, 1, 0, 0, 0x0f, 0xac, 2, 0, 0,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Ssid {
    bytes: [u8; 32],
    len: u8,
}

impl Ssid {
    pub fn new(bytes: &[u8]) -> Result<Self, Error> {
        let mut name = [0; 32];
        name.get_mut(..bytes.len())
            .ok_or(Error::Invalid)?
            .copy_from_slice(bytes);
        Ok(Self {
            bytes: name,
            len: bytes.len() as u8,
        })
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.bytes[..usize::from(self.len)]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Security {
    Open,
    Wpa2Personal,
    Unsupported,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AccessPoint {
    pub ssid: Ssid,
    pub bssid: Address,
    pub channel: u8,
    pub signal_dbm: i8,
    pub security: Security,
    rates: [u8; 12],
    rate_count: u8,
    rsn: [u8; 255],
    rsn_len: u8,
    seen_ms: u64,
}

impl AccessPoint {
    pub(crate) fn rates(&self) -> &[u8] {
        &self.rates[..usize::from(self.rate_count)]
    }

    pub(crate) fn rsn(&self) -> &[u8] {
        &self.rsn[..usize::from(self.rsn_len)]
    }

    fn parse(mpdu: &[u8], channel: u8, signal_dbm: i8, seen_ms: u64) -> Result<Self, Error> {
        if mpdu.len() > 2304 + 24 {
            return Err(Error::Malformed);
        }
        let header = Header::parse(mpdu)?;
        if !matches!(header.kind(), BEACON | PROBE_RESPONSE)
            || header.protected()
            || header.transmitter != header.third
            || !unicast(header.third)
            || !(1..=14).contains(&channel) && !(32..=177).contains(&channel)
        {
            return Err(Error::Invalid);
        }
        let body = mpdu.get(header.bytes..).ok_or(Error::Malformed)?;
        let fixed = body.get(..12).ok_or(Error::Malformed)?;
        let capabilities = le16(&fixed[10..]);
        if capabilities & (ESS | IBSS) != ESS {
            return Err(Error::Unsupported);
        }
        let mut ap = Self {
            ssid: Ssid::new(&[])?,
            bssid: header.third,
            channel,
            signal_dbm,
            security: Security::Unsupported,
            rates: [0; 12],
            rate_count: 0,
            rsn: [0; 255],
            rsn_len: 0,
            seen_ms,
        };
        let mut ssid = None;
        let mut base_rates = false;
        let mut extended_rates = false;
        let mut ds_channel = None;
        let mut rsn = None;
        let mut elements = &body[12..];
        while !elements.is_empty() {
            let head = elements.get(..2).ok_or(Error::Malformed)?;
            let (value, rest) = elements[2..]
                .split_at_checked(head[1] as usize)
                .ok_or(Error::Malformed)?;
            match head[0] {
                0 if ssid.is_none() => ssid = Some(Ssid::new(value).map_err(|_| Error::Malformed)?),
                1 if !base_rates && (1..=8).contains(&value.len()) => {
                    ap.record_rates(value)?;
                    base_rates = true;
                }
                50 if !extended_rates && !value.is_empty() => {
                    ap.record_rates(value)?;
                    extended_rates = true;
                }
                3 if ds_channel.is_none() && value.len() == 1 => ds_channel = Some(value[0]),
                48 if rsn.is_none() => {
                    rsn = Some(wpa2_personal(value)?);
                    ap.rsn[..value.len()].copy_from_slice(value);
                    ap.rsn_len = value.len() as u8;
                }
                0 | 1 | 50 | 3 | 48 => return Err(Error::Malformed),
                _ => {}
            }
            elements = rest;
        }
        if !base_rates || ap.rate_count == 0 || ds_channel.is_some_and(|c| c != channel) {
            return Err(Error::Invalid);
        }
        ap.ssid = ssid.ok_or(Error::Malformed)?;
        ap.security = match (capabilities & PRIVACY != 0, rsn) {
            (false, None) => Security::Open,
            (true, Some(true)) => Security::Wpa2Personal,
            _ => Security::Unsupported,
        };
        Ok(ap)
    }

    fn record_rates(&mut self, rates: &[u8]) -> Result<(), Error> {
        for &rate in rates {
            let code = rate & 0x7f;
            let supported = match code {
                2 | 4 | 11 | 22 => self.channel <= 14,
                12 | 18 | 24 | 36 | 48 | 72 | 96 | 108 => true,
                _ => false,
            };
            if !supported {
                if rate & 0x80 != 0 {
                    return Err(Error::Unsupported);
                }
                continue;
            }
            if let Some(existing) = self.rates[..usize::from(self.rate_count)]
                .iter_mut()
                .find(|r| **r & 0x7f == code)
            {
                *existing |= rate;
            } else {
                self.rates[usize::from(self.rate_count)] = rate;
                self.rate_count += 1;
            }
        }
        Ok(())
    }
}

fn take<'a>(bytes: &mut &'a [u8], count: usize) -> Result<&'a [u8], Error> {
    let (head, rest) = bytes.split_at_checked(count).ok_or(Error::Malformed)?;
    *bytes = rest;
    Ok(head)
}

fn suites_include(bytes: &mut &[u8], suite: [u8; 4]) -> Result<bool, Error> {
    let count = usize::from(le16(take(bytes, 2)?));
    if count == 0 {
        return Err(Error::Malformed);
    }
    Ok(take(bytes, count * 4)?.chunks_exact(4).any(|s| s == suite))
}

pub(crate) fn wpa2_personal(mut rsn: &[u8]) -> Result<bool, Error> {
    let version = le16(take(&mut rsn, 2)?);
    let group_ccmp = take(&mut rsn, 4)? == CCMP;
    let pairwise_ccmp = suites_include(&mut rsn, CCMP)?;
    let psk = suites_include(&mut rsn, PSK)?;
    let caps = if rsn.is_empty() {
        0
    } else {
        le16(take(&mut rsn, 2)?)
    };
    if !rsn.is_empty() {
        let count = usize::from(le16(take(&mut rsn, 2)?));
        let _ = take(&mut rsn, count * 16)?;
        if !rsn.is_empty() {
            let _ = take(&mut rsn, 4)?;
        }
    }
    if !rsn.is_empty() {
        return Err(Error::Malformed);
    }
    // This profile operates on networks that allow stations without PMF.
    Ok(version == 1 && group_ccmp && pairwise_ccmp && psk && caps & (1 << 6) == 0)
}

pub struct ScanCache<const N: usize> {
    entries: [Option<AccessPoint>; N],
}

impl<const N: usize> ScanCache<N> {
    pub const fn new() -> Self {
        Self { entries: [None; N] }
    }

    /// Observe a beacon or probe response from the driver, without the FCS.
    pub fn observe(
        &mut self,
        mpdu: &[u8],
        channel: u8,
        signal_dbm: i8,
        now_ms: u64,
    ) -> Result<AccessPoint, Error> {
        let ap = AccessPoint::parse(mpdu, channel, signal_dbm, now_ms)?;
        let slot = self
            .entries
            .iter()
            .position(|e| e.is_some_and(|e| e.bssid == ap.bssid))
            .or_else(|| self.entries.iter().position(Option::is_none))
            .or_else(|| {
                self.entries
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, ap)| ap.unwrap().seen_ms)
                    .map(|(index, _)| index)
            });
        if let Some(slot) = slot {
            self.entries[slot] = Some(ap);
        }
        Ok(ap)
    }

    /// Select only a fresh WPA2-Personal observation of the exact SSID.
    /// A stronger Open AP with the same SSID is not a fallback.
    pub fn select_wpa2(&self, ssid:Ssid, bssid:Option<Address>, now_ms:u64, max_age_ms:u64)
        ->Result<AccessPoint,Error>
    {
        if ssid.as_bytes().is_empty() || bssid.is_some_and(|b| !unicast(b)) { return Err(Error::Invalid); }
        self.entries.iter().flatten()
            .filter(|ap| ap.ssid==ssid && ap.security==Security::Wpa2Personal
                && bssid.is_none_or(|b| ap.bssid==b)
                && now_ms.checked_sub(ap.seen_ms).is_some_and(|age| age<=max_age_ms))
            .max_by(|a,b| a.signal_dbm.cmp(&b.signal_dbm).then_with(||b.bssid.cmp(&a.bssid)))
            .copied().ok_or(Error::State)
    }

    pub fn entries(&self, now_ms: u64, max_age_ms: u64) -> impl Iterator<Item = &AccessPoint> {
        self.entries
            .iter()
            .flatten()
            .filter(move |ap| now_ms.saturating_sub(ap.seen_ms) <= max_age_ms)
    }
}

impl<const N: usize> Default for ScanCache<N> {
    fn default() -> Self {
        Self::new()
    }
}
