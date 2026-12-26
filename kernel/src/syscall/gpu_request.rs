//! Strict wire decoder for the initial synchronous G3 canary.
//! Keep this linked to the display adapter and independently host tested.
pub const QUERY: u64 = 0;
pub const CANARY: u64 = 1;
pub const GLASS: u64 = 2;
pub const GLASS_QUERY: u64 = 3;
pub const GLASS_HEADER_SIZE: usize = 32;
pub const GLASS_LIMIT: u32 = 127;
// header + 127² XRGB pixels <= existing 64 KiB user copy limit.
pub const GLASS_MAX_SIZE: usize = GLASS_HEADER_SIZE + (GLASS_LIMIT as usize)*(GLASS_LIMIT as usize)*4;

pub const HEADER_SIZE: usize = 8;
pub const CANARY_SIZE: usize = 24;
pub const LIMIT: u32 = 64;
pub const FEATURE_CANARY: i64 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Query,
    Canary { width: u32, height: u32, xrgb: u32 },
}

pub fn bounds(op:u64,len:usize)->bool {
    if op==GLASS {(GLASS_HEADER_SIZE+4..=GLASS_MAX_SIZE).contains(&len) && len%4==0}
    else {request_size(op)==Some(len)}
}

pub fn request_size(op: u64) -> Option<usize> {
    match op {
        QUERY | GLASS_QUERY => Some(HEADER_SIZE),
        CANARY => Some(CANARY_SIZE),
        _ => None,
    }
}

fn u16_at(raw: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([raw[at], raw[at + 1]])
}

fn u32_at(raw: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([raw[at], raw[at + 1], raw[at + 2], raw[at + 3]])
}

pub fn parse(op: u64, raw: &[u8]) -> Option<Request> {
    let n = request_size(op)?;
    if raw.len() != n || u16_at(raw, 0) != 1
        || usize::from(u16_at(raw, 2)) != n || u32_at(raw, 4) != 0
    {
        return None;
    }
    if op == QUERY || op == GLASS_QUERY {
        return Some(Request::Query);
    }
    let width = u32_at(raw, 8);
    let height = u32_at(raw, 12);
    let xrgb = u32_at(raw, 16);
    if width == 0 || width > LIMIT || height == 0 || height > LIMIT
        || xrgb & 0xff000000 != 0 || u32_at(raw, 20) != 0
    {
        return None;
    }
    Some(Request::Canary { width, height, xrgb })
}

// Separate shader op limits; no implied full-screen or general GL support.
pub fn glass_limits(width:u32,height:u32)->Option<i64> {
    let w=width.min(GLASS_LIMIT);
    let h=height.min(GLASS_LIMIT);
    if w==0||h==0{return None;}
    Some(1 | (i64::from(w)<<16) | (i64::from(h)<<32))
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Glass {
    pub width:u32,pub height:u32,pub params:[u32;4]
}

pub fn parse_glass(raw:&[u8])->Option<Glass> {
    if !bounds(GLASS,raw.len())||u16_at(raw,0)!=1
        ||u16_at(raw,2)!=GLASS_HEADER_SIZE as u16||u32_at(raw,4)!=0{return None;}
    let width=u32_at(raw,8);let height=u32_at(raw,12);
    let params=[u32_at(raw,16),u32_at(raw,20),u32_at(raw,24),u32_at(raw,28)];
    if width==0||height==0||width>GLASS_LIMIT||height>GLASS_LIMIT
        ||raw.len()!=GLASS_HEADER_SIZE+(width as usize)*(height as usize)*4
        ||params[0]>64||params[0]>width.min(height)/2||params[1]>8||params[2]>16{return None;}
    Some(Glass{width,height,params})
}

pub fn limits(width: u32, height: u32) -> Option<i64> {
    let w = width.min(LIMIT);
    let h = height.min(LIMIT);
    if w == 0 || h == 0 { return None; }
    Some(FEATURE_CANARY | (i64::from(w) << 16) | (i64::from(h) << 32))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(width:u32,height:u32,color:u32) -> [u8;CANARY_SIZE] {
        let mut b=[0;CANARY_SIZE];
        b[0..2].copy_from_slice(&1u16.to_le_bytes());
        b[2..4].copy_from_slice(&(CANARY_SIZE as u16).to_le_bytes());
        b[8..12].copy_from_slice(&width.to_le_bytes());
        b[12..16].copy_from_slice(&height.to_le_bytes());
        b[16..20].copy_from_slice(&color.to_le_bytes());
        b
    }
    #[test]
    fn exact_record_and_bounds() {
        let b=request(1,64,0x123456);
        assert_eq!(parse(CANARY,&b),Some(Request::Canary{width:1,height:64,xrgb:0x123456}));
        assert_eq!(parse(0,&[1,0,8,0,0,0,0,0]),Some(Request::Query));
        for n in 0..CANARY_SIZE {
            assert_eq!(parse(CANARY,&b[..n]),None);
        }
        assert_eq!(parse(0,&b),None);
        for (w,h,c) in [(0,1,0),(1,0,0),(65,1,0),(1,65,0),(u32::MAX,1,0),(1,1,0xff000000)]{
            assert_eq!(parse(CANARY,&request(w,h,c)),None);
        }
        for i in [0,2,4,7,20,23] {
            let mut bad=b;bad[i]^=0x40;assert_eq!(parse(CANARY,&bad),None);
        }
        assert_eq!(parse(2,&b),None);
        assert_eq!(parse(u64::MAX,&b),None);
    }
    #[test]
    fn limits_pack_positive_without_advertising_unsupported_extent() {
        assert_eq!(limits(0,64),None);
        assert_eq!(limits(1,8),Some(1 | (1 <<16) | (8 <<32)));
        assert_eq!(limits(u32::MAX,u32::MAX),Some(1 | (64<<16) | (64<<32)));
    }
}


#[cfg(test)]
mod glass_tests {
    use super::*;
    #[test]fn checked_payload_size_and_optics(){
        let mut b=[0u8;40];
        b[0]=1;b[2]=32;b[8]=2;b[12]=1;b[20]=8;b[24]=16;
        assert_eq!(parse_glass(&b),Some(Glass{width:2,height:1,params:[0,8,16,0]}));
        for (off,value) in [(0,2),(2,40),(4,1),(8,3),(12,2),(16,1),(20,9),(24,17)] {
            let mut bad=b;bad[off]=value;assert_eq!(parse_glass(&bad),None);
        }
        assert_eq!(parse_glass(&b[..36]),None);
        assert!(GLASS_MAX_SIZE<=64*1024);
        assert!(!bounds(GLASS,GLASS_MAX_SIZE+4));
    }
}
