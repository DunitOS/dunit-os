//! Optional package-specific GitHub Release route admission. The immutable
//! policy chooses an exact tag and already-reviewed content. This module
//! grants no network or activation authority and never constructs a policy.
const REPOSITORY: &str = "https://github.com/DunitOS/Dunit-PB/releases/download/";
pub const SOURCE_LEAF: &str = "bzip2-1.0.8.tar.gz";
pub const BUNDLE_LEAF: &str = "bzip2.bundle";
const BUNDLE_SIZE: &str = "size=275186";
const BUNDLE_SHA: &str = "sha256=afdc82b83c000bf9797370eada25a0714f800ea0037a09c6217b914469b4a3e5";

fn initial(url: &str, leaf: &str) -> bool {
    let Some(rest)=url.strip_prefix(REPOSITORY) else{return false};
    let Some((tag,asset))=rest.split_once('/') else{return false};
    (1..=96).contains(&tag.len()) && tag.as_bytes()[0].is_ascii_alphanumeric()
        && tag.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'.'|b'_'|b'-'))
        && asset==leaf
}

/// The same archive extent / SHA as the previously pinned source policy,
/// or the already reviewed closed bzip2 binary capsule. No generic recipes,
/// source URLs, alternate repositories, or caller-selected tags.
pub fn policy(raw: &[u8], source: bool) -> bool {
    if raw.len()>1024{return false}
    let Ok(s)=core::str::from_utf8(raw)else{return false};
    if !s.ends_with('\n')||s.bytes().any(|b|b!=b'\n'&&!(0x21..=0x7e).contains(&b)){return false}
    let mut lines=s.lines();
    let header=if source{"DUNIT-PBC-SOURCE-FETCH-V1"}else{"DUNIT-PBC-FETCH-V1"};
    if lines.next()!=Some(header){return false}
    let Some(url)=lines.next().and_then(|v|v.strip_prefix("url="))else{return false};
    if !initial(url,if source{SOURCE_LEAF}else{BUNDLE_LEAF}){return false}
    if source {
        lines.eq(include_str!("pbc_bzip2_fetch.public.policy").lines().skip(2))
    } else {
        lines.next()==Some(BUNDLE_SIZE)&&lines.next()==Some(BUNDLE_SHA)&&lines.next().is_none()
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    const URL: &str="https://github.com/DunitOS/Dunit-PB/releases/download/reviewed-test/bzip2-1.0.8.tar.gz";
    #[test]fn exact_source_and_bundle_policy(){
        assert!(policy(include_bytes!("pbc_bzip2_fetch.github.policy"),true));
        let source=include_str!("pbc_bzip2_fetch.public.policy").replacen(
            "https://sourceware.org/pub/bzip2/bzip2-1.0.8.tar.gz",URL,1);
        assert!(policy(source.as_bytes(),true));
        let bundle=format!("DUNIT-PBC-FETCH-V1\nurl=https://github.com/DunitOS/Dunit-PB/releases/download/reviewed-test/bzip2.bundle\n{BUNDLE_SIZE}\n{BUNDLE_SHA}\n");
        assert!(policy(bundle.as_bytes(),false));
        assert!(!policy(bundle.as_bytes(),true));assert!(!policy(source.as_bytes(),false));
        for change in [source.replace("DunitOS","Other"),source.replace("Dunit-PB","dunit-os"),
            source.replace("810029","810030"),source.replace("github.com","github.com.invalid"),
            source.replace("reviewed-test","../"),source.replace("reviewed-test","tag%2Fother"),
            source.replace("https://","http://"),source.replace("tar.gz","tar.gz?token=bad")]{
            assert!(!policy(change.as_bytes(),true),"{change}");
        }
    }

}
