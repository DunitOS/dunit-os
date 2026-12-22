#!/usr/bin/env python3
"""Build native SDK GUI fixtures and run them through qemu_test.py."""
import argparse
import json
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from dunit_cli import ROOT, TEST_ATTRIBUTES, build, cargo, create, project
from dunit_manifest import installed_manifest


def main(fixture=None):
    parser = argparse.ArgumentParser(description=__doc__)
    if fixture is None:
        parser.add_argument('fixture', choices=('resize', 'canvas', 'component', 'theme', 'effects', 'backdrop', 'motion', 'buttons', 'checks', 'input', 'multiline', 'scroll', 'scroll_xy', 'autoscroll', 'slider', 'spinbox', 'vertical_slider', 'progress', 'menus', 'workspace', 'list', 'tree', 'collections', 'lifecycle', 'latency', 'scheduler_latency', 'raster', 'console', 'modifiers', 'transfer', 'transfer_blob', 'matrix', 'clipboard', 'shellprobe', 'threads'))
    parser.add_argument('--accel', choices=('auto', 'kvm', 'tcg'), default='tcg')
    parser.add_argument("--markers-file", type=Path)
    parser.add_argument("--run-dir", type=Path)
    parser.add_argument("--cpus", type=int, default=1)
    parser.add_argument("--cmd-timeout", type=int, default=180)
    parser.add_argument("--timeout", type=int, default=360)
    image = parser.add_mutually_exclusive_group()
    image.add_argument("--reuse-image", action="store_true")
    image.add_argument("--iso", type=Path, help="use an existing image containing this fixture")
    parser.add_argument("--pin-vcpus", help="comma-separated host CPU IDs in guest order")
    parser.add_argument("--qemu-arg", action="append", default=[])
    parser.add_argument("--qmp-transport", choices=("unix", "stdio"), default="unix")
    args = parser.parse_args()
    if args.pin_vcpus and args.run_dir is None:
        parser.error("--pin-vcpus requires --run-dir")
    reuse_image = args.reuse_image or args.iso is not None
    fixture = fixture or args.fixture
    source_name = "sdk_window_resize" if fixture == "resize" else f"sdk_{fixture}"
    app_id = f'sdk_{fixture}_fixture'
    config_name = f'sdk-{fixture.replace("_", "-")}.toml'
    markers=args.markers_file or ROOT / f'tools/{source_name}_markers.json'
    generated_markers = fixture == "scheduler_latency" and args.markers_file is None
    if generated_markers:
        from scheduler_gui_profile import contract as scheduler_contract
        contract = scheduler_contract(args.cpus)
    else:
        contract = json.loads(markers.read_text()) if fixture != "matrix" else {}
    image_profile = contract.get("run", {}).get("image_profile", "dwm")
    boot_configs = {"dwm": "limine_sdk_terminal.conf", "full": "limine_test_terminal.conf"}
    if fixture == "transfer_blob":
        boot_configs["minimal"] = "limine_minimal.conf"
    if image_profile not in boot_configs:
        raise ValueError(f"Unsupported image profile for {fixture}: {image_profile}")
    boot_config = boot_configs[image_profile]

    os.environ["RUSTUP_TOOLCHAIN"] = "nightly"
    os.environ["PATH"] = str(Path(cargo()).parent) + os.pathsep + os.environ["PATH"]
    command = [
        sys.executable,
        str(ROOT / "tools/qemu_test.py"),
        "--markers-file",
        str(markers),
        "--accel",
        args.accel,
        "--post-boot-delay",
        "3",
        "--settle",
        "1.5",
        "--timeout",
        str(args.timeout),
        "--boot-timeout",
        "180",
        "--cmd-timeout",
        str(args.cmd_timeout),
        "--cpus",
        str(args.cpus),
        "--image-profile",
        image_profile,
        "--qmp-transport",
        args.qmp_transport,
    ]
    if reuse_image:
        command += ["--iso", str(args.iso.resolve() if args.iso else ROOT / "build/microkernel.iso")]
    if args.pin_vcpus:
        command += ["--pin-vcpus", args.pin_vcpus]
    for argument in args.qemu_arg:
        command.append(f"--qemu-arg={argument}")
    if args.run_dir:
        args.run_dir = args.run_dir.resolve()
        args.run_dir.mkdir(parents=True, exist_ok=True)
        command += [
            "--workdir",
            str(args.run_dir),
            "--performance-record",
            str(args.run_dir / "metadata.json"),
        ]
    matrix_diagnostics = args.run_dir / "matrix-widget-diagnostics" if args.run_dir else None
    if fixture=='transfer':
        command[command.index('--timeout')+1]='600'
        command[command.index('--cmd-timeout')+1]='480'
    (ROOT / 'build').mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix=f'sdk-{fixture}-', dir=ROOT / 'build') as folder:
        if generated_markers:
            markers = Path(folder) / "markers.json"
            markers.write_text(json.dumps(contract, indent=2) + "\n")
            command[command.index("--markers-file") + 1] = str(markers)
        if not reuse_image:
            folder = Path(folder)
            overlay = folder / 'overlay'
            def install_fixture(source, identity, name, kind='gui'):
                app_folder = folder / identity
                create(argparse.Namespace(path=app_folder, id=identity, name=name, kind=kind))
                fixture_cache = ROOT / 'build/sdk-fixture-target'
                fixture_cache.mkdir(exist_ok=True)
                (app_folder / 'target').symlink_to(fixture_cache, target_is_directory=True)
                if fixture in ('component', 'resize', 'transfer', 'theme'):
                    with (app_folder / 'Cargo.toml').open('a') as manifest_file:
                        manifest_file.write(
                            "dwm_settings = { path = "
                            + json.dumps(str(ROOT / "userspace/dwm_settings"))
                            + " }\n"
                        )
                source_text = TEST_ATTRIBUTES + (ROOT / f"tools/fixtures/{source}.rs").read_text()
                if fixture in ("latency", "raster", "transfer_blob"):
                    with (app_folder / "Cargo.toml").open("a") as manifest_file:
                        manifest_file.write(
                            "libdunit = { path = "
                            + json.dumps(str(ROOT / "userspace/libdunit"))
                            + " }\n"
                        )
                        if fixture == "transfer_blob":
                            manifest_file.write(
                                "dunit_transfer = { path = "
                                + json.dumps(str(ROOT / "runtime/dunit-transfer"))
                                + " }\n"
                            )
                if fixture == "raster":
                    rss = contract.get("run", {}).get("rss_profile", False)
                    source_text += f"\nconst RSS_PROFILE: bool = {str(rss).lower()};\n"
                if fixture == "latency":
                    pipeline = contract.get("run", {}).get("pipeline_profile", False)
                    source_text += f"\nconst PIPELINE_PROFILE: bool = {str(pipeline).lower()};\n"
                    batch = contract.get("run", {}).get("batch_input", False)
                    source_text += f"const BATCH_INPUT: bool = {str(batch).lower()};\n"
                if contract.get("run", {}).get("fixture_release_profile") == "size":
                    with (app_folder / "Cargo.toml").open("a") as f:
                        f.write(
                            '\n[profile.release]\nlto = "fat"\nopt-level = "z"\ncodegen-units = 1\n'
                        )
                (app_folder / "src/main.rs").write_text(source_text)
                if fixture == "raster":
                    shutil.copyfile(ROOT / "tools/fixtures/sdk_raster_scene.rs", app_folder / "src/raster_scene.rs")
                manifest, package, app = project(app_folder)
                artifact = build(manifest, package, app)
                executable = overlay / "app" / app.binary
                executable.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(artifact, executable)
                metadata = overlay / "system/share/dunit/apps" / app.id / "dunit.toml"
                metadata.parent.mkdir(parents=True)
                metadata.write_text(installed_manifest(app))
                return executable
            if fixture == 'console':
                executable = install_fixture(source_name, 'sdk_console_cli', 'Console CLI', 'cli')
                shutil.copyfile(executable, overlay / 'app/console command')
                install_fixture(source_name, 'sdk_console_tui', 'Console TUI', 'tui')
            elif fixture in ('threads', 'transfer_blob'):
                install_fixture(source_name, app_id, f'SDK {fixture.replace("_", " ")} fixture', 'cli')
            elif fixture in ('transfer','clipboard'):
                executable=install_fixture(source_name,app_id,'Transfer source')
                target_id=f'sdk_{fixture}_target'
                metadata=overlay/'system/share/dunit/apps'/target_id/'dunit.toml'
                metadata.parent.mkdir(parents=True)
                document=(overlay/'system/share/dunit/apps'/app_id/'dunit.toml').read_text()
                metadata.write_text(document.replace(f'id = "{app_id}"',f'id = "{target_id}"'))
            else:
                install_fixture(source_name, app_id, f'SDK {fixture} fixture')
            if fixture == 'shellprobe':
                install_fixture('sdk_shell_survivor', 'sdk_shell_survivor', 'Shell isolation survivor')
            if fixture == 'lifecycle':
                install_fixture('sdk_lifecycle_peer', 'sdk_lifecycle_peer', 'Legacy input peer')
            if fixture=='matrix':
                from dnd_matrix import prepare
                markers=prepare(overlay, diagnostics_dir=matrix_diagnostics)
                command[command.index('--markers-file')+1]=str(markers)
                command[command.index('--timeout')+1]='1800'
                command[command.index('--cmd-timeout')+1]='1500'
            elif fixture not in ('threads', 'transfer_blob'):
                config = ROOT / f'tools/fixtures/{source_name}.toml'
                shutil.copyfile(config, overlay / config_name)
                if fixture == "scheduler_latency":
                    document = config.read_text()
                    enabled = "[diagnostics]\nperformance = true"
                    if document.count(enabled) != 1:
                        raise ValueError("scheduler latency fixture must enable diagnostics")
                    disabled = "[diagnostics]\nperformance = false"
                    (overlay / "sdk-scheduler-latency-unprofiled.toml").write_text(document.replace(enabled, disabled))
                    if contract["run"].get("scheduler_latency_peer"):
                        peer = "sdk_scheduler_latency_peer"
                        install_fixture(peer, peer, "Scheduler latency peer")
                        startup = f'entries = ["{app_id}"]'
                        if document.count(startup) != 1:
                            raise ValueError("scheduler latency fixture must start the primary client")
                        pair = document.replace(startup, f'entries = ["{peer}", "{app_id}"]')
                        pair += f'\n[rules.peer]\napp = "{peer}"\nx = 800\ny = 100\nwidth = 320\nheight = 200\nfloating = true\n'
                        (overlay / "sdk-scheduler-latency-pair.toml").write_text(pair)
                        (overlay / "sdk-scheduler-latency-pair-unprofiled.toml").write_text(pair.replace(enabled, disabled))
            if fixture in ('theme', 'effects', 'backdrop', 'motion'):
                profile = (ROOT / 'assets/dwm/sdk/dark.dss').read_text()
                if fixture == 'motion':
                    profile += (ROOT / 'tools/fixtures/sdk_motion_profile.dss').read_text()
                (overlay / 'sdk-theme.dss').write_text(profile)
                if fixture == 'theme':
                    (overlay / 'sdk-save-overlay.toml').write_text('[effects]\nblur_iters = 2\n')
            # DF/IRQ contracts also need the kernel's boot-smoke checks and
            # their full application composition. Other fixtures use DWM.
            kernel_features=['--features','boot-smoke-tests'] if image_profile=='full' else []
            subprocess.run([cargo(), 'check', '--release', *kernel_features,
                '-Z', 'build-std=core,alloc,compiler_builtins', '-Z', 'build-std-features=compiler-builtins-mem',
                '-Z', 'json-target-spec'], cwd=ROOT / 'kernel', check=True)
            command += ['--build', '--initrd-overlay', str(overlay)]
            command += ['--config', boot_config]
        if reuse_image and fixture=='matrix':
            from dnd_matrix import prepare
            overlay=Path(folder)/'overlay';overlay.mkdir()
            markers=prepare(overlay, diagnostics_dir=matrix_diagnostics)
            command[command.index('--markers-file')+1]=str(markers)
            command[command.index('--timeout')+1]='1800'
            command[command.index('--cmd-timeout')+1]='1500'
        status = subprocess.run(command, cwd=ROOT).returncode
        run_dir = args.run_dir or ROOT / "build"
        if not status and fixture == 'matrix':
            from dnd_matrix import verify_image_transfers
            serial = (run_dir / 'qemu-serial.full.log').read_text(errors='replace')
            try:
                verify_image_transfers(serial, json.loads(markers.read_text()))
            except ValueError as error:
                print(error, file=sys.stderr)
                status = 1
        if not status and fixture == 'console' and args.markers_file is None:
            serial = (run_dir / 'qemu-serial.full.log').read_text(errors='replace')
            listing = serial.partition('[STDOUT] dsh /app $ ls\n')[2]
            lines = listing.partition('[STDOUT] dsh /app $ exec\n')[0].splitlines()
            expected = ['[STDOUT] console command', '[STDOUT] gui_terminal', '[STDOUT] musl_fileops']
            displayed = [line for previous, line in zip(lines, lines[1:])
                         if previous == '[STDOUT] [term] ' and line in expected]
            if displayed != expected:
                print(f'Expected separate, sorted terminal listing entries, saw {displayed}')
                status = 1
        if not status and fixture == 'component':
            serial = (run_dir / 'qemu-serial.full.log').read_text(errors='replace')
            frames = re.findall(
                r'\[DAMAGE\] partial composed=(\d+) presented=(\d+) texture=(\d+) screen=(\d+)',
                serial)
            dirty_pixels = 480 * 32
            if len(frames) != 2 or any(
                tuple(map(int, frame[:3])) != (dirty_pixels,) * 3
                or int(frame[3]) <= dirty_pixels for frame in frames
            ):
                print(f'Unexpected component presentation counts: {frames}')
                status=1
        if not status and fixture == 'shellprobe':
            from sdk_shellprobe_report import verify
            verify((run_dir / 'qemu-serial.full.log').read_text(errors='replace'))
        if status:
            serial = run_dir / 'qemu-serial.log'
            if serial.is_file():
                print(serial.read_text(errors='replace')[-16000:])
        if not status and fixture in ('theme', 'effects', 'backdrop', 'motion'):
            from sdk_theme_pixels import verify
            verify(ROOT, fixture, run_dir / 'qemu-serial.full.log')
        return status


if __name__ == '__main__':
    raise SystemExit(main())
