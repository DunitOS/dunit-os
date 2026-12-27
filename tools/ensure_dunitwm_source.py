#!/usr/bin/env python3
"""Keep the compositor checkout synchronized with the OS's recorded gitlink."""
from pathlib import Path
import subprocess
import shutil
import sys

WM = Path('userspace/system_apps/gui_server')


def git(root: Path, *args: str) -> subprocess.CompletedProcess:
    return subprocess.run(['git', '-C', str(root), *args], text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE)


def ensure(root: Path) -> None:
    wm = root / WM
    cargo = wm / 'Cargo.toml'
    # Source exports with a bundled compositor are still supported. In a git
    # checkout, the index is authoritative (including a developer-staged pin).
    if shutil.which("git") is None:
        if cargo.is_file() and not (root / ".git").exists():
            return
        raise RuntimeError("git is required to verify the pinned DunitWM checkout")
    repo = git(root, 'rev-parse', '--show-toplevel')
    if repo.returncode or Path(repo.stdout.strip()).resolve() != root.resolve():
        if cargo.is_file():
            return
        raise RuntimeError('DunitWM source missing; use a recursive DunitOS checkout')
    record = git(root, 'ls-files', '--stage', '--', str(WM))
    rows = record.stdout.splitlines()
    if record.returncode or len(rows) != 1 or not rows[0].startswith('160000 '):
        raise RuntimeError('DunitWM gitlink is missing or unresolved in the index')
    mode, expected, stage = rows[0].split('\t', 1)[0].split()
    if stage != '0':
        raise RuntimeError('DunitWM gitlink is conflicted')

    def actual() -> str | None:
        result = git(wm, 'rev-parse', '--show-toplevel') if wm.is_dir() else None
        if result is None or result.returncode or Path(result.stdout.strip()).resolve() != wm.resolve():
            return None
        head = git(wm, 'rev-parse', 'HEAD')
        return head.stdout.strip() if not head.returncode else None

    current = actual()
    if current == expected and cargo.is_file():
        return
    if current is not None:
        work = git(wm, 'status', '--porcelain', '--untracked-files=normal')
        if work.returncode or work.stdout.strip():
            raise RuntimeError(f'DunitWM checkout {current[:12]} differs from pin {expected[:12]} and has local changes; preserve your changes and update the submodule manually')
    elif cargo.is_file():
        raise RuntimeError('unmanaged DunitWM source directory cannot be verified against the pinned gitlink; preserve it and initialize the submodule manually')
    print(f'[DUNIT-WM] synchronizing compositor {current[:12] if current else "missing"} -> {expected[:12]}', flush=True)
    update = git(root, 'submodule', 'update', '--init', '--recursive', str(WM))
    if update.returncode:
        raise RuntimeError('DunitWM submodule update failed: ' + update.stderr.strip())
    if actual() != expected or not cargo.is_file():
        raise RuntimeError('DunitWM source does not match the recorded gitlink after update')


if __name__ == '__main__':
    try:
        ensure(Path.cwd())
    except (RuntimeError, OSError) as exc:
        print(f'[DUNIT-WM] {exc}', file=sys.stderr)
        sys.exit(1)
