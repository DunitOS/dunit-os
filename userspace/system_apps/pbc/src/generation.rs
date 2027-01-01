//! User-pinned, inert generation selection over existing scoped filesystem ops.
//! No loader, privilege, ownership or boot policy is changed here.
use super::{cap, d, listing, read_manifest_handle, verify_file, verify_tree, File, Handle, Node, Result, Tree};
use super::copy_stage::{create, relation, sync, valid_named_leaf, write_all};
use alloc::{collections::BTreeMap, format, string::String, vec, vec::Vec};
use dunit_tls_core::crypto::sha256;

const RW: u32 = d::RIGHT_READ | d::RIGHT_WRITE;
const MAGIC: &str = "PBC-GENERATION-1";
const MAX_RECORDS: usize = 64;
const MAX_RECORD_BYTES: usize = 256;
type Hash = [u8; 32];

fn hex(hash: &Hash) -> String {
    const HEX: &[u8] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &byte in hash {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 15) as usize] as char);
    }
    out
}
fn head_text(value: Option<Hash>) -> String {
    value.map(|h| hex(&h)).unwrap_or_else(|| "none".into())
}
fn head_pin(text: &str) -> Result<Option<Hash>> {
    if text == "none" { Ok(None) } else { super::digest(text).map(Some) }
}
fn leaf<'a>(path: &'a str, prefix: &str) -> Result<&'a str> {
    let name = path.strip_prefix("/persist/").ok_or("generation paths must be direct children of /persist")?;
    if !valid_named_leaf(name, prefix) { return Err("invalid generation or control name"); }
    Ok(name)
}
fn number(text: &str) -> Result<usize> {
    if text.len() != 6 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid generation sequence");
    }
    let n: usize = text.parse().map_err(|_| "invalid generation sequence")?;
    if n == 0 || n > MAX_RECORDS { return Err("generation record limit"); }
    Ok(n)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Action { Select, Rollback }
impl Action {
    fn text(self) -> &'static str { match self { Self::Select => "select", Self::Rollback => "rollback" } }
}
#[derive(Clone)]
struct Record {
    seq: usize,
    action: Action,
    candidate: String,
    manifest: Hash,
    previous: Option<Hash>,
    hash: Hash,
}
impl Record {
    fn bytes(&self) -> Vec<u8> {
        format!("{MAGIC}\n{:06}\n{}\n{}\n{}\n{}\n", self.seq, self.action.text(),
                self.candidate, hex(&self.manifest), head_text(self.previous)).into_bytes()
    }
    fn new(seq: usize, action: Action, candidate: &str, manifest: Hash, previous: Option<Hash>) -> Self {
        let mut record = Self { seq, action, candidate: candidate.into(), manifest, previous, hash: [0; 32] };
        record.hash = sha256(&record.bytes());
        record
    }
    fn parse(raw: &[u8]) -> Result<Self> {
        let text = core::str::from_utf8(raw).map_err(|_| "invalid generation record")?;
        let mut lines = text.strip_suffix('\n').ok_or("incomplete generation record")?.split('\n');
        if lines.next() != Some(MAGIC) { return Err("invalid generation record format"); }
        let seq = number(lines.next().ok_or("missing generation sequence")?)?;
        let action = match lines.next() {
            Some("select") => Action::Select,
            Some("rollback") => Action::Rollback,
            _ => return Err("invalid generation action"),
        };
        let candidate = lines.next().ok_or("missing generation candidate")?;
        if !valid_named_leaf(candidate, "pbc-stage-") { return Err("invalid generation candidate"); }
        let manifest = super::digest(lines.next().ok_or("missing manifest pin")?)?;
        let previous = head_pin(lines.next().ok_or("missing previous pin")?)?;
        if lines.next().is_some() { return Err("extra generation record data"); }
        let record = Self::new(seq, action, candidate, manifest, previous);
        if record.bytes().as_slice() != raw { return Err("noncanonical generation record"); }
        Ok(record)
    }
}
fn read_record(file: &Handle) -> Result<Record> {
    let len = file.regular_size()?;
    if len == 0 || len > MAX_RECORD_BYTES as u64 { return Err("invalid generation record length"); }
    let mut data = vec![0; len as usize];
    let mut offset = 0;
    while offset < data.len() {
        let n = file.read_at(offset as u64, &mut data[offset..])?;
        if n == 0 { return Err("short generation record"); }
        offset += n;
    }
    file.finish_read(len)?;
    Record::parse(&data)
}
fn validate_next(records: &[Record], next: &Record) -> Result<()> {
    if next.seq != records.len()+1 || next.seq > MAX_RECORDS ||
        next.previous != records.last().map(|r| r.hash) {
        return Err("generation chain mismatch");
    }
    if records.last().is_some_and(|r| r.candidate == next.candidate) {
        return Err("generation already selected");
    }
    let known = records.iter().find(|r| r.candidate == next.candidate);
    match (next.action, known) {
        (Action::Select, None) => Ok(()),
        (Action::Rollback, Some(old)) if old.manifest == next.manifest => Ok(()),
        _ => Err("selection must be fresh or rollback must reference a prior exact generation"),
    }
}

