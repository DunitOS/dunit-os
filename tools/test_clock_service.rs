#![allow(dead_code)]
#[path = "../kernel/src/native_call.rs"] mod native_call;
#[path = "../kernel/src/native_services.rs"] mod native_services;
#[path = "../kernel/src/memory/user_vm.rs"] mod user_vm;
use native_call::numbers::{EFAULT, EINVAL, ENOMEM, EOPNOTSUPP};
use core::cell::RefCell;

thread_local! {
    static TRACE: RefCell<Vec<&'static str>> = const { RefCell::new(Vec::new()) };
    static UTC: core::cell::Cell<Option<(u64,u64)>> = const { core::cell::Cell::new(None) };
}
fn record(what:&'static str){TRACE.with(|v|v.borrow_mut().push(what))}
fn trace()->Vec<&'static str>{TRACE.with(|v|core::mem::take(&mut *v.borrow_mut()))}

// A deterministic host-only clock shim. The actual service implementation is
// the production module above; native QEMU exercises its real clock backend.
mod clock {
    pub fn monotonic_ns()->u64 {super::record("monotonic"); 3_123_456_789}
    pub fn realtime()->Option<(u64,u64)> {super::record("realtime");super::UTC.get()}
}

fn validate(out:u64,len:usize)->Result<(),i64> {
    record("range");assert_eq!(len,16);
    user_vm::UserBounds::new(0x20_0000)
        .span(usize::try_from(out).map_err(|_|EFAULT)?,len)
        .map(|_|()).ok_or(EFAULT)
}

#[test]
fn monotonic_exact_wire_bytes_and_unaligned_output() {
    let mut output=[0xcc;18];
    let rc=native_services::clock_gettime(1,0x20_1001,validate,|address,bytes|{
        record("copy");
        assert_eq!(address,0x20_1001);
        assert_eq!(bytes.len(),16);
        output[1..17].copy_from_slice(bytes);
        Ok(())
    });
    assert_eq!(rc,0);
    assert_eq!(u64::from_le_bytes(output[1..9].try_into().unwrap()),3);
    assert_eq!(u64::from_le_bytes(output[9..17].try_into().unwrap()),123456789);
    assert_eq!((output[0],output[17]),(0xcc,0xcc));
    assert_eq!(trace(),["range","monotonic","copy"]);
}

#[test]
fn available_realtime_keeps_existing_epoch_sample_semantics() {
    UTC.set(Some((1_700_000_000,42)));
    let rc=native_services::clock_gettime(0,0x20_1000,validate,|_,bytes|{
        record("copy");
        assert_eq!(u64::from_le_bytes(bytes[..8].try_into().unwrap()),1_700_000_000);
        assert_eq!(u64::from_le_bytes(bytes[8..].try_into().unwrap()),42);
        Ok(())
    });
    assert_eq!(rc,0);
    assert_eq!(trace(),["range","monotonic","realtime","copy"]);
}

#[test]
fn invalid_clock_precedes_even_invalid_pointer_without_backend_or_sink() {
    for selector in [2,3,u64::MAX] {
        assert_eq!(native_services::clock_gettime(selector,0,
            |_,_|panic!("invalid selector reached range"),|_,_|panic!("copy")),EINVAL);
    }
    assert!(trace().is_empty());
}

#[test]
fn numeric_range_failure_stops_before_time_sampling() {
    for pointer in [0,u64::MAX-7,0x10000,user_vm::USER_END as u64-8] {
        assert_eq!(native_services::clock_gettime(1,pointer,validate,
            |_,_|panic!("invalid pointer reached copy")),EFAULT);
        assert_eq!(trace(),["range"]);
    }
}

#[test]
fn missing_utc_is_not_fake_clock_success_and_precedes_mapped_copy() {
    UTC.set(None);
    assert_eq!(native_services::clock_gettime(0,0x20_1000,validate,
        |_,_|panic!("missing UTC reached mapped copy")),EOPNOTSUPP);
    assert_eq!(trace(),["range","monotonic","realtime"]);
    // The x86 numeric check ran before determining UTC availability.
    assert_eq!(native_services::clock_gettime(0,0,validate,
        |_,_|panic!("invalid output reached copy")),EFAULT);
    assert_eq!(trace(),["range"]);
}

#[test]
fn mapped_sink_failure_is_preserved_and_success_not_fabricated() {
    for error in [EFAULT,ENOMEM] {
        let mut unchanged=[0xa5;16];
        let result=native_services::clock_gettime(1,0x20_1ff8,validate,|address,bytes|{
            record("copy");
            assert_eq!(bytes.len(),16);
            assert_eq!(address,0x20_1ff8);
            // Model a fully checked sink that refuses the complete range.
            // Production x86 and ARM use their real mapping-owner copies.
            if address+bytes.len() as u64>0x20_2000 {return Err(error);}
            unchanged.copy_from_slice(bytes);
            Ok(())
        });
        assert_eq!(result,error);
        assert_eq!(unchanged,[0xa5;16]);
        assert_eq!(trace(),["range","monotonic","copy"]);
    }
}
