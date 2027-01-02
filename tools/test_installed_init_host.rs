//! Run installed init's real policy with deterministic native I/O boundaries.
extern crate alloc;
#[path = "../userspace/system_apps/init/src/installed_policy.rs"]
mod policy;

use policy::{Data, Failure, FailureKind, Kind, NewEntry, Provisioned, CONFIG_PATH, MARKER_PATH};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq)]
enum Node { File(Vec<u8>), Directory, Device }

#[derive(Clone, Debug, Eq, PartialEq)]
enum Step { Mkdir(String), Sync(String), Rename(String) }

struct Disk {
    tree: BTreeMap<String, Node>,
    trace: Vec<Step>,
    fail_create: Option<(String, isize)>,
    fail_rename: Option<(String, isize)>,
    rival_config: bool,
}

impl Disk {
    fn new() -> Self {
        Self {
            tree: ["/", "/persist", "/users", "/var"].into_iter()
                .map(|path| (path.into(), Node::Directory)).collect(),
            trace: Vec::new(), fail_create: None, fail_rename: None, rival_config: false,
        }
    }

    fn put(&mut self, path: &str, data: &[u8]) {
        self.tree.insert(path.into(), Node::File(data.to_vec()));
    }

    fn file(&self, path: &str) -> Option<&[u8]> {
        match self.tree.get(path) { Some(Node::File(data)) => Some(data), _ => None }
    }

    fn create(&mut self, path: &str, node: Node) -> NewEntry {
        let parent = std::path::Path::new(path).parent().unwrap().to_str().unwrap();
        assert_eq!(self.tree.get(parent), Some(&Node::Directory), "parent of {path}");
        match self.tree.entry(path.into()) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert(node);
                NewEntry::Created
            }
            std::collections::btree_map::Entry::Occupied(_) => NewEntry::Exists,
        }
    }
}

impl Data for Disk {
    fn kind(&mut self, path: &str) -> Result<Option<Kind>, isize> {
        Ok(self.tree.get(path).map(|node| match node {
            Node::File(_) => Kind::File, Node::Directory => Kind::Directory, Node::Device => Kind::Other,
        }))
    }

    fn mkdir(&mut self, path: &str) -> Result<NewEntry, isize> {
        self.trace.push(Step::Mkdir(path.into()));
        Ok(self.create(path, Node::Directory))
    }

    fn matches(&mut self, path: &str, data: &[u8], sync: bool) -> Result<bool, isize> {
        let exact = self.file(path) == Some(data);
        if exact && sync {
            self.trace.push(Step::Sync(path.into()));
        }
        Ok(exact)
    }

    fn create_synced(&mut self, path: &str, data: &[u8]) -> Result<NewEntry, isize> {
        if let Some((prefix, errno)) = &self.fail_create {
            if path.starts_with(prefix) { return Err(*errno); }
        }
        let result = self.create(path, Node::File(data.to_vec()));
        if result == NewEntry::Created {
            self.trace.push(Step::Sync(path.into()));
        }
        Ok(result)
    }

    fn rename_new(&mut self, old: &str, new: &str) -> Result<NewEntry, isize> {
        if let Some((path, errno)) = &self.fail_rename {
            if new == path { return Err(*errno); }
        }
        if self.rival_config && new == CONFIG_PATH {
            self.put(new, b"existing\n");
            self.rival_config = false;
        }
        if self.tree.contains_key(new) {
            return Ok(NewEntry::Exists);
        }
        let file = self.tree.remove(old).expect("must rename a staged file");
        assert_eq!(self.create(new, file), NewEntry::Created);
        self.trace.push(Step::Rename(new.into()));
        Ok(NewEntry::Created)
    }
}

const MANIFEST: &str = "name = \"terminal\"\nexec = \"/system/bin/dsh\"\nrestart = \"on-failure\"\n";

#[test]
fn only_the_bounded_installed_terminal_manifest_is_accepted() {
    assert_eq!(policy::ARG, "--installed-system-v1");
    assert_eq!(policy::TERMINAL_MANIFEST, "/system/services/terminal.toml");
    assert_eq!(policy::SHELL, "/system/bin/dsh");
    assert!(policy::SHELL_ENV.contains(&"HOME=/users/1000/home"));
    assert!(policy::SHELL_ENV.iter().all(|env| !env.starts_with("DUNIT_NET_")));
    assert!(policy::valid_terminal_manifest(MANIFEST.as_bytes()));
    assert!(policy::valid_terminal_manifest(format!("# local session\n\n{MANIFEST}").as_bytes()));
    for rejected in [
        String::new(), MANIFEST.replace("/system/bin/dsh", "/persist/dsh"),
        MANIFEST.replace("on-failure", "always"), format!("{MANIFEST}name = \"terminal\"\n"),
        format!("{MANIFEST}net_device = 0\n"), format!("{MANIFEST}{}", " ".repeat(1024)),
    ] {
        assert!(!policy::valid_terminal_manifest(rejected.as_bytes()), "accepted {rejected:?}");
    }
    assert!(!policy::valid_terminal_manifest(&[0xff]));
}