struct Journal { records: Vec<Record>, pending: Option<usize> }
impl Journal {
    fn head(&self) -> Option<Hash> { self.records.last().map(|r| r.hash) }
    fn require_head(&self, expected: Option<Hash>) -> Result<()> {
        if self.head() != expected { return Err("trusted generation head mismatch"); }
        Ok(())
    }
}
fn commit_name(seq: usize) -> String { format!("commit-{seq:06}") }
fn pending_name(seq: usize) -> String { format!("pending-{seq:06}") }
fn names(control: &Handle) -> Result<(Vec<usize>, Option<usize>)> {
    if control.stat()?.file_type != d::FILE_TYPE_DIRECTORY { return Err("not a generation control directory"); }
    let mut entries = vec![d::DirEntry::empty(); MAX_RECORDS + 1];
    let raw = cap::readdir(control.0, &mut entries);
    if raw < 0 { return Err(d::error_name(raw)); }
    if raw as usize > entries.len() { return Err("generation control entry limit"); }
    let mut committed = Vec::new();
    let mut pending = None;
    for entry in &entries[..raw as usize] {
        if entry.file_type != d::FILE_TYPE_FILE || entry.name_len == 0 || entry.name_len > entry.name.len() {
            return Err("unexpected generation control entry");
        }
        let name = core::str::from_utf8(&entry.name[..entry.name_len]).map_err(|_| "invalid control entry")?;
        if let Some(seq) = name.strip_prefix("commit-") {
            committed.push(number(seq)?);
        } else if let Some(seq) = name.strip_prefix("pending-") {
            if pending.replace(number(seq)?).is_some() { return Err("multiple pending generations"); }
        } else { return Err("unknown generation control entry"); }
    }
    committed.sort_unstable();
    for (index, seq) in committed.iter().enumerate() {
        if *seq != index+1 { return Err("generation sequence gap or duplicate"); }
    }
    if let Some(seq) = pending {
        if seq != committed.len()+1 { return Err("pending generation sequence mismatch"); }
    }
    Ok((committed, pending))
}
fn scan(control: &Handle) -> Result<Journal> {
    let (committed, pending) = names(control)?;
    let mut records = Vec::new();
    for &seq in &committed {
        let record = read_record(&control.child(&commit_name(seq))?)?;
        validate_next(&records, &record)?;
        records.push(record);
    }
    if names(control)? != (committed, pending) { return Err("generation control changed"); }
    Ok(Journal { records, pending })
}

fn candidate_review(parent:&Handle, control: &Handle, record: &Record) -> Result<Vec<u8>> {
    let root = parent.child(&record.candidate)?;
    if relation(control, &root)? != cap::Relation::Unrelated {
        return Err("generation and control must be separate on same backing");
    }
    let review = root.child("review.json")?;
    let manifest = read_manifest_handle(&review, &record.manifest)?;
    #[cfg(target_arch="x86_64")]
    let target = "x86_64";
    #[cfg(target_arch="aarch64")]
    let target = "aarch64";
    let parsed = super::manifest::parse(&manifest, target)?;
    let mut envelope: Tree<'_> = BTreeMap::new();
    envelope.insert("packages", Node::Dir(BTreeMap::new()));
    envelope.insert("review.json", Node::File(File{size: manifest.len() as u64, sha: record.manifest}));
    listing(&root, &envelope)?;
    verify_tree(&root.child("packages")?, &parsed.tree)?;
    verify_file(&review, &File{size: manifest.len() as u64, sha: record.manifest})?;
    listing(&root, &envelope)?;
    Ok(manifest)
}
fn candidate(parent:&Handle,control:&Handle,record:&Record)->Result<()> {
    candidate_review(parent,control,record).map(|_|())
}
fn verify_head(parent:&Handle, control: &Handle, journal: &Journal) -> Result<()> {
    if let Some(record) = journal.records.last() { candidate(parent,control, record)?; }
    Ok(())
}
fn verify_predecessor(parent:&Handle, control: &Handle, journal: &Journal) -> Result<()> {
    if let Some(record) = journal.records.iter().rev().nth(1) { candidate(parent,control, record)?; }
    Ok(())
}

