#!/usr/bin/env python3
"""Add build-environment paths to a freshly generated, private stage-10 sysroot."""
import argparse
import hashlib
from pathlib import Path

p = argparse.ArgumentParser(description=__doc__)
p.add_argument("--private", required=True, type=Path)
a = p.parse_args()
root = a.private.resolve() / "sysroot/lib/rustlib/src/rust/library/std/src/sys"
selector = root / "paths/mod.rs"
module = root / "paths/dunit_build_env.rs"
expected = {
    selector: "1e1b85607320f7915033061c8033b5d38bd0aacc83e1e944800547ecbc15df11",
    root / "paths/dunit.rs": "61a5395a1eaf526e26550f803cf5fe7001c42fc174feb7c891a4870da670ab6a",
    root / "process/dunit.rs": "f0dcf252fa5a13d1dca7a3ed61fe0ac7245511bec682016303f177be84be1e56",
}
for path, digest in expected.items():
    if hashlib.sha256(path.read_bytes()).hexdigest() != digest:
        raise SystemExit(f"not the expected private stage-10 source: {path.name}")
s = selector.read_text()
old = '''        mod dunit;
        #[expect(dead_code)]
        mod unsupported;
        mod imp {
            pub use super::dunit::{chdir, getcwd};
            pub use super::unsupported::{
                JoinPathsError, SplitPaths, SplitPathsRef, current_exe, home_dir, join_paths,
                split_paths, split_paths_ref, temp_dir,
            };
        }'''
new = '''        mod dunit;
        mod dunit_build_env;
        #[expect(dead_code)]
        mod unsupported;
        mod imp {
            pub use super::dunit::{chdir, getcwd};
            pub use super::dunit_build_env::{
                JoinPathsError, SplitPaths, SplitPathsRef, home_dir, join_paths, split_paths,
                split_paths_ref, temp_dir,
            };
            pub use super::unsupported::current_exe;
        }'''
if s.count(old) != 1 or module.exists():
    raise SystemExit("stage-10 layout differs or already patched")
with module.open("xb") as f:
    f.write(Path(__file__).with_name("paths.rs").read_bytes())
selector.write_text(s.replace(old, new))
