//! Compare every small protection/flag combination and address corner with
//! the original handler, and independently qualify the narrow allocator map.
#[path = "../kernel/src/native_call.rs"] mod native_call;
#[path = "../kernel/src/native_mmap.rs"] mod native_mmap;
use native_call::numbers::EINVAL;
use native_mmap::MmapRequest;

fn old(address:usize, length:usize, prot:u32, flags:u32) -> bool {
    !(length == 0 || prot & !7 != 0 || prot & 6 == 6
        || flags & !(1 | 2 | 16 | 32 | 64) != 0
        || (flags & (1|2)).count_ones() != 1
        || (flags & 16 != 0 && (address == 0 || flags & 64 != 0))
        || (flags & 1 != 0 && (flags & (32|64)) != 0)
        || address & 4095 != 0)
}

#[test]
fn shared_request_matches_original_x86_policy() {
    for address in [0,1,4096,usize::MAX] {
        for length in [0,1,4096,usize::MAX] {
            for prot in 0..=16 {
                for flags in 0..=255 {
                    let actual=MmapRequest::validate(address,length,prot,flags);
                    assert_eq!(actual.is_ok(),old(address,length,prot,flags));
                    if let Ok(request)=actual {
                        let anon=request.anonymous();
                        assert_eq!(anon.is_some(),flags&32!=0);
                        if let Some(a)=anon {
                            assert_eq!((a.address,a.length,a.writable,a.executable,a.guarded,a.accessible,a.fixed),
                                (address,length,prot&2!=0,prot&4!=0,flags&64!=0,prot!=0,flags&16!=0));
                        }
                    } else { assert_eq!(actual,Err(EINVAL)); }
                }
            }
        }
    }
}

#[test]
fn early_private_allocator_accepts_only_auto_anonymous_read_write() {
    let checked=|a,l,p,f| MmapRequest::validate(a,l,p,f).and_then(MmapRequest::private_heap_length);
    assert_eq!(checked(0,1,3,34),Ok(4096));
    assert_eq!(checked(0,65536,3,34),Ok(65536));
    assert_eq!(checked(0,usize::MAX,3,34),Err(EINVAL));
    for (a,l,p,f) in [(4096,4096,3,34),(0,4096,1,34),(0,4096,5,34),
        (0,4096,3,98),(4096,4096,3,50),(0,4096,3,2),(0,4096,7,34)] {
        assert!(checked(a,l,p,f).is_err());
    }
}