fn open_control(parent:&Handle,name:&str,rights:u32)->Result<Handle>{
    if !valid_named_leaf(name,"pbc-generations-") {return Err("invalid generation control name");}
    Handle::new(cap::open_child(parent.0,name,rights))
}
fn init(parent:&Handle,name:&str)->Result<()> {
    let control=create(parent,name,d::FILE_TYPE_DIRECTORY)?;
    sync(&control)?; listing(&control,&BTreeMap::new())?;
    d::println("[PBC-GEN] new empty control; trusted head=none"); Ok(())
}

fn planned(before: Option<Hash>, after: Hash) {
    d::println(&format!("[PBC-GEN] planned head={}; new record={}", head_text(before), hex(&after)));
}
fn publish(parent:&Handle, control: &Handle, pending: &Handle, record: &Record) -> Result<()> {
    let current = scan(control)?;
    current.require_head(record.previous)?;
    if current.pending != Some(record.seq) { return Err("pending generation missing"); }
    validate_next(&current.records, record)?;
    let actual = read_record(pending)?;
    if actual.hash != record.hash { return Err("pending generation pin mismatch"); }
    sync(pending)?;
    verify_file(pending, &File{size:record.bytes().len() as u64,sha:record.hash})?;
    let rechecked = scan(control)?;
    rechecked.require_head(record.previous)?;
    if rechecked.pending != Some(record.seq) ||
       relation(pending, &control.child(&pending_name(record.seq))?)? != cap::Relation::Same {
        return Err("pending generation changed");
    }
    let moved = cap::move_to(pending.0, control.0, &commit_name(record.seq));
    if moved != 0 {
        d::println(&format!("[PBC-GEN] publication uncertain: {}; no retry", d::error_name(moved)));
        return Err("reconcile exact before/after pins after recovery");
    }
    if sync(control).is_err() { return Err("publication uncertain; reconcile after recovery"); }
    let readback = scan(control).map_err(|_| "publication uncertain; reconcile after recovery")?;
    if readback.head()!=Some(record.hash) || readback.pending.is_some() {
        return Err("publication uncertain; reconcile after recovery");
    }
    verify_head(parent,control,&readback).map_err(|_| "selected bytes not verified; reconcile after recovery")?;
    verify_predecessor(parent,control,&readback).map_err(|_| "prior bytes not verified; reconcile after recovery")?;
    d::println(&format!("[PBC-GEN] selected {} head={}; record synced/read back; no OS activation", record.candidate, hex(&record.hash)));
    Ok(())
}
fn select(parent:&Handle,control_name:&str,stage:&str,manifest:&str,expected:&str,action:Action)->Result<()> {
    if !valid_named_leaf(stage,"pbc-stage-") {return Err("invalid generation candidate");}
    let pin = super::digest(manifest)?;
    let expected = head_pin(expected)?;
    let control = open_control(parent,control_name,RW)?;
    let journal = scan(&control)?;
    journal.require_head(expected)?;
    if journal.pending.is_some() { return Err("pending generation requires explicit reconciliation"); }
    verify_head(parent,&control,&journal)?;
    let record = Record::new(journal.records.len()+1, action, stage, pin, expected);
    validate_next(&journal.records,&record)?;
    candidate(parent,&control,&record)?;
    planned(expected, record.hash);
    let pending = create(&control,&pending_name(record.seq),d::FILE_TYPE_FILE)?;
    if pending.regular_size()? != 0 { return Err("fresh pending file not empty"); }
    write_all(&pending,0,&record.bytes())?;
    publish(parent,&control,&pending,&record)
}
fn current(parent:&Handle,control_name:&str,expected:&str)->Result<()> {
    let control = open_control(parent,control_name,d::RIGHT_READ)?;
    let journal = scan(&control)?;
    journal.require_head(head_pin(expected)?)?;
    if journal.pending.is_some() { return Err("pending generation requires explicit reconciliation"); }
    verify_head(parent,&control,&journal)?;
    match journal.records.last() {
        Some(record) => d::println(&format!("[PBC-GEN] current {} head={}; bytes verified only", record.candidate, hex(&record.hash))),
        None => d::println("[PBC-GEN] no committed selection; head=none"),
    }
    Ok(())
}
/// Resolve an explicitly pinned selection, never an ambient "latest".
/// The caller checks the root is the protected installed store before launch.
pub(super) fn selected_program(parent:&Handle,root_path:&str,control_name:&str,expected:&str,package:&str)->Result<String>{
    if !super::manifest::package_name(package){return Err("invalid package identity")}
    let pin=super::digest(expected)?;
    let control=open_control(parent,control_name,d::RIGHT_READ)?;
    let journal=scan(&control)?;
    journal.require_head(Some(pin))?;
    if journal.pending.is_some(){return Err("pending generation requires explicit reconciliation")}
    let record=journal.records.last().ok_or("no committed selection")?;
    let raw=candidate_review(parent,&control,record)?;
    let review=super::manifest::parse(&raw,super::live::target())?;
    let executable=format!("app/{package}");
    if !review.executables.iter().any(|&(owner,path)|owner==package&&path==executable){
        return Err("selected generation has no declared package executable")
    }
    d::println(&format!("[PBC-GEN] current {} head={}; bytes verified only",record.candidate,hex(&record.hash)));
    Ok(format!("{root_path}/{}/packages/{package}/{executable}",record.candidate))
}
fn reconcile(parent:&Handle,control_name:&str,before:&str,after:&str)->Result<()> {
    let before = head_pin(before)?;
    let after = super::digest(after)?;
    if before == Some(after) { return Err("reconciliation pins must differ"); }
    let control = open_control(parent,control_name,RW)?;
    let journal = scan(&control)?;
    if journal.head() == Some(after) {
        let last = journal.records.last().ok_or("missing published generation")?;
        if last.previous != before || journal.pending.is_some() { return Err("unexpected reconciliation history"); }
        verify_head(parent,&control,&journal)?;
        verify_predecessor(parent,&control,&journal)?;
        sync(&control).map_err(|_| "reconciliation sync failed; remount and retry exact pins")?;
        let checked = scan(&control)?;
        checked.require_head(Some(after))?;
        if checked.pending.is_some() { return Err("unexpected pending after reconciliation"); }
        verify_head(parent,&control,&checked)?;
        verify_predecessor(parent,&control,&checked)?;
        d::println(&format!("[PBC-GEN] reconciled committed {} head={}; no OS activation", last.candidate,hex(&after)));
        return Ok(());
    }
    journal.require_head(before)?;
    verify_head(parent,&control,&journal)?;
    if let Some(seq) = journal.pending {
        let name = pending_name(seq);
        let pending = Handle::new(cap::open_child(control.0,&name,RW))?;
        let record = read_record(&pending)?;
        if record.hash != after { return Err("pending record differs from trusted planned pin; retained"); }
        validate_next(&journal.records,&record)?;
        candidate(parent,&control,&record)?;
        planned(before,after);
        return publish(parent,&control,&pending,&record);
    }
    d::println(&format!("[PBC-GEN] no new committed record; retained head={}",head_text(before)));
    Ok(())
}

