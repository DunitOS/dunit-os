//! Private native operator diagnostic witness. Built only by explicit feature.
#![no_std]
#![no_main]

use dunit::{errno, io, time::{self, Duration, Instant}, Error, Result};

#[dunit::main]
fn main() -> Result<()> {
    let grant = dnet::acquire_grant()?;
    // Static netd performs native address conflict detection before acquiring
    // its fixture address. Start the operator checks after its bounded probe
    // window, without adding status permission or retrying any probe.
    time::sleep(Duration::from_secs(10))?;
    let run = |args: &[&str]| dnet::probe::scoped_command(args, &grant, &mut io::stdout(), &mut io::stderr());
    if run(&["probe.du.net.test", "5432", "--timeout-ms", "5000"]) != 0 {
        return Err(Error(errno::EIO));
    }
    if run(&["missing.probe.du.net.test", "5432", "--timeout-ms", "5000"]) != 4 {
        return Err(Error(errno::EIO));
    }
    // Local isolated peer deliberately withholds the response to this one
    // fixed endpoint; the operator's shared deadline must terminate the check.
    let started = Instant::now()?;
    if run(&["192.0.2.10", "5432", "--timeout-ms", "700"]) != 5 {
        return Err(Error(errno::EIO));
    }
    let elapsed = started.elapsed()?.as_millis();
    if !(600..=1500).contains(&elapsed) {
        return Err(Error(errno::EIO));
    }
    dunit::println!("[DNET-PROBE-FIXTURE] one DNS success, one DNS miss, one explicit TCP deadline; elapsed={}ms; complete", elapsed)
}
