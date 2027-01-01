//! Bounded parser for the ASCII subset of PB's offline-stage-review JSON.
//! No new persisted package format. Unknown fields and escapes are refused.
use alloc::{collections::{BTreeMap, BTreeSet}, vec::Vec};

pub const MAX_MANIFEST: usize = 128 * 1024;
const MAX_FILES: usize = 512;
const MAX_BYTES: u64 = 512 * 1024 * 1024;
pub type Result<T> = core::result::Result<T, &'static str>;

pub fn digest(text: &str) -> Result<[u8; 32]> {
    fn nibble(byte: u8) -> Result<u8> {
        match byte {
            b'0'..=b'9' => Ok(byte - b'0'),
            b'a'..=b'f' => Ok(byte - b'a' + 10),
            _ => Err("invalid SHA-256"),
        }
    }
    if text.len() != 64 { return Err("invalid SHA-256"); }
    let mut result = [0; 32];
    for (i, pair) in text.as_bytes().chunks_exact(2).enumerate() {
        result[i] = nibble(pair[0])? * 16 + nibble(pair[1])?;
    }
    if result == [0; 32] { return Err("invalid SHA-256"); }
    Ok(result)
}

#[derive(Debug)]
enum Value<'a> {
    Object(BTreeMap<&'a str, Value<'a>>),
    Array(Vec<Value<'a>>),
    Text(&'a str),
    UInt(u64),
    Bool(bool),
}
struct Parser<'a> { input: &'a [u8], pos: usize, budget: usize }
impl<'a> Parser<'a> {
    fn whitespace(&mut self) {
        while matches!(self.input.get(self.pos), Some(b' ' | b'\r' | b'\n' | b'\t')) {
            self.pos += 1;
        }
    }
    fn eat(&mut self, byte: u8) -> bool {
        self.whitespace();
        if self.input.get(self.pos) == Some(&byte) { self.pos += 1; true } else { false }
    }
    fn need(&mut self, byte: u8) -> Result<()> {
        if self.eat(byte) { Ok(()) } else { Err("invalid manifest JSON") }
    }
    fn text(&mut self) -> Result<&'a str> {
        self.need(b'"')?;
        let start = self.pos;
        loop {
            match self.input.get(self.pos).copied() {
                Some(b'"') => {
                    let end = self.pos;
                    self.pos += 1;
                    return core::str::from_utf8(&self.input[start..end]).map_err(|_| "invalid manifest string");
                }
                Some(b' '..=b'~') if self.input[self.pos] != b'\\' => self.pos += 1,
                _ => return Err("unsupported manifest string"),
            }
        }
    }
    fn value(&mut self, depth: usize) -> Result<Value<'a>> {
        if depth > 12 || self.budget == 0 { return Err("manifest complexity limit"); }
        self.budget -= 1;
        self.whitespace();
        match self.input.get(self.pos).copied() {
            Some(b'{') => {
                self.pos += 1;
                let mut out = BTreeMap::new();
                if !self.eat(b'}') {
                    loop {
                        let key = self.text()?;
                        self.need(b':')?;
                        let value = self.value(depth + 1)?;
                        if out.insert(key, value).is_some() { return Err("duplicate manifest key"); }
                        if self.eat(b'}') { break; }
                        self.need(b',')?;
                    }
                }
                Ok(Value::Object(out))
            }
            Some(b'[') => {
                self.pos += 1;
                let mut out = Vec::new();
                if !self.eat(b']') {
                    loop {
                        out.push(self.value(depth + 1)?);
                        if self.eat(b']') { break; }
                        self.need(b',')?;
                    }
                }
                Ok(Value::Array(out))
            }
            Some(b'"') => Ok(Value::Text(self.text()?)),
            Some(b'0'..=b'9') => {
                let start = self.pos;
                if self.input[self.pos] == b'0' { self.pos += 1; }
                else {
                    while matches!(self.input.get(self.pos), Some(b'0'..=b'9')) { self.pos += 1; }
                }
                let text = core::str::from_utf8(&self.input[start..self.pos]).map_err(|_| "invalid integer")?;
                Ok(Value::UInt(text.parse().map_err(|_| "integer overflow")?))
            }
            Some(b't') if self.input[self.pos..].starts_with(b"true") => {
                self.pos += 4; Ok(Value::Bool(true))
            }
            Some(b'f') if self.input[self.pos..].starts_with(b"false") => {
                self.pos += 5; Ok(Value::Bool(false))
            }
            _ => Err("unsupported manifest value"),
        }
    }
}

fn object<'a>(value: Value<'a>, n: usize) -> Result<BTreeMap<&'a str, Value<'a>>> {
    if let Value::Object(map) = value {
        if map.len() == n { return Ok(map); }
    }
    Err("unexpected manifest fields")
}
fn array<'a>(value: Value<'a>) -> Result<Vec<Value<'a>>> {
    if let Value::Array(values) = value { return Ok(values); }
    Err("expected manifest array")
}
fn text<'a>(map: &mut BTreeMap<&'a str, Value<'a>>, key: &str) -> Result<&'a str> {
    if let Some(Value::Text(s)) = map.remove(key) { return Ok(s); }
    Err("expected manifest text")
}
fn number(map: &mut BTreeMap<&str, Value<'_>>, key: &str) -> Result<u64> {
    if let Some(Value::UInt(n)) = map.remove(key) { return Ok(n); }
    Err("expected manifest integer")
}

