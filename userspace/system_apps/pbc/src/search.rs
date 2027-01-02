//! Read-only, bounded native projection of the enabled release snapshot.
//! Descriptions, commands and keywords are data, never shell input.
use alloc::{string::String, vec::Vec};
pub const INDEX: &str = include_str!("../catalog/dunit.idx");
type Result<T> = core::result::Result<T, &'static str>;

#[derive(Debug)]
pub struct Recipe<'a> {
    pub name: &'a str, pub version: &'a str, pub targets: &'a str,
    commands: &'a str, keywords: &'a str, pub description: &'a str,
    pub kind: &'a str, pub source_pin: &'a str,
}
pub struct Snapshot<'a> {
    pub origin: &'a str, pub commit: &'a str, pub rows: Vec<Recipe<'a>>,
}
fn token(s:&str)->bool{
    (1..=64).contains(&s.len())&&s.as_bytes()[0].is_ascii_alphanumeric()&&
    s.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b"+._-".contains(&b))
}
fn hex(s:&str,width:usize)->bool{
    s.len()==width&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))&&
    s.bytes().any(|b|b!=b'0')
}
fn list(s:&str,valid:impl Fn(&str)->bool)->bool{
    if s.is_empty(){return true}
    let mut previous="";let mut count=0;
    for word in s.split(','){
        count+=1;if count>32||!valid(word)||word<=previous{return false} previous=word;
    }
    true
}
fn display(s:&str,max:usize)->bool{
    !s.is_empty()&&s.len()<=max&&s.bytes().all(|b|(32..127).contains(&b))&&
    !s.starts_with(' ')&&!s.ends_with(' ')&&!s.contains("  ")
}
impl<'a> Snapshot<'a>{
    pub fn parse(raw:&'a str)->Result<Self>{
        if raw.len()>128*1024||!raw.ends_with('\n')||raw.contains('\r'){return Err("invalid snapshot size or framing")}
        let mut lines=raw.split_terminator('\n');
        let mut header=lines.next().ok_or("missing snapshot")?.split('\t');
        if header.next()!=Some("DUNIT-PBC-SEARCH-V1"){return Err("unknown snapshot format")}
        let origin=header.next().filter(|s|token(s)).ok_or("invalid source ID")?;
        let commit=header.next().filter(|s|hex(s,40)).ok_or("invalid commit")?;
        let count=header.next().and_then(|s|s.parse::<usize>().ok()).filter(|n|(1..=256).contains(n)).ok_or("invalid row count")?;
        if header.next().is_some(){return Err("unexpected header fields")}
        let mut rows=Vec::with_capacity(count);let mut last="";
        for row in lines{
            if rows.len()==count{return Err("extra snapshot row")}
            let mut fields=row.split('\t');
            let name=fields.next().filter(|s|token(s)&&*s>last).ok_or("unordered or invalid name")?;last=name;
            let version=fields.next().filter(|s|display(s,64)).ok_or("invalid version")?;
            let targets=fields.next().filter(|s|!s.is_empty()&&list(s,|x|matches!(x,"aarch64"|"x86_64"))).ok_or("invalid targets")?;
            let commands=fields.next().filter(|s|list(s,token)).ok_or("invalid commands")?;
            let keywords=fields.next().filter(|s|list(s,|k|token(k)&&k.split('-').all(|w|!w.is_empty()&&w.bytes().all(|b|b.is_ascii_lowercase())))).ok_or("invalid keywords")?;
            let description=fields.next().filter(|s|display(s,512)).ok_or("invalid description")?;
            let kind=fields.next().filter(|s|matches!(*s,"archive"|"git")).ok_or("invalid source kind")?;
            let source_pin=fields.next().filter(|s|hex(s,if kind=="archive"{64}else{40})).ok_or("invalid source pin")?;
            fields.next().filter(|s|hex(s,64)).ok_or("invalid recipe hash")?;
            if fields.next().is_some(){return Err("unexpected recipe fields")}
            rows.push(Recipe{name,version,targets,commands,keywords,description,kind,source_pin});
        }
        if rows.len()!=count{return Err("missing snapshot row")}
        Ok(Self{origin,commit,rows})
    }
    pub fn search(&self,query:&str)->Result<Vec<&Recipe<'a>>>{
        if query.len()>128 || !query.bytes().all(|b|b==b' '||(33..127).contains(&b)){
            return Err("query must be 1-128 printable ASCII bytes")
        }
        let query=query.to_ascii_lowercase();
        let words:Vec<&str>=query.split_whitespace().collect();
        if words.is_empty() || words.len()>16{return Err("expected 1-16 query words")}
        let needle=words.join(" ");let mut hits=Vec::new();
        for r in &self.rows{
            let rank=if r.name==needle||r.commands.split(',').any(|s|s==needle){0}
            else if r.keywords.split(',').any(|s|s==needle){1}else{
                let desc=r.description.to_ascii_lowercase();
                if !words.iter().all(|w|r.name.contains(w)||desc.contains(w)
                    ||r.commands.split(',').chain(r.keywords.split(',')).any(|f|f.contains(w))){continue}
                2
            };
            hits.push((rank,r))
        }
        hits.sort_unstable_by_key(|(rank,r)|(*rank,r.name));
        Ok(hits.into_iter().map(|(_,r)|r).collect())
    }
    pub fn lookup(&self,name:&str)->Option<&Recipe<'a>>{
        let bare=match name.split_once('/'){
            Some((source,package)) if source==self.origin=>package,
            Some(_)=>return None,None=>name
        };
        self.rows.binary_search_by_key(&bare,|r|r.name).ok().map(|i|&self.rows[i])
    }
}
pub fn query<'a>(args:impl Iterator<Item=&'a str>)->Result<String>{
    let mut q=String::new();
    for arg in args{
        if q.len().checked_add(arg.len()+usize::from(!q.is_empty())).is_none_or(|n|n>128){return Err("query too long")}
        if !q.is_empty(){q.push(' ')}q.push_str(arg);
    }
    Ok(q)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn real_snapshot_search_case_and_multiword(){
        let c=Snapshot::parse(INDEX).unwrap();assert_eq!(c.rows.len(),71);
        assert_eq!(c.search(" FFproBE ").unwrap()[0].name,"ffmpeg");
        assert_eq!(c.search("bzIP2").unwrap()[0].name,"bzip2");
        assert!(c.search("unfindable-missing").unwrap().is_empty());
        assert_eq!(c.search("lossless compression").unwrap()[0].name,"bzip2");
        assert!(c.lookup("dunit/bzip2").is_some());assert!(c.lookup("other/bzip2").is_none());
    }
    #[test]fn malformed_snapshot_rejected_before_output(){
        for raw in [INDEX.replace("DUNIT-PBC-SEARCH-V1","unknown"),INDEX.replacen("\t71\n","\t72\n",1),
            INDEX.replacen("\tbzip2\t","\tBAD\t",1),INDEX.replace("\tx86_64\t","\tunknown\t"),
            INDEX.replacen("bzip2\t1.0.8\t","a/escape\t1.0.8\t",1),
            INDEX.replacen("Native bzip2","Native\u{1b}bzip2",1),INDEX.replacen("2744227e","ZZ44227e",1)]{
            assert!(Snapshot::parse(&raw).is_err())
        }
        let c=Snapshot::parse(INDEX).unwrap();
        for q in ["","  ","a\x1b","a\n","ⓐ"]{assert!(c.search(q).is_err())}
    }
}
