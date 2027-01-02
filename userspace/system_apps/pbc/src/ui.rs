//! Human-readable Dunit package-manager output. No change to operation or
//! authority; status lines describe only completed or currently entered steps.
use alloc::{format,string::String};
use libdunit as d;
#[derive(Clone,Copy)]pub(super) enum Tone{Title,Info,Package,Success,Error,Detail}
fn color_enabled()->bool{
    d::getenv("NO_COLOR").is_none() && d::getenv("TERM")!=Some("dumb")
}
fn code(t:Tone)->&'static str{match t{
    Tone::Title=>"\x1b[1;36m",Tone::Info=>"\x1b[36m",Tone::Package=>"\x1b[1;32m",
    Tone::Success=>"\x1b[32m",Tone::Error=>"\x1b[1;31m",Tone::Detail=>"\x1b[90m",
}}
pub(super) fn render(t:Tone,text:&str,color:bool)->String{
    if color{format!("{}{}\x1b[0m",code(t),text)}else{String::from(text)}
}
pub(super) fn line(t:Tone,text:&str){d::println(&render(t,text,color_enabled()));}
pub(super) fn title(){line(Tone::Title,"Dunit Package Base")}
pub(super) fn phase(step:u8,total:u8,text:&str){
    line(Tone::Info,&format!("  [{step}/{total}] {text}"));
}
pub(super) fn package(name:&str,description:&str){
    line(Tone::Package,&format!("  {name}"));
    // Keep metadata readable and distinct from the package/version row.
    line(Tone::Detail,&format!("    {description}"));
}
