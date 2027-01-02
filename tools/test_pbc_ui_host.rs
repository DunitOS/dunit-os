//! Exercise the real read-only PBC formatting module without a native syscall.
extern crate alloc;
extern crate self as libdunit;
use std::cell::{Cell,RefCell};
thread_local! {
    static NO_COLOR:Cell<bool>=const{Cell::new(false)};
    static OUTPUT:RefCell<Vec<String>>=const{RefCell::new(Vec::new())};
}
pub fn getenv(name:&str)->Option<&'static str>{
    if name=="NO_COLOR"&&NO_COLOR.get(){Some("")}else{None}
}
pub fn println(text:&str){OUTPUT.with(|o|o.borrow_mut().push(text.to_owned()));}
#[path="../userspace/system_apps/pbc/src/ui.rs"]mod ui;
#[test]fn plain_mode_has_no_control_sequences(){
    NO_COLOR.set(true);
    ui::title();ui::package("dunit/bzip2 1.0.8 [x86_64] recipe-only","Source compression library");
    let rows=OUTPUT.with(|o|o.take());
    assert_eq!(rows,["Dunit Package Base","  dunit/bzip2 1.0.8 [x86_64] recipe-only","    Source compression library"]);
}
#[test]fn colors_are_balanced_and_not_inserted_in_machine_readable_text(){
    NO_COLOR.set(false);
    let text="dunit/bzip2 1.0.8 [x86_64] recipe-only";
    assert_eq!(ui::render(ui::Tone::Package,text,true),format!("\x1b[1;32m{text}\x1b[0m"));
    assert_eq!(ui::render(ui::Tone::Error,"pbc: integrity mismatch",true),"\x1b[1;31mpbc: integrity mismatch\x1b[0m");
    assert_eq!(ui::render(ui::Tone::Success,"verified",false),"verified");
}
#[test]fn stage_labels_do_not_invent_byte_percentages(){
    NO_COLOR.set(true);
    ui::phase(1,3,"Recipe and HTTPS route verified");
    ui::phase(2,3,"Acquire source");
    ui::phase(3,3,"Verify downloaded bytes");
    assert_eq!(OUTPUT.with(|o|o.take()),["  [1/3] Recipe and HTTPS route verified","  [2/3] Acquire source","  [3/3] Verify downloaded bytes"]);
}
