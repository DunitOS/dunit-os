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
    Bool,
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
                self.pos += 4; Ok(Value::Bool)
            }
            Some(b'f') if self.input[self.pos..].starts_with(b"false") => {
                self.pos += 5; Ok(Value::Bool)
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

fn package_name(name: &str) -> bool {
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

pub struct Review<'a> { pub tree: Tree<'a>, pub files: usize, pub bytes: u64 }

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
    let mut result = Review { tree: BTreeMap::new(), files: 0, bytes: 0 };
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
            if !matches!(row.remove("executable"), Some(Value::Bool)) { return Err("invalid executable declaration"); }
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
