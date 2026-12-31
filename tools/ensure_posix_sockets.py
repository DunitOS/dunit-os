#!/usr/bin/env python3
"""Build the opt-in POSIX socket archive against an existing Dunit musl sysroot."""
import argparse
import filecmp
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / 'runtime/dunit-posix-sockets'
MUSL_NETWORK = ROOT / 'toolchains/dunit-musl/src/network'


def sha256(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def install(sysroot):
    sysroot = sysroot.resolve(strict=True)
    lib = sysroot / 'lib'
    helper = MUSL_NETWORK / 'dunit_local_packet.h'
    if not helper.is_file():
        raise ValueError('pinned Dunit musl private local-packet header is required')
    # The archive is rebuilt on every invocation; record the exact shared
    # implementation and target SDK, not a stale copied private header.
    source_inputs = sorted(p for p in SOURCE.rglob('*') if p.is_file()) + [helper, Path(__file__).resolve()]
    sdk_inputs = [sysroot / 'bin/dunit-cc', lib / 'libc.a',
                  sysroot / 'include/dunit/syscall.h', sysroot / 'include/dunit/socket.h']
    receipt = {'format': 1,
               'source_sha256': {str(p.relative_to(ROOT)): sha256(p) for p in source_inputs},
               'sdk_sha256': {str(p.relative_to(sysroot)): sha256(p) for p in sdk_inputs}}
    header = sysroot / 'include/dunit/posix-sockets.h'
    header.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix='posix-sockets-', dir=lib) as directory:
        folder = Path(directory)
        object_file = folder / 'socket.o'
        archive = folder / 'libdunit_posix_sockets.a'
        subprocess.run([
            sysroot / 'bin/dunit-cc', '-std=c11', '-O2', '-Wall', '-Wextra', '-Werror',
            '-I', SOURCE / 'include', '-I', SOURCE / 'musl-header-adapter',
            '-I', MUSL_NETWORK, '-c', SOURCE / 'socket.c', '-o', object_file,
        ], check=True)
        subprocess.run([sysroot / 'bin/x86_64-dunit-ar', 'rcs', archive, object_file], check=True)
        destination = lib / archive.name
        receipt['archive_sha256'] = sha256(archive)
        if not destination.is_file() or not filecmp.cmp(archive, destination, shallow=False):
            archive.replace(destination)
        metadata = folder / 'posix-sockets-source.json'
        metadata.write_text(json.dumps(receipt, indent=2, sort_keys=True) + '\n')
        record = sysroot / '.dunit-posix-sockets-source.json'
        if not record.is_file() or not filecmp.cmp(metadata, record, shallow=False):
            metadata.replace(record)
    source_header = SOURCE / 'include/dunit/posix-sockets.h'
    if not header.is_file() or not filecmp.cmp(source_header, header, shallow=False):
        shutil.copyfile(source_header, header)
    print(f'[POSIX-SOCKETS] installed {destination.name} ({destination.stat().st_size} bytes)')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--sysroot', type=Path, required=True)
    install(parser.parse_args().sysroot)
