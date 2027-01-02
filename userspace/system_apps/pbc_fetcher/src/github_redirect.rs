//! Validate a raw, one-hop Release Location without permissive URL normalization.
const ASSET_PREFIX: &str = "https://release-assets.githubusercontent.com/github-production-release-asset/1511547130/";
/// Accept precisely the current public Release asset host and own repository
/// path, including a canonical item UUID and an opaque bounded signed query.
/// No hostname normalization, relative URL, fragment, userinfo, explicit port
/// or encoded path delimiters. The server-supplied query is never logged.
pub fn redirect_location(raw:&str)->bool{
    if raw.len()>4096{return false}
    let Some(rest)=raw.strip_prefix(ASSET_PREFIX)else{return false};
    let Some((uuid,query))=rest.split_once('?')else{return false};
    let bytes=uuid.as_bytes();
    if bytes.len()!=36 || !bytes.iter().enumerate().all(|(i,b)| {
        if matches!(i,8|13|18|23){*b==b'-'}else{b.is_ascii_hexdigit()&& !b.is_ascii_uppercase()}
    }) || query.is_empty() || query.len()>3072 {return false}
    // GitHub/asset CDN supplies signed, time-limited query data. Preserve it
    // byte-for-byte; never accept an unescaped delimiter/control or arbitrary
    // authority parser interpretation.
    let mut q=query.as_bytes().iter();
    while let Some(&b)=q.next(){
        if b==b'%' {
            if !q.next().is_some_and(|c|c.is_ascii_hexdigit())
                ||!q.next().is_some_and(|c|c.is_ascii_hexdigit()){return false}
        }else if !(b.is_ascii_alphanumeric()||b"._~!$&'()*+,;=:/-".contains(&b)){return false}
    }
    true
}

#[cfg(test)]
mod tests{
    use super::*;
    const TARGET:&str="https://release-assets.githubusercontent.com/github-production-release-asset/1511547130/00000000-1111-2222-3333-444444444444?sp=r&sig=test%3D&jwt=fixture";
    #[test]fn redirect_authority_and_exact_extent(){
        assert!(redirect_location(TARGET));
        for change in [TARGET.replace("https://","http://"),TARGET.replace(".com",".com.invalid"),
            TARGET.replace(".com",".com:443"),TARGET.replace(".com",".com@other.invalid"),
            TARGET.replace("release-assets","objects"),TARGET.replace("1511547130","1229935469"),
            TARGET.replace("asset/","asset/%2e%2e/"),TARGET.replace("fixture","%xx"),
            format!("{TARGET}#fragment"),format!("{TARGET}{}", "a".repeat(4096)),
            String::from("/github-production-release-asset/1511547130/anything")]{
            assert!(!redirect_location(&change),"{change}");
        }
    }
}