#[derive(Debug)]
pub struct File { pub size: u64, pub sha: [u8; 32] }
#[derive(Debug)]
pub enum Node<'a> { Dir(Tree<'a>), File(File) }
pub type Tree<'a> = BTreeMap<&'a str, Node<'a>>;

fn insert<'a>(tree: &mut Tree<'a>, path: &[&'a str], file: File) -> Result<()> {
    let (&first, rest) = path.split_first().ok_or("empty artifact path")?;
    if rest.is_empty() {
        if tree.contains_key(first) { return Err("file ownership conflict"); }
        tree.insert(first, Node::File(file));
        return Ok(());
    }
    let node = tree.entry(first).or_insert_with(|| Node::Dir(BTreeMap::new()));
    match node {
        Node::Dir(children) => insert(children, rest, file),
        Node::File(_) => Err("file/directory ownership conflict"),
    }
}

pub(super) fn package_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 &&
        (name.as_bytes()[0].is_ascii_lowercase() || name.as_bytes()[0].is_ascii_digit()) &&
        name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"+._-".contains(&b))
}
fn path_parts(path: &str) -> Result<Vec<&str>> {
    let parts: Vec<_> = path.split('/').collect();
    if path.len() > 1024 || parts.len() > 16 ||
        parts.iter().any(|p| p.is_empty() || p.len() > 64 || *p == "." || *p == "..")
    { return Err("invalid artifact path"); }
    Ok(parts)
}

pub struct Review<'a> { pub tree: Tree<'a>, pub files: usize, pub bytes: u64,
    pub executables: BTreeSet<(&'a str,&'a str)> }

pub fn parse<'a>(input: &'a [u8], target: &str) -> Result<Review<'a>> {
    if input.len() > MAX_MANIFEST { return Err("manifest too large"); }
    let mut parser = Parser { input, pos: 0, budget: 12000 };
    let mut top = object(parser.value(0)?, 7)?;
    parser.whitespace();
    if parser.pos != input.len() || number(&mut top, "format")? != 1
        || text(&mut top, "kind")? != "offline-stage-review"
        || text(&mut top, "target")? != target
    { return Err("manifest context mismatch"); }
    for key in ["plan_sha256", "sdk_sha256", "abi_sha256"] { digest(text(&mut top, key)?)?; }
    let packages = array(top.remove("packages").ok_or("missing packages")?)?;
    if !top.is_empty() || packages.is_empty() || packages.len() > 128 {
        return Err("invalid package count");
    }
    let mut result = Review { tree: BTreeMap::new(), files: 0, bytes: 0, executables:BTreeSet::new() };
    let mut owners = BTreeSet::new();
    for package in packages {
        let mut package = object(package, 2)?;
        let name = text(&mut package, "name")?;
        if !package_name(name) || result.tree.contains_key(name) { return Err("invalid package identity"); }
        let rows = array(package.remove("files").ok_or("missing files")?)?;
        if rows.is_empty() || rows.len() > MAX_FILES { return Err("invalid file count"); }
        let mut tree = BTreeMap::new();
        for row in rows {
            let mut row = object(row, 4)?;
            let path = text(&mut row, "path")?;
            let parts = path_parts(path)?;
            let size = number(&mut row, "size")?;
            let sha = digest(text(&mut row, "sha256")?)?;
            // Dunit native FileStat has no mode field: validate the declaration,
            // not an unavailable native executable-bit fact.
            match row.remove("executable"){
                Some(Value::Bool(true))=>{result.executables.insert((name,path));},
                Some(Value::Bool(false))=>{},
                _=>return Err("invalid executable declaration"),
            }
            if !owners.insert(path) { return Err("duplicate artifact ownership"); }
            result.files += 1;
            result.bytes = result.bytes.checked_add(size).ok_or("stage byte overflow")?;
            if result.files > MAX_FILES || result.bytes > MAX_BYTES { return Err("stage size limit"); }
            insert(&mut tree, &parts, File { size, sha })?;
        }
        result.tree.insert(name, Node::Dir(tree));
    }
    for path in &owners {
        for (i, _) in path.match_indices('/') {
            if owners.contains(&path[..i]) { return Err("file/directory ownership conflict"); }
        }
    }
    Ok(result)
}

#[derive(Clone, Copy)]
pub(super) enum SourceSdk { Full, CompactC }
impl SourceSdk {
    pub(super) fn pin(self)->&'static str { match self {
        Self::Full=>"12955f582754713ff9558d39892664b841eb07593ae1a469f5e8f4fc2e31d650",
        Self::CompactC=>"10cd7e3b53c34959f69727e8323ef6db16a2eb1a11c2389dbf637fe0733e5f4b",
    }}
    fn count(self)->usize { match self { Self::Full=>2252, Self::CompactC=>560 } }
}

