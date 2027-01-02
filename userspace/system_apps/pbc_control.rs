//! Private userspace request grammar for the installed PBC operator shell.
pub const MAX_REQUEST:usize=512;
#[derive(Debug,PartialEq,Eq)]
pub enum Request<'a>{Init,InstallBinary,InstallSource,InstallZlibSource,RunBzip2Help,RunSelected{package:&'a str,head:&'a str,help:bool},Stage{input:&'a str,leaf:&'a str,pin:&'a str},Select{leaf:&'a str,pin:&'a str,head:&'a str},Rollback{leaf:&'a str,pin:&'a str,head:&'a str},Current{head:&'a str},Reconcile{before:&'a str,after:&'a str}}
fn name(v:&str)->bool{!v.is_empty()&&v.len()<=48&&v.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||matches!(b,b'-'|b'_'))}
fn stage(v:&str)->bool{v.len()<=48&&v.strip_prefix("pbc-stage-").is_some_and(name)}
fn pin(v:&str)->bool{v.len()==64&&v.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))&&v.bytes().any(|b|b!=b'0')}
fn head(v:&str)->bool{v=="none"||pin(v)}
/// Only these explicit command verbs belong to the private operator grammar.
/// Discovery, ordinary read-only verification and unknown CLI flags never
/// acquire this request channel just because the shell happens to hold it.
pub fn operator_verb(v:&str)->bool{
    matches!(v,"init"|"-i"|"run"|"stage"|"select"|"rollback"|"current"|"reconcile")
}
pub fn parse(raw:&[u8])->Result<Request<'_>,&'static str>{
    if raw.is_empty()||raw.len()>MAX_REQUEST{return Err("request length");}
    let t=core::str::from_utf8(raw).map_err(|_|"request encoding")?;
    if !t.bytes().all(|b|matches!(b,b' '..=b'~')){return Err("request encoding");}
    let mut args=t.split(' ');
    let cmd=args.next().ok_or("missing operation")?;
    if !operator_verb(cmd){return Err("unknown or invalid PBC request");}
    let mut parts=["";4];let mut len=0;
    for arg in args.by_ref(){if len==parts.len()||arg.is_empty(){return Err("invalid request arguments");}parts[len]=arg;len+=1;}
    let req=match (cmd,&parts[..len]){
        ("init",[])=>Request::Init,
        ("-i",["bzip2","--binary"])=>Request::InstallBinary,
        ("-i",["bzip2"])=>Request::InstallSource,
        ("-i",["zlib"])=>Request::InstallZlibSource,
        ("run",["bzip2","-h"])=>Request::RunBzip2Help,
        ("run",[package,"--head",h]) if name(package)&&pin(h)=>Request::RunSelected{package,head:h,help:false},
        ("run",[package,"-h","--head",h]) if name(package)&&pin(h)=>Request::RunSelected{package,head:h,help:true},
        ("stage",[input,leaf,p]) if name(input)&&stage(leaf)&&pin(p)=>Request::Stage{input,leaf,pin:p},
        ("select",[leaf,p,h]) if stage(leaf)&&pin(p)&&head(h)=>Request::Select{leaf,pin:p,head:h},
        ("rollback",[leaf,p,h]) if stage(leaf)&&pin(p)&&head(h)=>Request::Rollback{leaf,pin:p,head:h},
        ("current",[h]) if head(h)=>Request::Current{head:h},
        ("reconcile",[b,a]) if head(b)&&pin(a)=>Request::Reconcile{before:b,after:a},
        _=>return Err("unknown or invalid PBC request"),
    };Ok(req)
}
#[cfg(test)]
mod tests{
    use super::*;
    const PIN:&str="1111111111111111111111111111111111111111111111111111111111111111";
    #[test]fn ordinary_cli_is_not_an_operator_request(){
        for verb in ["-s","--search","--help","--verify-source","--fetch-source","--managed-once","-u",""]{
            assert!(!operator_verb(verb),"{verb}");
        }
        for verb in ["init","-i","run","stage","select","rollback","current","reconcile"] {
            assert!(operator_verb(verb),"{verb}");
        }
        assert!(parse(b"-s bzip2").is_err());
        assert!(parse(b"--search bzip2").is_err());
    }
    #[test]fn authorized_grammar(){
        assert_eq!(parse(b"init"),Ok(Request::Init));
        assert_eq!(parse(b"-i bzip2 --binary"),Ok(Request::InstallBinary));
        assert_eq!(parse(b"-i bzip2"),Ok(Request::InstallSource));
        assert_eq!(parse(b"-i zlib"),Ok(Request::InstallZlibSource));
        assert!(parse(b"-i zlib --binary").is_err());
        assert_eq!(parse(b"run bzip2 -h"),Ok(Request::RunBzip2Help));
        let run=format!("run zlib-proof --head {PIN}");
        assert_eq!(parse(run.as_bytes()),Ok(Request::RunSelected{package:"zlib-proof",head:PIN,help:false}));
        let help=format!("run bzip2 -h --head {PIN}");
        assert_eq!(parse(help.as_bytes()),Ok(Request::RunSelected{package:"bzip2",head:PIN,help:true}));
        let input=format!("stage a pbc-stage-a {PIN}");
        assert_eq!(parse(input.as_bytes()),Ok(Request::Stage{input:"a",leaf:"pbc-stage-a",pin:PIN}));
        for valid in [format!("select pbc-stage-a {PIN} none"),format!("rollback pbc-stage-a {PIN} {PIN}"),format!("current {PIN}"),format!("reconcile none {PIN}")]{
            assert!(parse(valid.as_bytes()).is_ok());
        }
    }
    #[test]fn refuses_unbounded_or_ambiguous_request(){
        for invalid in [format!("stage ../a pbc-stage-a {PIN}"),format!("stage a/b pbc-stage-a {PIN}"),format!("stage A pbc-stage-a {PIN}"),
            format!("stage a pbc-stage-a {}", "0".repeat(64)),format!("select pbc-stage-a {PIN} none extra"),format!("stage  a pbc-stage-a {PIN}"),
            format!("stage a pbc-stage-a {PIN}1"),format!("run ../zlib --head {PIN}"),format!("run zlib --head none"),format!("run zlib --output {PIN}"),"exec anything".to_string()]{
            assert!(parse(invalid.as_bytes()).is_err(),"{invalid}");
        }
        for raw in [b"init\0".as_slice(),b"init\n",b"\xff", &[b'a';MAX_REQUEST+1]]{assert!(parse(raw).is_err());}
    }
}
