#!/usr/bin/env python3
"""End-to-end SDK acceptance, including failure propagation in real guests."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from dunit_cli import ROOT, cargo, PORTABLE_PROFILE
from dunit_portable import verify, TARGETS
from check_image_profile import read_archive


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--accel', choices=('auto', 'kvm', 'tcg'), default='tcg')
    args = parser.parse_args()
    environment = os.environ.copy()
    environment['PATH'] = str(ROOT / 'tools') + os.pathsep + str(Path(cargo()).parent) + os.pathsep + environment['PATH']
    environment['RUSTUP_TOOLCHAIN'] = 'nightly'
    logs = ROOT / 'build/sdk-workflow'
    logs.mkdir(parents=True, exist_ok=True)

    def invoke(label, arguments, expected=0, evidence=()):
        log = logs / (label + '.log')
        print(f'[sdk-workflow] {label} → {log}', flush=True)
        with log.open('w') as output:
            result = subprocess.run([cargo(), 'dunit', *map(str, arguments)], cwd=ROOT,
                                    env=environment, stdout=output, stderr=subprocess.STDOUT, timeout=1200)
        content = log.read_text()
        if result.returncode != expected or any(marker not in content for marker in evidence):
            print(content[-12000:])
            raise RuntimeError(f'{label}: unexpected status/evidence (code {result.returncode})')
        if label == "test":
            with tempfile.TemporaryDirectory(prefix="dunit-payload-") as directory:
                installed = Path(directory) / "initrd.img"
                subprocess.run(["mcopy", "-i", str(ROOT / "build/installer-esp.img"),
                                "::/boot/initrd.img", str(installed)], check=True)
                live = (ROOT / "build/initrd.img").read_bytes()
                if installed.read_bytes() != live:
                    raise RuntimeError("SDK Live and installer payloads differ")
                entries = read_archive(live)
                if "/system/share/dunit/apps/sdk_workflow/dunit.toml" not in entries:
                    raise RuntimeError("SDK manifest missing from packaged payload")
        print(f'[sdk-workflow] {label}: OK', flush=True)
        return content

    with tempfile.TemporaryDirectory(prefix='dunit-sdk-') as directory:
        project = Path(directory) / 'hello'
        invoke('new', ['new', project, '--id', 'sdk_workflow'])
        manifest = project / 'Cargo.toml'
        options = ['--manifest-path', manifest]
        guest = [*options, '--accel', args.accel]
        invoke('build', ['build', *options], evidence=('portable preview:',))
        generation_root = project / "target/dunit/portable-profile/sdk_workflow"
        generations = [p for p in generation_root.iterdir() if p.is_dir()]
        if len(generations) != 1:
            raise RuntimeError("profile must publish exactly one new generation for a normal build")
        generation = generations[0]
        app, _, variants, _ = verify(generation / "package")
        if app.id != "sdk_workflow" or set(variants) != set(TARGETS):
            raise RuntimeError("normal SDK build omitted a native architecture")
        invoke('build-repeat', ['build', *options], evidence=(str(generation / "package"),))
        if [p for p in generation_root.iterdir() if p.is_dir()] != generations:
            raise RuntimeError("identical normal SDK build published a duplicate generation")
        # Prove the existing no-project-profile build path remains single x86.
        original_manifest = manifest.read_text()
        marker = f'\n[package.metadata.dunit]\nbuild_profile = "{PORTABLE_PROFILE}"\n'
        if marker not in original_manifest:
            raise RuntimeError("generated CLI is missing its host-only profile")
        manifest.write_text(original_manifest.replace(marker, ""))
        old = invoke('legacy-build', ['build', *options], evidence=('[dunit] application ELF:',))
        if 'portable preview:' in old:
            raise RuntimeError("legacy project unexpectedly opted into dual build")
        legacy_elf, = [Path(line.split(': ', 1)[1]) for line in old.splitlines() if line.startswith('[dunit] application ELF: ')]
        if legacy_elf.read_bytes() != (generation / "symbols/x86_64/sdk_workflow.elf").read_bytes():
            raise RuntimeError("legacy build produced a different x86 native ELF")
        manifest.write_text(original_manifest)
        source = project / 'src/main.rs'
        original_source = source.read_text()
        source.write_text(original_source + '\n#[cfg(target_arch="aarch64")]\ncompile_error!("portable second-ISA refusal");\n')
        invoke('build-arm-failure', ['build', *options], expected=1,
               evidence=('portable second-ISA refusal', 'compilation failed for aarch64', 'no new generation published'))
        if [p for p in generation_root.iterdir() if p.is_dir()] != generations:
            raise RuntimeError("failed second target published an invalid generation")
        verify(generation / "package")
        source.write_text(original_source)
        invoke('run', ['run', *guest], evidence=('[SDKAPP] ok', '/app/sdk_workflow returned code=0'))
        invoke('test', ['test', *guest], evidence=('[SDKTEST] OK count=1', '/app/sdk_workflow returned code=0'))
        source = project / 'src/main.rs'
        original = source.read_text()
        prefix = original.split('#[dunit::test]')[0]
        for label, suffix, markers in (
            ('zero-tests', '', ('[SDKTEST] FAIL no tests discovered', 'returned code=1')),
            ('failed-test', '#[dunit::test]\nfn fails() -> dunit::Result<()> { Err(dunit::Error(dunit::errno::EINVAL)) }\n',
             ('[SDKTEST] FAIL', 'returned code=1')),
            ('panic-test', '#[dunit::test]\nfn panics() { panic!("intentional workflow failure"); }\n',
             ('[SDK] PANIC', 'returned code=101')),
        ):
            source.write_text(prefix + suffix)
            invoke(label, ['test', *guest], expected=1, evidence=markers)
        calc = ROOT / 'userspace/system_apps/calc/Cargo.toml'
        invoke('calc-test', ['test', '--manifest-path', calc, '--accel', args.accel],
               evidence=('[SDKTEST] OK count=2', '/app/calc returned code=0'))
        invoke('calc-run', ['run', '--manifest-path', calc, '--accel', args.accel,
                            '--input-ready', 'calc> ', '--input', '7*6', '--input', 'exit'],
               evidence=('calc: bye', '/app/calc returned code=0'))
    print('[sdk-workflow] all native SDK acceptance cases passed', flush=True)


if __name__ == '__main__':
    main()
