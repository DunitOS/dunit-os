#!/usr/bin/env python3
"""Add captured-PATH native Command launching to the exact private std."""
import argparse
import hashlib
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("--private", required=True, type=Path)
a = p.parse_args()
here = Path(__file__).resolve().parent
repo = here.parents[2]
root = a.private.resolve() / "sysroot/lib/rustlib/src/rust/library/std/src/sys"
process = root / "process/dunit.rs"
helper = root / "process/dunit_exec_path.rs"
shared = repo / "userspace/libdunit/src/exec_path.rs"
pins = {
    process: "f0dcf252fa5a13d1dca7a3ed61fe0ac7245511bec682016303f177be84be1e56",
    root / "paths/mod.rs": "b0aaba5b8191c97f83784901b8b942551e64b4c3749e73ad0567dfa81081901b",
    root / "fs/dunit.rs": "c8625c3d7540a3db8ea03a6d798567da4ba3c6bdf6e3bcf86b70d20152d5c341",
    shared: "bf0abbae44e5fad6ff03e3462ca7c4225c41691df7c475834a006d8b1ed5c76c",
}
for path, digest in pins.items():
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise SystemExit(f"pinned input differs: {path}")
s = process.read_text()
old = '''        // Native spawnp uses the parent PATH, not the supplied child envp.
        // Require an explicit absolute path rather than silently selecting it.
        if !Path::new(&self.program).is_absolute(){return unsupported()}
'''
old_launch = '''        let mut pid=-1;
        pstatus(unsafe{posix_spawn(&mut pid,argv[0].as_ptr(),actions.0.as_ptr(),ptr::null(),ap.as_ptr(),ep.as_ptr())})?;
        if pid<=0{rtabort!("Dunit spawn returned invalid PID")}
'''
new_launch = '''        let pathlist = resolved.get(OsStr::new("PATH")).and_then(|path| path.to_str());
        let pid = launch(&argv[0], pathlist, &actions, &ap, &ep)?;
'''
if s.count(old) != 1 or s.count(old_launch) != 1 or helper.exists():
    raise SystemExit("stage-10 layout differs or already patched")
with helper.open("xb") as f:
    f.write(shared.read_bytes())
process.write_text(s.replace(old, "").replace(old_launch, new_launch) + "\n" + (here / "launch.rs").read_text())
