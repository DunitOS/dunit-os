//! Host test of the actual descriptor pair planner: selection is read-only
//! until the exclusive owner publishes both already-initialized entries.
extern crate alloc;
#[path="../kernel/src/descriptor_slots.rs"] mod descriptor_slots;
use descriptor_slots::{DescriptorBinding,DescriptorSlot,DescriptorSlots,SlotError,MAX_DESCRIPTOR_SLOTS};
#[derive(Debug)]
struct Entry{binding:u64,close_on_exec:bool,status:u32}
impl DescriptorBinding for Entry{
    fn binding(&self)->u64{self.binding}
    fn set_binding(&mut self,id:u64){self.binding=id}
}
fn entry(close_on_exec:bool,status:u32)->Entry{Entry{binding:0,close_on_exec,status}}
#[test]
fn selects_lowest_two_vacant_slots_without_mutating_owner(){
    let mut t=DescriptorSlots::new();
    for fd in [0,1,3,7]{assert!(t.install(DescriptorSlot::new(fd).unwrap(),entry(false,3)).is_none());}
    let original=t.get(&3).unwrap().binding();
    let pair=t.first_free_pair().unwrap();
    assert_eq!(pair.map(|s|s.number()),[2,4]);assert_eq!(t.len(),4);
    assert_eq!(t.get(&3).unwrap().binding(),original);
    assert!(t.install(pair[0],entry(true,1|64)).is_none());
    assert!(t.install(pair[1],entry(true,2|64)).is_none());
    for (fd,st) in [(2,1|64),(4,2|64)]{
        let e=t.get(&fd).unwrap();assert!(e.close_on_exec);assert_eq!(e.status,st);assert_ne!(e.binding(),0);
    }
    assert_eq!(t.first_free_pair().unwrap().map(|s|s.number()),[5,6]);
}
#[test]
fn one_vacancy_never_changes_existing_slots(){
    for hole in [0,17,MAX_DESCRIPTOR_SLOTS-1]{
        let mut t=DescriptorSlots::new();
        for fd in 0..MAX_DESCRIPTOR_SLOTS{
            if fd!=hole{assert!(t.install(DescriptorSlot::new(fd).unwrap(),entry(false,3)).is_none());}
        }
        let count=t.len();let snapshot:Vec<_>=t.iter().map(|(&n,e)|(n,e.binding())).collect();
        assert_eq!(t.first_free_pair(),Err(SlotError::Full));assert_eq!(t.len(),count);
        assert_eq!(t.iter().map(|(&n,e)|(n,e.binding())).collect::<Vec<_>>(),snapshot);
        assert!(t.install(DescriptorSlot::new(hole).unwrap(),entry(false,3)).is_none());
        assert_eq!(t.first_free_pair(),Err(SlotError::Full));
    }
}
