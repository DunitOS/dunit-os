//! Exercise the exact common slot storage and binding generation allocator.
//! The table never owns policy or manufactures target references.
extern crate alloc;
#[path="../kernel/src/descriptor_slots.rs"] mod descriptor_slots;
use descriptor_slots::{DescriptorBinding, DescriptorSlot, DescriptorSlots, SlotError, MAX_DESCRIPTOR_SLOTS};
use std::sync::{Arc,atomic::{AtomicUsize,Ordering}};

#[derive(Debug)]
struct Target { drops: Arc<AtomicUsize> }
impl Drop for Target {
    fn drop(&mut self) { self.drops.fetch_add(1,Ordering::SeqCst); }
}
#[derive(Clone,Debug)]
struct Entry {
    target: Arc<Target>,
    identity: u64,
    cloexec: bool,
}
impl DescriptorBinding for Entry {
    fn binding(&self)->u64 { self.identity }
    fn set_binding(&mut self,id:u64) { self.identity=id; }
}

#[test]
fn bounded_lowest_free_and_fresh_bindings() {
    let count=Arc::new(AtomicUsize::new(0));
    let target=Arc::new(Target{drops:count.clone()});
    let mut table=DescriptorSlots::new();
    let new=||Entry{target:target.clone(),identity:0,cloexec:false};
    assert_eq!(table.first_free(MAX_DESCRIPTOR_SLOTS),Err(SlotError::Invalid));
    assert!(DescriptorSlot::new(u32::MAX).is_none());
    for fd in 0..MAX_DESCRIPTOR_SLOTS {
        let slot=table.first_free(0).unwrap();
        assert_eq!(slot.number(),fd);
        assert!(table.install(slot,new()).is_none());
    }
    assert_eq!(table.first_free(0),Err(SlotError::Full));
    assert_eq!(table.first_free(100),Err(SlotError::Full));
    let old=table.get(&7).unwrap().identity;
    assert!(table.get_matching(7,old).is_some());
    drop(table.remove(&7));
    drop(table.remove(&31));
    assert_eq!(table.first_free(8).unwrap().number(),31);
    assert_eq!(table.first_free(0).unwrap().number(),7);
    assert!(table.install(DescriptorSlot::new(7).unwrap(),new()).is_none());
    let current=table.get(&7).unwrap().identity;
    assert_ne!(old,current);
    assert!(table.get_matching(7,old).is_none());
    assert!(table.get_matching(7,current).is_some());
    assert_eq!(count.load(Ordering::SeqCst),0);
    drop(table);
    assert_eq!(count.load(Ordering::SeqCst),0);
    drop(target);
    assert_eq!(count.load(Ordering::SeqCst),1);
}

#[test]
fn replacement_is_owned_retirement_and_dup_has_distinct_local_binding() {
    let count=Arc::new(AtomicUsize::new(0));
    let mut table=DescriptorSlots::new();
    let target=Arc::new(Target{drops:count.clone()});
    let entry=Entry{target:target.clone(),identity:0,cloexec:true};
    assert!(table.install(DescriptorSlot::new(0).unwrap(),entry).is_none());
    let original=table.get(&0).unwrap().identity;
    let mut dup=table.get(&0).unwrap().clone();
    dup.cloexec=false;
    assert!(table.install(DescriptorSlot::new(1).unwrap(),dup).is_none());
    let duplicate=table.get(&1).unwrap().identity;
    assert_ne!(original,duplicate);
    assert!(table.get(&0).unwrap().cloexec);
    assert!(!table.get(&1).unwrap().cloexec);
    assert!(Arc::ptr_eq(&table.get(&0).unwrap().target,&table.get(&1).unwrap().target));

    let replacement=Entry{target:Arc::new(Target{drops:count.clone()}),identity:0,cloexec:false};
    // The displaced owning entry survives installation; caller decides when
    // to release the external grant, never the table mutation routine.
    let retired=table.install(DescriptorSlot::new(1).unwrap(),replacement).unwrap();
    assert_eq!(retired.identity,duplicate);
    assert!(table.get_matching(1,duplicate).is_none());
    assert_eq!(count.load(Ordering::SeqCst),0);
    drop(table.remove(&0));
    drop(target);
    assert_eq!(count.load(Ordering::SeqCst),0);
    drop(retired);
    assert_eq!(count.load(Ordering::SeqCst),1);
    let detached=core::mem::take(&mut table);
    assert_eq!(table.len(),0);
    assert_eq!(count.load(Ordering::SeqCst),1);
    let owned:Vec<_>=detached.into_iter().collect();
    assert_eq!(owned.len(),1);
    assert_eq!(count.load(Ordering::SeqCst),1);
    drop(owned);
    assert_eq!(count.load(Ordering::SeqCst),2);
}

#[test]
fn independent_owner_tables_never_share_slot_binding_identity() {
    let count=Arc::new(AtomicUsize::new(0));
    let target=Arc::new(Target{drops:count.clone()});
    let threads:Vec<_>=(0..4).map(|_|{
        let target=target.clone();
        std::thread::spawn(move || {
            let mut table=DescriptorSlots::new();
            let slot=DescriptorSlot::new(0).unwrap();
            let mut ids=Vec::new();
            for _ in 0..1000 {
                let retired=table.install(slot,Entry{target:target.clone(),identity:0,cloexec:false});
                drop(retired);
                ids.push(table.get(&0).unwrap().identity);
            }
            ids
        })
    }).collect();
    let mut identities:Vec<_>=threads.into_iter().flat_map(|t|t.join().unwrap()).collect();
    identities.sort_unstable();
    identities.dedup();
    assert_eq!(identities.len(),4000);
}