#[test]
fn creates_directories_and_syncs_then_publishes_marker_last() {
    let mut disk = Disk::new();
    assert_eq!(policy::provision(&mut disk), Ok(Provisioned::Complete));
    for path in ["/users/1000/home", "/users/1000/config", "/users/1000/data", "/var/log", "/var/lib"] {
        assert_eq!(disk.tree[path], Node::Directory);
    }
    assert_eq!(disk.file(CONFIG_PATH), Some(b"profile=minimal-v1\n".as_slice()));
    assert_eq!(disk.file(MARKER_PATH), Some(b"schema=1\n".as_slice()));
    assert!(disk.trace.ends_with(&[
        Step::Sync(format!("{CONFIG_PATH}.dunit-pending.0")), Step::Rename(CONFIG_PATH.into()),
        Step::Sync(format!("{MARKER_PATH}.dunit-pending.0")), Step::Rename(MARKER_PATH.into()),
    ]));
    disk.trace.clear();
    disk.put(CONFIG_PATH, b"my config\n");
    assert_eq!(policy::provision(&mut disk), Ok(Provisioned::AlreadyComplete));
    assert_eq!(disk.file(CONFIG_PATH), Some(b"my config\n".as_slice()));
    assert!(disk.trace.is_empty());
    disk.tree.remove("/var/log");
    assert_eq!(policy::provision(&mut disk), Ok(Provisioned::Repaired));
    assert_eq!(disk.trace, [Step::Mkdir("/var/log".into())]);
}

#[test]
fn collisions_and_invalid_markers_do_not_claim_success() {
    let mut disk = Disk::new();
    disk.put(MARKER_PATH, b"schema=1\nextra");
    assert_eq!(policy::provision(&mut disk), Err(Failure { path: MARKER_PATH, kind: FailureKind::InvalidMarker }));
    assert!(disk.trace.is_empty());
    disk.tree.remove(MARKER_PATH);
    disk.tree.insert("/users/1000".into(), Node::Device);
    assert_eq!(policy::provision(&mut disk), Err(Failure { path: "/users/1000", kind: FailureKind::PathCollision }));
    assert_eq!(disk.tree["/users/1000"], Node::Device);
    assert_eq!(disk.file(MARKER_PATH), None);
}

#[test]
fn no_space_never_publishes_marker_and_partially_done_work_can_resume() {
    let mut disk = Disk::new();
    disk.fail_create = Some((MARKER_PATH.into(), -28));
    assert_eq!(policy::provision(&mut disk), Err(Failure { path: MARKER_PATH, kind: FailureKind::Io(-28) }));
    assert_eq!(disk.file(CONFIG_PATH), Some(b"profile=minimal-v1\n".as_slice()));
    assert_eq!(disk.file(MARKER_PATH), None);
    disk.put(CONFIG_PATH, b"edited before retry\n");
    disk.fail_create = None;
    assert_eq!(policy::provision(&mut disk), Ok(Provisioned::Complete));
    assert_eq!(disk.file(CONFIG_PATH), Some(b"edited before retry\n".as_slice()));
}

#[test]
fn interrupted_marker_rename_resyncs_exact_stage_and_ignores_wrong_stage() {
    let mut disk = Disk::new();
    let occupied = format!("{MARKER_PATH}.dunit-pending.0");
    disk.put(&occupied, b"different bytes");
    disk.fail_rename = Some((MARKER_PATH.into(), -5));
    assert_eq!(policy::provision(&mut disk), Err(Failure { path: MARKER_PATH, kind: FailureKind::Io(-5) }));
    assert_eq!(disk.file(MARKER_PATH), None);
    disk.trace.clear();
    disk.fail_rename = None;
    assert_eq!(policy::provision(&mut disk), Ok(Provisioned::Complete));
    assert_eq!(disk.trace, [Step::Sync(format!("{MARKER_PATH}.dunit-pending.1")), Step::Rename(MARKER_PATH.into())]);
    assert_eq!(disk.file(&occupied), Some(b"different bytes".as_slice()));
}

#[test]
fn no_replace_rename_preserves_a_config_that_appears_during_provisioning() {
    let mut disk = Disk::new();
    disk.rival_config = true;
    assert_eq!(policy::provision(&mut disk), Ok(Provisioned::Complete));
    assert_eq!(disk.file(CONFIG_PATH), Some(b"existing\n".as_slice()));
    assert!(disk.file(MARKER_PATH).is_some());
}

#[test]
fn occupied_temporary_names_are_bounded_and_left_intact() {
    let mut disk = Disk::new();
    for attempt in 0..4 {
        disk.put(&format!("{CONFIG_PATH}.dunit-pending.{attempt}"), b"not provisioner data");
    }
    assert_eq!(policy::provision(&mut disk), Err(Failure { path: CONFIG_PATH, kind: FailureKind::NoStagingName }));
    for attempt in 0..4 {
        assert_eq!(disk.file(&format!("{CONFIG_PATH}.dunit-pending.{attempt}")), Some(b"not provisioner data".as_slice()));
    }
    assert!(disk.file(CONFIG_PATH).is_none());
    assert!(disk.file(MARKER_PATH).is_none());
}


#[test]
fn protected_dwm_child_suffix_is_canonical_and_does_not_consume_grant_fields() {
    use policy::parse_dwm_child as parse;
    assert_eq!(parse(5,Some("init"),Some("--dwm-child-pid=123"),2),Some((4,123)));
    assert_eq!(parse(6,Some("init"),Some("--dwm-child-pid=123"),2),Some((5,123)));
    for arg in ["--dwm-child-pid=0","--dwm-child-pid=02","--dwm-child-pid=2","--dwm-child-pid=4294967296","--dwm-child-pid=+3","--dwm-child-pid=3x","--net-root-handle=3", ""] {
        assert_eq!(parse(5,Some("init"),Some(arg),2),None,"{arg}");
    }
    assert_eq!(parse(4,Some("init"),Some("--dwm-child-pid=123"),2),None);
    assert_eq!(parse(7,Some("init"),Some("--dwm-child-pid=123"),2),None);
    assert_eq!(parse(5,Some("dsh"),Some("--dwm-child-pid=123"),2),None);
}
