//! Actual native SDK graph/owner smoke in an ordinary x86 Process.
#![no_std]
#![no_main]
use dunit::{
    args, errno, fs,
    io::{Read, Write},
    process, resources::{Graph, Kind, Observation, Outcome, Ownership, ResourceId},
    system, time::Duration, Error, Result,
};

const APP: &str = "/app/native_resource_graph";
const ASSET: &str = "/assets/resource-graph-probe.txt";
const MISSING: &str = "/assets/resource-graph-not-installed";
const OUTPUT: &str = "/tmp/native-resource-graph.txt";

fn find(graph: &Graph, id: ResourceId) -> Result<Observation> {
    graph.snapshot()?.observations.into_iter().find(|entry| entry.id == id).ok_or(Error(errno::EIO))
}

#[dunit::main]
fn main() -> Result<()> {
    match args::args()?.get(1).map(|arg| arg.as_str()) {
        Some("child") => process::exit(37),
        Some("park") => {
            let mut message = [0; 2];
            // Actual IPC wake makes timeout deterministic independent of host timing.
            assert_eq!(libdunit::ipc_recv_blocking(&mut message, 0), 2);
            assert_eq!(&message, b"go");
            process::exit(38);
        }
        _ => {}
    }
    let baseline = system::stats()?.fs_open_handles;
    let graph = Graph::try_new(6)?;
    assert_eq!(graph.open_file(MISSING).err(), Some(Error(errno::ENOENT)));
    assert_eq!(graph.spawn_child(MISSING).err(), Some(Error(errno::ENOENT)));
    let empty = graph.snapshot()?;
    assert!(empty.observations.is_empty() && empty.missed == 0);

    let mut file = graph.open_file(ASSET)?;
    let file_id = file.id().ok_or(Error(errno::EIO))?;
    assert_eq!(find(&graph, file_id)?.kind, Kind::File);
    assert!(!graph.discard_retired(file_id));
    assert_eq!(system::stats()?.fs_open_handles, baseline+1);
    let mut bytes=[0;5];
    file.read_exact(&mut bytes)?;
    assert_eq!(&bytes,b"graph");
    file.seek(fs::SeekFrom::Start(0))?;
    assert_eq!(file.metadata()?.len,5);
    file.close()?;
    assert_eq!(find(&graph,file_id)?.ownership,Ownership::Consumed);
    assert_eq!(find(&graph,file_id)?.outcome,Outcome::CloseConfirmed);
    assert_eq!(system::stats()?.fs_open_handles,baseline);
    assert!(graph.discard_retired(file_id));

    let mut output=graph.create_file(OUTPUT)?;
    let output_id=output.id().ok_or(Error(errno::EIO))?;
    assert_ne!(file_id,output_id);
    output.write_all(&bytes)?;
    output.sync_all()?;
    output.close()?;
    assert_eq!(fs::read(OUTPUT)?,bytes);
    fs::remove_file(OUTPUT)?;
    assert_eq!(find(&graph,output_id)?.outcome,Outcome::CloseConfirmed);
    assert!(graph.discard_retired(output_id));

    let dropped=graph.open_file(ASSET)?;
    let drop_id=dropped.id().ok_or(Error(errno::EIO))?;
    drop(dropped);
    assert_eq!(find(&graph,drop_id)?.ownership,Ownership::WrapperDropped);
    assert_eq!(find(&graph,drop_id)?.outcome,Outcome::Unobserved);
    assert_eq!(system::stats()?.fs_open_handles,baseline);

    let handed=graph.track_file(fs::File::open(ASSET)?);
    let handed_id=handed.id().ok_or(Error(errno::EIO))?;
    let mut original=handed.into_inner();
    assert_eq!(find(&graph,handed_id)?.ownership,Ownership::HandedOff);
    assert_eq!(system::stats()?.fs_open_handles,baseline+1);
    original.read_exact(&mut bytes)?;
    assert_eq!(&bytes,b"graph");
    original.close()?;
    assert_eq!(system::stats()?.fs_open_handles,baseline);

    let disabled=Graph::try_new(0)?;
    let mut unobserved=disabled.open_file(ASSET)?;
    assert_eq!(unobserved.id(),None);
    unobserved.read_exact(&mut bytes)?;
    assert_eq!(&bytes,b"graph");
    unobserved.close()?;
    let omitted=disabled.snapshot()?;
    assert_eq!(omitted.missed,1);
    assert!(omitted.observations.is_empty());

    let mut child=graph.spawn_child_with_env(APP,&[APP,"child"],&[])?;
    let cid=child.id().ok_or(Error(errno::EIO))?;
    let status=child.wait()?;
    assert_eq!(status.code(),Some(37));
    assert_eq!(child.try_wait()?,Some(status));
    assert_eq!(find(&graph,cid)?.outcome,Outcome::ReapStatusObserved(status));
    assert_eq!(find(&graph,cid)?.ownership,Ownership::Held);
    drop(child);
    assert_eq!(find(&graph,cid)?.ownership,Ownership::WrapperDropped);
    assert_eq!(find(&graph,cid)?.outcome,Outcome::ReapStatusObserved(status));

    // Dropping a child observation does not reap it: the actual native parent
    // can still consume its exit status through the existing wait mechanism.
    let mut child=graph.spawn_child_with_env(APP,&[APP,"park"],&[])?;
    let pid=child.process_id();
    let cid=child.id().ok_or(Error(errno::EIO))?;
    let timeout=child.wait_timeout(Duration::ZERO)?;
    assert_eq!(timeout,None);
    assert_eq!(find(&graph,cid)?.outcome,Outcome::Unobserved);
    drop(child);
    assert_eq!(find(&graph,cid)?.ownership,Ownership::WrapperDropped);
    assert_eq!(find(&graph,cid)?.outcome,Outcome::Unobserved);
    assert_eq!(libdunit::ipc_send(pid,b"go"),2);
    let mut events=[libdunit::wait_set::Event::default()];
    assert_eq!(libdunit::wait_set::wait(&[libdunit::wait_set::Interest::process(pid,0)],&mut events,2_000_000_000),Ok(1));
    let mut status=libdunit::WaitStatus::empty();
    assert_eq!(libdunit::wait(pid,&mut status),pid as isize);
    assert!(status.exited()&&status.code==38);

    let pty=graph.open_pty()?;
    let pty_id=pty.id().ok_or(Error(errno::EIO))?;
    let mut child=pty.spawn(APP,&[APP,"child"],&[])?;
    let child_id=child.id().ok_or(Error(errno::EIO))?;
    assert_eq!(find(&graph,child_id)?.derived_from,Some(pty_id));
    assert_eq!(child.wait()?.code(),Some(37));
    drop(child);
    pty.close()?;
    assert_eq!(find(&graph,pty_id)?.outcome,Outcome::CloseConfirmed);
    assert_eq!(find(&graph,child_id)?.kind,Kind::Child);
    assert_eq!(system::stats()?.fs_open_handles,baseline);
    let final_graph=graph.snapshot()?;
    assert_eq!(final_graph.missed,0);
    assert_eq!(final_graph.discarded,2);
    assert_eq!(final_graph.observations.len(),6);
    dunit::println!("[NATIVE-RESOURCE-GRAPH] actual File close/drop/handoff, failed creation, bounded observation, Child wait/drop and PTY-derived child; VFS handle count restored PASS")?;
    Ok(())
}