#[test]
fn dup_planner_bounds_authority_and_preserves_noop_binding() {
    use descriptor_slots::DupDestination::{Install, Same};
    let count=Arc::new(AtomicUsize::new(0));
    let target=Arc::new(Target{drops:count.clone()});
    let mut table=DescriptorSlots::new();
    for fd in [0,3,5,6] {
        assert!(table.install(DescriptorSlot::new(fd).unwrap(),Entry {
            target:target.clone(),identity:0,cloexec:true,
        }).is_none());
    }
    let before=table.get(&3).unwrap().identity;
    assert_eq!(table.dup_destination(3,Some(3),3..7),Ok(Same));
    assert_eq!(table.get(&3).unwrap().identity,before);
    assert!(table.get(&3).unwrap().cloexec);
    assert_eq!(table.dup_destination(3,None,3..7),Ok(Install(DescriptorSlot::new(4).unwrap())));
    for (source,dest,range) in [
        (0,None,3..7),(4,None,3..7),(3,Some(0),3..7),
        (3,Some(7),3..7),(3,Some(1024),0..1024),
        (3,None,0..1025),(3,None,3..3),
    ] {
        assert_eq!(table.dup_destination(source,dest,range),Err(SlotError::Invalid));
    }
    assert!(table.install(DescriptorSlot::new(4).unwrap(),Entry {
        target:target.clone(),identity:0,cloexec:false,
    }).is_none());
    assert_eq!(table.dup_destination(3,None,3..7),Err(SlotError::Full));
    assert_eq!(table.dup_destination(3,Some(6),3..7),Ok(Install(DescriptorSlot::new(6).unwrap())));
    // Full private grant cannot select an unrelated vacant stdio slot, while
    // x86 uses the whole process descriptor range.
    assert_eq!(table.dup_destination(3,None,0..1024),Ok(Install(DescriptorSlot::new(1).unwrap())));
    assert_eq!(table.get(&3).unwrap().identity,before);
    assert_eq!(table.len(),5);
    assert_eq!(Arc::strong_count(&target),6);
}

#[path="../kernel/src/native_call.rs"] mod native_call;
#[path="../kernel/src/native_fd_control.rs"] mod native_fd_control;

#[test]
fn fcntl_control_preserves_access_and_existing_argument_contract() {
    use native_fd_control::{DescriptorControl as C, CREATE_PIPE};
    use native_call::numbers::{EINVAL,EOPNOTSUPP};
    assert_eq!(C::decode(0,u64::MAX),Ok(C::GetFlags));
    assert_eq!(C::decode(1,0),Ok(C::SetCloexec(false)));
    assert_eq!(C::decode(1,1),Ok(C::SetCloexec(true)));
    assert_eq!(C::decode(1,2),Err(EINVAL));
    assert_eq!(C::decode(1,1<<32),Err(EINVAL));
    assert_eq!(C::decode(2,u64::MAX),Ok(C::GetStatus));
    let C::SetStatus(flags)=C::decode(3,2|16|64).unwrap() else { panic!("status") };
    assert!(flags.nonblocking());
    assert_eq!(flags.apply(1),1|16|64);
    assert_eq!(flags.apply(2),2|16|64);
    let C::SetStatus(clear)=C::decode(3,1).unwrap() else { panic!("status") };
    assert!(!clear.nonblocking());
    assert_eq!(clear.apply(2|16|64),2);
    assert_eq!(C::decode(3,128),Err(EOPNOTSUPP));
    assert_eq!(C::decode(3,1<<32),Err(EOPNOTSUPP));
    assert_eq!(C::decode(4,0),Ok(C::Duplicate{minimum:0,cloexec:false}));
    assert_eq!(C::decode(5,1023),Ok(C::Duplicate{minimum:1023,cloexec:true}));
    assert_eq!(C::decode(5,1024),Err(EINVAL));
    assert_eq!(C::decode(4,u64::MAX),Err(EINVAL));
    assert_eq!(C::decode(CREATE_PIPE,0),Err(EOPNOTSUPP));
    assert_eq!(C::decode(u32::MAX,0),Err(EOPNOTSUPP));
}

#[test]
fn duplicate_from_minimum_is_vacant_bounded_and_never_replaces() {
    let count=Arc::new(AtomicUsize::new(0));
    let target=Arc::new(Target{drops:count.clone()});
    let mut table=DescriptorSlots::new();
    for fd in [0,3,5] {
        assert!(table.install(DescriptorSlot::new(fd).unwrap(),Entry {
            target:target.clone(),identity:0,cloexec:true,
        }).is_none());
    }
    let old=table.get(&3).unwrap().identity;
    assert_eq!(table.dup_from_minimum(3,0,3..7),Ok(DescriptorSlot::new(4).unwrap()));
    assert_eq!(table.dup_from_minimum(3,5,3..7),Ok(DescriptorSlot::new(6).unwrap()));
    assert_eq!(table.dup_from_minimum(3,6,3..7),Ok(DescriptorSlot::new(6).unwrap()));
    assert_eq!(table.dup_from_minimum(3,7,3..7),Err(SlotError::Full));
    assert_eq!(table.dup_from_minimum(3,1023,3..7),Err(SlotError::Full));
    assert_eq!(table.dup_from_minimum(3,1024,3..7),Err(SlotError::Invalid));
    assert_eq!(table.dup_from_minimum(0,0,3..7),Err(SlotError::Invalid));
    assert_eq!(table.dup_from_minimum(4,0,3..7),Err(SlotError::Invalid));
    assert_eq!(table.dup_from_minimum(3,0,0..1024),Ok(DescriptorSlot::new(1).unwrap()));
    assert_eq!(table.get(&3).unwrap().identity,old);
    assert!(table.get(&3).unwrap().cloexec);
    assert_eq!(table.len(),3);
    assert_eq!(Arc::strong_count(&target),4);
}