/// Only closed native recipes are admitted; no downloaded script can choose
/// compiler arguments or file paths. Each caller checks its external review pin.
#[derive(Clone, Copy)]
enum SourceRecipe { Bzip2, Zlib }
impl SourceRecipe {
    fn name(self)->&'static str { match self {Self::Bzip2=>"bzip2",Self::Zlib=>"zlib"} }
    fn plan(self)->&'static str { match self {
        Self::Bzip2=>"618e8eef5436c27bcdf41ade5777138ea1c3281ccec68b39e490fac637c00f59",
        Self::Zlib=>"99f43d3ec4316040fa873f8faa007bf93dafe2b1772947a4b55c57a432ea8970",
    }}
    fn source(self)->&'static str { match self {
        Self::Bzip2=>"ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269",
        Self::Zlib=>"b19d5724a253e50dee58620937ed1ca4e1fa2e6305baa18375afd56f2a2b9355",
    }}
    fn paths(self)->&'static [&'static str] { match self {
        Self::Bzip2=>&["blocksort.c","huffman.c","crctable.c","randtable.c","compress.c","decompress.c","bzlib.c","bzip2.c","bzlib.h","bzlib_private.h","LICENSE"],
        Self::Zlib=>&["LICENSE","adler32.c","compress.c","crc32.c","crc32.h","deflate.c","deflate.h","gzclose.c","gzguts.h","gzlib.c","gzread.c","gzwrite.c","infback.c","inffast.c","inffast.h","inffixed.h","inflate.c","inflate.h","inftrees.c","inftrees.h","example.c","trees.c","trees.h","uncompr.c","zconf.h","zlib.h","zlib.pc.in","zutil.c","zutil.h"],
    }}
    fn size_ok(self,path:&str,size:u64)->bool {
        if matches!(self,Self::Zlib)&&path=="crc32.h"{size==591_749}
        else {size!=0&&size<=128*1024}
    }
}
pub(super) fn parse_source(input:&[u8],sdk:SourceSdk)->Result<Tree<'_>>{
    parse_source_recipe(input,sdk,SourceRecipe::Bzip2)
}
pub(super) fn parse_zlib_source(input:&[u8])->Result<Tree<'_>>{
    parse_source_recipe(input,SourceSdk::CompactC,SourceRecipe::Zlib)
}
fn parse_source_recipe(input:&[u8],sdk:SourceSdk,recipe:SourceRecipe)->Result<Tree<'_>>{
    if input.len()>MAX_MANIFEST{return Err("source manifest size")}
    let mut p=Parser{input,pos:0,budget:512};let mut top=object(p.value(0)?,10)?;p.whitespace();
    if p.pos!=input.len()||number(&mut top,"format")?!=1||text(&mut top,"kind")?!="offline-source-review"
        ||text(&mut top,"name")?!=recipe.name()||text(&mut top,"origin")?!="dunit"||text(&mut top,"target")?!="x86_64"{
        return Err("source context mismatch")
    }
    for (key,expected) in [
        ("plan_sha256",recipe.plan()),
        ("sdk_sha256",sdk.pin()),
        ("abi_sha256","cc71f26bb443a90817cb52179c141ed136e5bbd4bcfddc232d8bf54894c1bf01"),
        ("source_sha256",recipe.source())]{
        if text(&mut top,key)?!=expected{return Err("source pin context mismatch")}
    }
    let rows=array(top.remove("files").ok_or("source files absent")?)?;
    if rows.len()!=recipe.paths().len()||!top.is_empty(){return Err("source inventory mismatch")}
    let mut tree=Tree::new();
    for row in rows{
        let mut row=object(row,3)?;let path=text(&mut row,"path")?;
        if !recipe.paths().contains(&path){return Err("source path outside fixed recipe")}
        let size=number(&mut row,"size")?;let sha=digest(text(&mut row,"sha256")?)?;
        if !recipe.size_ok(path,size)||tree.insert(path,Node::File(File{size,sha})).is_some(){return Err("invalid source inventory")}
    }
    Ok(tree)
}

pub(super) fn parse_sdk(input:&[u8],sdk:SourceSdk)->Result<Vec<(&str,[u8;32])>>{
    if input.len()>512*1024{return Err("SDK manifest size")}
    let mut p=Parser{input,pos:0,budget:12000};let rows=array(p.value(0)?)?;p.whitespace();
    if p.pos!=input.len()||rows.len()!=sdk.count(){return Err("SDK inventory count")}
    let mut out=Vec::new();let mut previous="";
    for row in rows{
        let mut row=object(row,2)?;let path=text(&mut row,"path")?;
        if path<=previous||path.len()>120||!path.starts_with("/clang-sdk/")&&!path.starts_with("/clang-res/include/")
            ||path_parts(path.trim_start_matches('/')).is_err(){return Err("SDK path mismatch")}
        let sha=digest(text(&mut row,"sha256")?)?;out.push((path,sha));previous=path;
    }
    Ok(out)
}
