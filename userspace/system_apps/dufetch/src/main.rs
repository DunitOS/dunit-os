#![no_std]
#![no_main]

//! One report for the recovery terminal and the GUI terminal's ordinary PTY.
//! Only existing runtime facts are shown; platform identity is not invented.
mod report;

#[dunit::main]
fn main() -> dunit::Result<()> {
    let stats = match dunit::system::stats() {
        Ok(stats) => Some(stats),
        // A platform may have ordinary local process/clock services before
        // all global resource providers. Never fabricate a partial wire.
        Err(dunit::Error(dunit::errno::ENOSYS | dunit::errno::EOPNOTSUPP)) => None,
        Err(error) => return Err(error),
    };
    let display = dunit::system::display_info();
    let pid = dunit::process::try_id()?;
    let cwd = dunit::fs::current_dir()?;
    match stats {
        Some(stats) => report::render(&stats, display, pid, &cwd, &mut dunit::io::stdout()),
        None => {
            let uptime = match dunit::time::kernel_uptime() {
                Ok(time) => Some(time),
                Err(dunit::Error(dunit::errno::ENOSYS | dunit::errno::EOPNOTSUPP)) => None,
                Err(error) => return Err(error),
            };
            report::render_limited(uptime, display, pid, &cwd, &mut dunit::io::stdout())
        }
    }
}
