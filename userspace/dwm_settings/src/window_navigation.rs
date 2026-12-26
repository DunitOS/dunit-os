//! Placement-independent navigation primitives used by Lua and shortcuts.
use crate::policy::Direction;
use alloc::vec::Vec;
pub fn cycle_workspace(current:usize,count:usize,direction:Direction)->usize{
    if count==0{return 0;}
    let start=current.min(count-1);
    match direction{Direction::Next=>if start==count-1{0}else{start+1},Direction::Prev=>if start==0{count-1}else{start-1}}
}
/// Rotate only the visible subset of z slots. Other workspaces and minimized
/// clients retain their relative order; repeated cycles visit every window.
pub fn cycle_focus(z:&mut[usize],visible:&[bool],direction:Direction)->Option<usize>{
    let slots:Vec<_>=z.iter().enumerate().filter_map(|(i,&win)|visible.get(win).copied().unwrap_or(false).then_some(i)).collect();
    if slots.len()<2{return slots.last().map(|&i|z[i]);}
    match direction {
        Direction::Next=>{let first=z[slots[0]];for i in 0..slots.len()-1{z[slots[i]]=z[slots[i+1]];}z[*slots.last().unwrap()]=first;}
        Direction::Prev=>{let last=z[*slots.last().unwrap()];for i in (1..slots.len()).rev(){z[slots[i]]=z[slots[i-1]];}z[slots[0]]=last;}
    }
    slots.last().map(|&i|z[i])
}
#[cfg(test)]
mod tests{
 use super::*;
    #[test]fn workspace_and_focus_cycle_wrap_without_moving_hidden_windows(){
        assert_eq!(cycle_workspace(0,4,Direction::Prev),3);
        assert_eq!(cycle_workspace(3,4,Direction::Next),0);
        let mut z=[0,5,1,6,2];let mut visible=[false;7];
        for i in [0,1,2]{visible[i]=true;}
        assert_eq!(cycle_focus(&mut z,&visible,Direction::Next),Some(0));
        assert_eq!(cycle_focus(&mut z,&visible,Direction::Next),Some(1));
        assert_eq!(cycle_focus(&mut z,&visible,Direction::Next),Some(2));
        assert_eq!(z,[0,5,1,6,2]);
        assert_eq!(cycle_focus(&mut z,&visible,Direction::Prev),Some(1));
        assert_eq!(z[1],5);assert_eq!(z[3],6);
    }
}