fn arg(n: usize) -> Result<&'static str> { d::arg(n).ok_or("missing generation argument") }
pub fn is_command(value: Option<&str>) -> bool {
    matches!(value, Some("--init-generations"|"--activate"|"--rollback"|"--current"|"--reconcile"))
}
pub(super) fn run_at(parent:&Handle,parent_len:usize,args:&[&str])->Result<()> {
    let control=args.get(1).ok_or("missing generation control")?;
    if !valid_named_leaf(control,"pbc-generations-") {return Err("invalid generation control name");}
    // Include longest pending/commit record component before any creation.
    let base=parent_len.checked_add(usize::from(parent_len!=0)).and_then(|n|n.checked_add(control.len())).ok_or("generation path limit")?;
    if base+"/pending-000001".len()>super::copy_stage::DEST_PATH_LIMIT {return Err("generation control path exceeds current DunitFS limit");}
    match args {
        ["--init-generations",name]=>init(parent,name),
        ["--activate",name,stage,pin,head]=>select(parent,name,stage,pin,head,Action::Select),
        ["--rollback",name,stage,pin,head]=>select(parent,name,stage,pin,head,Action::Rollback),
        ["--current",name,head]=>current(parent,name,head),
        ["--reconcile",name,before,after]=>reconcile(parent,name,before,after),
        _=>Err("invalid generation arguments; explicit external manifest and head pins required"),
    }
}
pub fn run()->Result<()> {
    let cmd=arg(1)?;
    let control=leaf(arg(2)?,"pbc-generations-")?;
    let rights=if cmd=="--current" {d::RIGHT_READ}else{RW};
    let parent=Handle::new(cap::open("/persist",rights))?;
    match (cmd,d::argc()) {
        ("--init-generations",3)=>run_at(&parent,0,&[cmd,control]),
        ("--activate"|"--rollback",6)=>run_at(&parent,0,&[cmd,control,leaf(arg(3)?,"pbc-stage-")?,arg(4)?,arg(5)?]),
        ("--current",4)=>run_at(&parent,0,&[cmd,control,arg(3)?]),
        ("--reconcile",5)=>run_at(&parent,0,&[cmd,control,arg(3)?,arg(4)?]),
        _=>Err("invalid generation arguments; explicit external manifest and head pins required"),
    }
}
