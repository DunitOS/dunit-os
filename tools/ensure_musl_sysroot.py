#!/usr/bin/env python3
"""Invalidate native libc artifacts whenever the actual fork inputs change."""
import hashlib
import os
from pathlib import Path
import shutil
import subprocess


NATIVE_CC = Path(__file__).resolve().with_name("dunit-native-cc")


def native_cc_environment(environ=None):
    env = dict(os.environ if environ is None else environ)
    if env.get("CC") != str(NATIVE_CC):
        env["DUNIT_HOST_CC"] = env.get("CC") or "cc"
        env["CC"] = str(NATIVE_CC)
    env.pop("DUNIT_TCC_LINK_MAP", None)
    return env


def fingerprint(source, *, native=False):
    names = subprocess.check_output(
        ['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard'], cwd=source
    ).split(b'\0')
    digest = hashlib.sha256()
    for name in sorted(set(names)):
        if not name:
            continue
        path = source / os.fsdecode(name)
        if path.is_file():
            digest.update(name + b'\0' + path.read_bytes())
    compiler = str(Path(shutil.which(os.environ.get('CC', 'cc')) or os.environ.get('CC', 'cc')).resolve())
    digest.update(compiler.encode())
    if native:
        # Force older cached libc/crt built under a host-default ISA out.
        digest.update(b'\0dunit-native-cc\0' + NATIVE_CC.read_bytes())
        target_env = native_cc_environment()
        for archive in ('libgcc.a', 'libgcc_eh.a'):
            path = Path(subprocess.check_output(
                [str(NATIVE_CC), '-print-file-name=' + archive],
                env=target_env, text=True,
            ).strip())
            if path.is_absolute() and path.is_file():
                digest.update(b'\0' + archive.encode() + b'\0' + path.read_bytes())
    for key in ('CFLAGS', 'CPPFLAGS', 'LDFLAGS', 'AR', 'RANLIB'):
        digest.update(key.encode() + b'=' + os.environ.get(key, '').encode() + b'\0')
    digest.update(subprocess.check_output([compiler, '--version']))
    return digest.hexdigest()


def install_headers(root, sysroot):
    """Publish common native headers independently of libc's source cache."""
    source = root / 'abi/include'
    for header in sorted(source.rglob('*.h')):
        target = sysroot / 'include' / header.relative_to(source)
        data = header.read_bytes()
        if not target.is_file() or target.read_bytes() != data:
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)


def main():
    root = Path(__file__).resolve().parent.parent
    source = root / 'toolchains/dunit-musl'
    sysroot = root / 'build/dunit-sysroot'
    build = root / 'build/dunit-musl-build'
    stamp = sysroot / '.dunit-source-fingerprint'
    wanted = fingerprint(source, native=True)
    if (sysroot / 'lib/libc.a').is_file() and stamp.is_file() and stamp.read_text().strip() == wanted:
        install_headers(root, sysroot)
        return
    print('[MUSL] source/compiler changed: rebuilding native sysroot', flush=True)
    for path in (sysroot, build):
        if path.is_symlink():
            raise RuntimeError(f'refusing generated-directory symlink: {path}')
        if path.exists():
            shutil.rmtree(path)
    subprocess.run([str(source / 'tools/dunit/build-libc.sh'), str(sysroot)],
                   cwd=root, env=native_cc_environment(), check=True)
    # Record the inputs this build started with. If sources change during the
    # build, the next invocation must detect that change instead of caching it.
    stamp.write_text(wanted + '\n')
    install_headers(root, sysroot)


if __name__ == '__main__':
    main()
