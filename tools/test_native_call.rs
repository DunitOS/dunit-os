#![allow(dead_code)]
#[path = "../kernel/src/native_call.rs"] mod native_call;
#[path = "../userspace/libdunit/src/errno_numbers.rs"] mod userspace_errno;
#[path = "../userspace/libdunit/src/syscall_numbers.rs"] mod user;
use native_call::{CallSite, NativeCall, numbers::*};

#[test]
fn every_manifest_id_decodes_exactly_including_reserved_holes() {
    let source=include_str!("../abi/syscalls.abi");
    let mut defined=std::collections::BTreeMap::new();
    for line in source.lines() {
        let line=line.split('#').next().unwrap().trim();
        if line.is_empty(){continue;}
        let mut words=line.split_whitespace();
        let id=words.next().unwrap().parse::<u64>().unwrap();
        let name=words.next().unwrap();
        assert!(defined.insert(id,name).is_none());
    }
    assert_eq!(defined.len(),123);
    assert_eq!(defined.get(&120),Some(&"PathAccess"));
    assert_eq!(defined.get(&121),Some(&"NetHelperLease"));
    assert_eq!(defined.get(&122),Some(&"NetHelperClaim"));
    assert_eq!(defined.get(&123),Some(&"WorkspaceOp"));
    assert_eq!(defined.get(&119),Some(&"DisplayGpuOp"));
    for id in 0..=1024 {
        let expected=defined.get(&id).copied().filter(|&name|
            name!="SmokeDone" || cfg!(feature="boot-smoke-tests"));
        let actual=NativeCall::new(id,[0;6]).decode();
        assert_eq!(actual.map(|s|format!("{s:?}")).as_deref(),expected);
        if let Some(s)=actual{assert_eq!(s as u64,id);}
    }
    for id in [u64::MAX,1<<32,(1<<63)|17]{
        assert_eq!(NativeCall::new(id,[0;6]).decode(),None);
    }
}
#[test]
fn errno_values_match_existing_userspace_negative_wire_values() {
    macro_rules! same {($($n:ident),*)=>{$(assert_eq!($n,userspace_errno::$n as i64);)*}}
    same!(E2BIG,ENOEXEC,EFAULT,EINVAL,EBADF,ESRCH,ENOSYS,ENOTEMPTY,EFBIG,ESPIPE,
        ENAMETOOLONG,ENOENT,EACCES,EEXIST,ENOTDIR,EISDIR,EIO,ENFILE,EOPNOTSUPP,
        ECHILD,EAGAIN,ENOMEM,ENOSPC,EINTR,EMSGSIZE,ENOBUFS,EPERM,EBUSY,EPIPE);
}
#[test]
fn x86_saved_restart_context_preserves_original_number_args_and_pc_pair() {
    let args=[u64::MAX,1,2,3,4,0x778899aa];
    let call=NativeCall::new(Syscall::WaitSetWait as u64,args);
    let s=CallSite::x86_restart(call,0x1000,0x1002,0x8000).unwrap();
    assert_eq!(s.call.number(),Syscall::WaitSetWait as u64);
    assert_eq!(s.call.args(),args);
    assert_eq!((s.instruction_pc,s.resume_pc,s.stack),(0x1000,0x1002,0x8000));
    assert!(CallSite::x86_restart(call,0x1002,0x1002,0x8000).is_none());
    assert!(CallSite::x86_restart(call,u64::MAX-1,0,0x8000).is_none());
}
const SVC_A64: u64=(0x15<<26)|(1<<25);
#[test]
fn arm_svc_capture_preserves_x8_args_and_distinguishes_return_x0() {
    let mut x=[0;31];x[8]=u64::MAX;x[..6].copy_from_slice(&[0x11,2,3,4,5,6]);
    let site=CallSite::arm_svc(SVC_A64,0,0x200004,0x7000,&x).unwrap();
    assert_eq!(site.call.number(),u64::MAX);
    assert_eq!(site.call.decode(),None);
    assert_eq!(site.call.args(),[0x11,2,3,4,5,6]);
    assert_eq!((site.instruction_pc,site.resume_pc,site.stack),(0x200000,0x200004,0x7000));
    x[0]=ENOSYS as u64;
    assert_eq!(site.call.args()[0],0x11);
    x[8]=Syscall::AbiQuery as u64;
    let known=CallSite::arm_svc(SVC_A64,0,0x200004,0x7000,&x).unwrap();
    assert_eq!(known.call.decode(),Some(Syscall::AbiQuery));
    // Known ID is just metadata, not a supported service or admission token.
    assert_eq!(known.call.args()[0],ENOSYS as u64);
}
#[test]
fn arm_non_native_or_malformed_traps_are_not_decoded_as_calls() {
    let x=[0;31];
    for (esr,spsr,pc,sp) in [
        (SVC_A64|1,0,4,0x1000), // SVC #1
        (0x15<<26,0,4,0x1000), // non-A64 instruction length
        ((0x24<<26)|(1<<25),0,4,0x1000), // data abort
        (SVC_A64,5,4,0x1000), // EL1h
        (SVC_A64,0x10,4,0x1000), // AArch32
        (SVC_A64,0,0,0x1000), // underflow
        (SVC_A64,0,6,0x1000), // misaligned PC
        (SVC_A64,0,4,0x1008), // misaligned SP
    ]{
        assert!(CallSite::arm_svc(esr,spsr,pc,sp,&x).is_none());
    }
}

#[test]
fn descriptor_kind_query_is_additive_and_uses_same_generated_values() {
    assert_eq!(ABI_QUERY_DESCRIPTOR_KIND_V1, 5);
    assert_eq!(ABI_QUERY_DESCRIPTOR_KIND_V1, user::ABI_QUERY_DESCRIPTOR_KIND_V1);
    assert_eq!([DESCRIPTOR_KIND_REGULAR,DESCRIPTOR_KIND_DIRECTORY,DESCRIPTOR_KIND_DEVICE,
                DESCRIPTOR_KIND_PIPE,DESCRIPTOR_KIND_SOCKET,DESCRIPTOR_KIND_STANDARD_STREAM],
               [user::DESCRIPTOR_KIND_REGULAR,user::DESCRIPTOR_KIND_DIRECTORY,user::DESCRIPTOR_KIND_DEVICE,
                user::DESCRIPTOR_KIND_PIPE,user::DESCRIPTOR_KIND_SOCKET,user::DESCRIPTOR_KIND_STANDARD_STREAM]);
    assert_eq!([DESCRIPTOR_KIND_REGULAR,DESCRIPTOR_KIND_DIRECTORY,DESCRIPTOR_KIND_DEVICE,
                DESCRIPTOR_KIND_PIPE,DESCRIPTOR_KIND_SOCKET,DESCRIPTOR_KIND_STANDARD_STREAM], [1,2,3,4,5,6]);
}
