//! Native Dunit byte-preserving startup arguments (no Unix OS identity).
pub use super::common::Args;
use crate::ffi::OsString;
use crate::sys::{FromInner, os_str::Buf, pal::dunit_startup};
pub fn args() -> Args {
    let s=dunit_startup::startup().expect("Dunit runtime arguments not initialized");
    Args::new(s.args().iter().map(|b| OsString::from_inner(Buf::from_inner(b.clone()))).collect())
}
