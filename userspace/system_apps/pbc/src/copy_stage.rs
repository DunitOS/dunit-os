//! Fresh candidate data copy. This does not select or modify an active generation.
use super::{cap, d, listing, verify_file, verify_tree, File, Handle, Node, Result, Sha256, Tree};
use alloc::collections::BTreeMap;

const RW: u32 = d::RIGHT_READ | d::RIGHT_WRITE;
// Current DunitFS stores paths relative to its mount in 120 bytes. Preflight
// conservatively even on a volatile /persist; do not partially copy long paths.
pub(super) const DEST_PATH_LIMIT: usize = 120;

pub(super) fn valid_named_leaf(leaf: &str, prefix: &str) -> bool {
    leaf.strip_prefix(prefix).is_some_and(|suffix| !suffix.is_empty() && leaf.len() <= 48 &&
        suffix.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'))
}

pub(super) fn check_destination_leaf(leaf: &str, parent_len: usize, tree: &Tree<'_>) -> Result<()> {
    if !valid_named_leaf(leaf,"pbc-stage-") { return Err("invalid fresh stage name"); }
    let root_len = parent_len.checked_add(usize::from(parent_len!=0)).and_then(|n|n.checked_add(leaf.len())).ok_or("destination path limit")?;
    if root_len + "/review.json".len() > DEST_PATH_LIMIT { return Err("destination path exceeds current DunitFS limit"); }
    fn check(tree:&Tree<'_>, prefix:usize)->Result<()> {
        for (&name,node) in tree {
            let length=prefix+1+name.len();
            if length>DEST_PATH_LIMIT {return Err("destination path exceeds current DunitFS limit");}
            if let Node::Dir(children)=node {check(children,length)?;}
        }
        Ok(())
    }
    check(tree,root_len+"/packages".len())
}
pub fn destination_leaf<'a>(path:&'a str,tree:&Tree<'_>)->Result<&'a str>{
    let leaf=path.strip_prefix("/persist/").ok_or("destination must be /persist/pbc-stage-NAME")?;
    leaf.strip_prefix("pbc-stage-").ok_or("destination must be /persist/pbc-stage-NAME")?;
    check_destination_leaf(leaf,0,tree)?; Ok(leaf)
}

pub(super) fn relation(a: &Handle, b: &Handle) -> Result<cap::Relation> {
    let raw = cap::relation(a.0, b.0);
    if raw < 0 { return Err(d::error_name(raw)); }
    cap::Relation::from_raw(u32::try_from(raw).map_err(|_| "invalid relation")?)
        .ok_or("invalid relation")
}

pub(super) fn create(parent: &Handle, name: &str, kind: u32) -> Result<Handle> {
    // Existing backend CreateChild is exclusive. Never call OpenChild with
    // write rights or reuse an existing destination after EEXIST.
    Handle::new(cap::create_child(parent.0, name, kind, RW))
}

pub(super) fn sync(handle: &Handle) -> Result<()> {
    let result = cap::sync(handle.0);
    if result == 0 { Ok(()) } else { Err(d::error_name(result)) }
}

pub(super) fn write_all(handle: &Handle, mut offset: u64, mut data: &[u8]) -> Result<()> {
    while !data.is_empty() {
        let amount = data.len().min(4096);
        let raw = cap::write_at(handle.0, offset, &data[..amount]);
        if raw < 0 { return Err(d::error_name(raw)); }
        let count = raw as usize;
        if count == 0 || count > amount { return Err("invalid stage write count"); }
        offset += count as u64;
        data = &data[count..];
    }
    Ok(())
}

fn copy_file(source: &Handle, destination: &Handle, file: &File) -> Result<()> {
    if source.regular_size()? != file.size { return Err("source payload size changed"); }
    if destination.regular_size()? != 0 { return Err("fresh destination is not empty"); }
    let mut sha = Sha256::new();
    let mut offset = 0u64;
    let mut buffer = [0; 4096];
    while offset < file.size {
        let amount = (file.size - offset).min(buffer.len() as u64) as usize;
        let count = source.read_at(offset, &mut buffer[..amount])?;
        if count == 0 { return Err("short source payload"); }
        let bytes = &buffer[..count];
        sha.update(bytes);
        write_all(destination, offset, bytes)?;
        offset += count as u64;
    }
    source.finish_read(file.size)?;
    if sha.finalize() != file.sha { return Err("source payload changed during copy"); }
    // A close/Drop is not a durability receipt. Explicit Sync errors fail the
    // operation; do not retry failed writes or claim an atomic transfer.
    sync(destination)?;
    verify_file(destination, file)
}

fn copy_tree(source: &Handle, destination: &Handle, tree: &Tree<'_>) -> Result<()> {
    listing(source, tree)?;
    // Destination is newly created; check before writing to detect preexisting
    // or concurrently inserted content, rather than reusing it.
    listing(destination, &BTreeMap::new())?;
    for (&name, node) in tree {
        let input = source.child(name)?;
        match node {
            Node::Dir(children) => {
                let output = create(destination, name, d::FILE_TYPE_DIRECTORY)?;
                copy_tree(&input, &output, children)?;
            }
            Node::File(file) => {
                let output = create(destination, name, d::FILE_TYPE_FILE)?;
                copy_file(&input, &output, file)?;
            }
        }
    }
    listing(source, tree)?;
    listing(destination, tree)?;
    sync(destination)
}

fn fresh_root(parent:&Handle, source:&Handle, leaf:&str)->Result<Handle>{
    if parent.stat()?.file_type!=d::FILE_TYPE_DIRECTORY {return Err("not a staging parent");}
    match relation(source,parent)? {
        cap::Relation::Same|cap::Relation::SourceAncestor=>return Err("source overlaps staging parent"),
        cap::Relation::DestinationAncestor|cap::Relation::Unrelated|cap::Relation::DifferentBackend=>{},
    }
    let root=create(parent,leaf,d::FILE_TYPE_DIRECTORY)?;
    match relation(source,&root)? {
        cap::Relation::Unrelated|cap::Relation::DifferentBackend=>{},
        _=>return Err("source overlaps fresh destination"),
    }
    Ok(root)
}
pub fn copy_to_new(source:&Handle,tree:&Tree<'_>,manifest:&[u8],pin:[u8;32],leaf:&str)->Result<()> {
    let parent=Handle::new(cap::open("/persist",RW))?;
    let root=fresh_root(&parent,source,leaf)?;
    drop(parent); copy_into_new(root,source,tree,manifest,pin)
}
pub(super) fn copy_to_new_at(parent:&Handle,source:&Handle,tree:&Tree<'_>,manifest:&[u8],pin:[u8;32],leaf:&str)->Result<()> {
    let root=fresh_root(parent,source,leaf)?;
    copy_into_new(root,source,tree,manifest,pin)
}
fn copy_into_new(root:Handle,source:&Handle,tree:&Tree<'_>,manifest:&[u8],pin:[u8;32])->Result<()> {
    listing(&root, &BTreeMap::new())?;
    let packages = create(&root, "packages", d::FILE_TYPE_DIRECTORY)?;
    copy_tree(source, &packages, tree)?;
    verify_tree(&packages, tree)?;
    let review = create(&root, "review.json", d::FILE_TYPE_FILE)?;
    if review.regular_size()? != 0 { return Err("fresh review is not empty"); }
    let expected_manifest = File { size: manifest.len() as u64, sha: pin };
    write_all(&review, 0, manifest)?;
    sync(&review)?;
    verify_file(&review, &expected_manifest)?;
    // No ready/active marker. Only a later independent verify with the
    // external pin can admit this candidate. Interrupted roots are retained.
    let mut envelope = BTreeMap::new();
    envelope.insert("packages", Node::Dir(BTreeMap::new()));
    envelope.insert("review.json", Node::File(File { size: manifest.len() as u64, sha: pin }));
    listing(&root, &envelope)?;
    sync(&root)?;
    verify_tree(&packages, tree)?;
    verify_file(&review, &expected_manifest)?;
    listing(&root, &envelope)
}
