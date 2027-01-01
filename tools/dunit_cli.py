"""Native Dunit SDK workflow, using Cargo artifacts and the system image builder."""
import argparse
import fcntl
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib

from dunit_manifest import load_manifest, parse_manifest, installed_manifest

ROOT = Path(__file__).resolve().parents[1]
STANDALONE = (ROOT / "sdk-layout.json").is_file()
PORTABLE_PROFILE = "portable-static-cli-v1"
X86_PROFILE = "x86_64"
FLAGS = ["--release", "--target", str(ROOT / "userspace/x86_64-unknown-none.json"),
         "-Z", "build-std=core,alloc", "-Z", "build-std-features=compiler-builtins-mem",
         "-Z", "json-target-spec"]
TEST_ATTRIBUTES = '''#![no_std]
#![no_main]
#![cfg_attr(test, feature(custom_test_frameworks))]
#![cfg_attr(test, test_runner(dunit::testing::runner))]
#![cfg_attr(test, reexport_test_harness_main = "__dunit_test_main")]
'''


def cargo():
    configured = os.environ.get("CARGO")
    rustup = Path.home() / ".cargo/bin/cargo"
    return configured or (str(rustup) if rustup.is_file() else "cargo")


def sdk_cargo_options(manifest):
    """Patch requested SDK entry crates; their transitive paths remain relative."""
    if not STANDALONE:
        return []
    layout = json.loads((ROOT / "sdk-layout.json").read_text())
    document = tomllib.loads(manifest.read_text())
    tables = [document, *document.get("target", {}).values()]
    requested = set()
    for table in tables:
        for kind in ("dependencies", "dev-dependencies", "build-dependencies"):
            for alias, dependency in table.get(kind, {}).items():
                if isinstance(dependency, dict):
                    if "path" in dependency or "git" in dependency or dependency.get("registry", "crates-io") != "crates-io":
                        continue
                    name = dependency.get("package", alias)
                else:
                    name = alias
                if name in layout["local_crates"]:
                    requested.add(name)
    options = ["--offline"]
    for name in sorted(requested):
        crate = layout["local_crates"][name]
        options += ["--config", f'patch.crates-io.{json.dumps(name)}.path=' + json.dumps(str(ROOT / crate["path"]))]
    return options


def configure_sdk_cargo_home(manifest):
    """Keep SDK files immutable and registry extraction inside the external project."""
    if not STANDALONE:
        return
    manifest = manifest.expanduser().resolve()
    project_directory = manifest if manifest.is_dir() else manifest.parent
    cargo_home = project_directory / "target/.dunit-cargo-home"
    registry = cargo_home / "registry"
    registry.mkdir(parents=True, exist_ok=True)
    # copytree merges without changing the producer snapshot. Cargo may unpack
    # actual archives here; registry metadata for unused std crates remains real.
    shutil.copytree(ROOT / "cargo-registry", registry, dirs_exist_ok=True)
    os.environ["CARGO_HOME"] = str(cargo_home)


def execution_checkout():
    if not STANDALONE:
        return ROOT
    configured = os.environ.get("DUNIT_OS_CHECKOUT")
    if not configured:
        raise ValueError("standalone run/test requires DUNIT_OS_CHECKOUT: native execution uses the existing OS checkout and tools/qemu_test.py")
    checkout = Path(configured).expanduser().resolve()
    for name in ("tools/qemu_test.py", "kernel/Cargo.toml", "Makefile"):
        if not (checkout / name).is_file():
            raise ValueError(f"DUNIT_OS_CHECKOUT is incomplete: {checkout / name}")
    # Require the same public ABI, rather than silently running against another contract.
    for source in (ROOT / "abi").glob("*.abi"):
        target = checkout / "abi" / source.name
        if not target.is_file() or source.read_bytes() != target.read_bytes():
            raise ValueError(f"DUNIT_OS_CHECKOUT ABI differs: {source.name}")
    print(f"[dunit] native execution delegated to {checkout / 'tools/qemu_test.py'}", flush=True)
    return checkout


def checked(command, **kwargs):
    return subprocess.run(command, check=True, **kwargs)


def project(path):
    manifest = path.expanduser().resolve()
    if manifest.is_dir():
        manifest /= "Cargo.toml"
    result = checked([cargo(), *sdk_cargo_options(manifest), "metadata", "--format-version=1", "--no-deps", "--manifest-path", str(manifest)],
                     capture_output=True, text=True)
    packages = json.loads(result.stdout)["packages"]
    package = next((p for p in packages if Path(p["manifest_path"]).resolve() == manifest), None)
    if package is None:
        raise ValueError(f"{manifest}: select an application package, not a virtual workspace")
    bins = [target["name"] for target in package["targets"] if "bin" in target["kind"]]
    app = load_manifest(manifest.with_name("dunit.toml"), bins, ROOT / "abi/rights.abi")
    return manifest, package, app


def build(manifest, package, app, tests=False, *, architecture="x86_64", target_dir=None, locked=False):
    if architecture == "x86_64":
        flags = FLAGS
        action = "test" if tests else "build"
        linker = []
    elif architecture == "aarch64" and not tests:
        # Same qualified static Rust target as userspace/minimal-aarch64.mk.
        action = "rustc"
        flags = ["--release", "--target", "aarch64-unknown-none-softfloat",
                 "-Z", "build-std=core,alloc", "-Z", "build-std-features=compiler-builtins-mem"]
        linker = ["--", "-C", "link-arg=-z", "-C", "link-arg=max-page-size=0x1000",
                  "-C", "link-arg=-z", "-C", "link-arg=noexecstack"]
    else:
        raise ValueError(f"unsupported SDK build profile: {architecture}, tests={tests}")
    command = [cargo(), *sdk_cargo_options(manifest), action, "--manifest-path", str(manifest),
               "--bin", app.binary, *flags, "--message-format=json"]
    if locked:
        command += ["--locked"]
    if tests:
        command += ["--no-run"]
    command += linker
    environment = None
    if target_dir is not None:
        environment = dict(os.environ, CARGO_TARGET_DIR=str(target_dir))
    process = subprocess.Popen(command, cwd=manifest.parent, stdout=subprocess.PIPE, text=True,
                               env=environment)
    artifacts = []
    for line in process.stdout:
        message = json.loads(line)
        if message.get("reason") == "compiler-message":
            rendered = message["message"].get("rendered")
            if rendered:
                print(rendered, file=sys.stderr, end="")
        if (message.get("reason") == "compiler-artifact" and message.get("package_id") == package["id"]
                and message["target"]["name"] == app.binary and message["profile"]["test"] == tests
                and message.get("executable")):
            artifacts.append(Path(message["executable"]))
    if process.wait():
        raise subprocess.CalledProcessError(process.returncode, command)
    if len(artifacts) != 1 or not artifacts[0].is_file():
        raise RuntimeError("Cargo did not report exactly one executable for the selected target")
    print(f"[dunit] {'test' if tests else 'application'} ELF: {artifacts[0]}", flush=True)
    return artifacts[0]


def resolve_build_profile(package, requested=None):
    """Host Cargo metadata only: absence preserves every older project's build."""
    metadata = package.get("metadata")
    if metadata is None:
        metadata = {}
    if not isinstance(metadata, dict):
        raise ValueError("Cargo package metadata must be a table")
    dunit = metadata.get("dunit", {})
    if not isinstance(dunit, dict):
        raise ValueError("package.metadata.dunit must be a table")
    declared = dunit.get("build_profile", X86_PROFILE)
    if declared not in (PORTABLE_PROFILE, X86_PROFILE):
        raise ValueError(f"unknown package.metadata.dunit.build_profile: {declared!r}; expected {PORTABLE_PROFILE!r} or {X86_PROFILE!r}")
    if requested is None:
        return declared
    if requested not in ("portable", "x86_64"):
        raise ValueError(f"unknown requested build profile: {requested!r}")
    return PORTABLE_PROFILE if requested == "portable" else X86_PROFILE


def require_portable_profile(kind):
    if kind != "cli":
        raise ValueError("portable build profile supports static native Rust CLI only; use --build-profile x86_64 for TUI/GUI")
    if STANDALONE:
        raise ValueError("portable build profile requires a complete SDK source checkout; use --build-profile x86_64 for the existing standalone SDK")


def create(args):
    import re
    destination = args.path.expanduser().absolute()
    identifier = args.id or destination.name.replace('-', '_')
    if not re.fullmatch(r'[a-z][a-z0-9_]{0,63}', identifier):
        raise ValueError("new: --id must be a lowercase Rust/Cargo identifier, 1..64 bytes")
    requested = getattr(args, "build_profile", None)
    profile = (PORTABLE_PROFILE if args.kind == "cli" and not STANDALONE else X86_PROFILE) if requested is None else resolve_build_profile({}, requested)
    if profile == PORTABLE_PROFILE:
        require_portable_profile(args.kind)
    manifest_text = (
        f'schema_version = 1\n\n[application]\nid = {json.dumps(identifier)}\n'
        f'name = {json.dumps(args.name or identifier, ensure_ascii=False)}\nkind = "{args.kind}"\n'
        f'binary = {json.dumps(identifier)}\ncapabilities = []\n')
    if args.kind == "gui":
        manifest_text += 'icon = "/assets/icons/monitor.rgba"\n'
    parse_manifest(manifest_text, destination / "dunit.toml", [identifier], ROOT / "abi/rights.abi")
    # mkdir is intentionally exclusive: never overwrite an existing project.
    destination.mkdir(parents=True)
    (destination / "src").mkdir()
    sdk_path = (os.path.relpath(ROOT / "runtime/dunit", destination) if STANDALONE
                else str(ROOT / "runtime/dunit"))
    (destination / "Cargo.toml").write_text(
        f'[package]\nname = {json.dumps(identifier)}\nversion = "0.1.0"\nedition = "2021"\n\n'
        f'[dependencies]\ndunit = {{ path = {json.dumps(sdk_path)}'
        + (', features = ["gui"]' if args.kind == "gui" else '') + ' }\n'
        + (f'\n[package.metadata.dunit]\nbuild_profile = {json.dumps(PORTABLE_PROFILE)}\n' if profile == PORTABLE_PROFILE else ''))
    (destination / "dunit.toml").write_text(manifest_text, encoding="utf-8")
    source = TEST_ATTRIBUTES + '''
#[dunit::main]
fn main() -> dunit::Result<()> {
    dunit::println!("[SDKAPP] ok")?;
    Ok(())
}

#[dunit::test]
fn native_file_roundtrip() -> dunit::Result<()> {
    let path = "sdk-example.txt";
    dunit::fs::write(path, b"Hello, Dunit!")?;
    assert_eq!(dunit::fs::read(path)?, b"Hello, Dunit!");
    dunit::fs::remove_file(path)?;
    let manifest = dunit::fs::read_to_string("/system/share/dunit/apps/__APP_ID__/dunit.toml")?;
    assert!(manifest.contains("schema_version = 1"));
    Ok(())
}
'''.replace("__APP_ID__", identifier)
    if args.kind == "gui":
        template = (ROOT / "tools/templates/gui.rs").read_text()
        source = TEST_ATTRIBUTES + template
    (destination / "src/main.rs").write_text(source, encoding="utf-8")
    print(f"[dunit] created {destination}")


def boot(args, app, artifact, tests, native_environment):
    # The checkout Makefile owns all native output paths. Keep its original
    # Cargo cache/toolchain, independent of the application SDK cache and target.
    native_environment = native_environment.copy()
    native_environment.pop("CARGO_TARGET_DIR", None)
    checkout = execution_checkout()
    if app.kind == "gui" and (args.args or getattr(args, "input", []) or getattr(args, "input_ready", None)):
        raise ValueError("GUI launch currently accepts no guest arguments or terminal input")
    if not math.isfinite(args.timeout) or args.timeout <= 0:
        raise ValueError("--timeout must be finite and positive")
    for argument in args.args:
        if not argument or any(c.isspace() or ord(c) < 32 or ord(c) > 126 for c in argument):
            raise ValueError("guest arguments must be nonempty ASCII words: the recovery console has no quoting syntax")
    build_dir = checkout / "build"
    build_dir.mkdir(exist_ok=True)
    # The repository has one shared image directory. Prevent overlapping SDK builds.
    with (build_dir / "cargo-dunit.lock").open('w') as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        with tempfile.TemporaryDirectory(prefix="sdk-", dir=build_dir) as temporary:
            staging = Path(temporary)
            overlay = staging / "overlay"
            executable = overlay / "app" / app.binary
            executable.parent.mkdir(parents=True)
            shutil.copyfile(artifact, executable)
            metadata = overlay / "system/share/dunit/apps" / app.id / "dunit.toml"
            metadata.parent.mkdir(parents=True)
            metadata.write_text(installed_manifest(app), encoding="utf-8")
            required = ["[TERM-007] Starting main loop", f"[EXEC] /app/{app.binary} returned code=0"]
            if tests:
                required.append("[SDKTEST] OK count=")
            markers = {"required": required, "forbidden": ["[PANIC]", "[SDK] PANIC", "[SDKTEST] FAIL"]}
            guest_command = " ".join(["exec", f"/app/{app.binary}", *args.args])
            inputs = getattr(args, "input", [])
            if inputs:
                if any(any(ord(c) < 32 or ord(c) > 126 for c in line) for line in inputs):
                    raise ValueError("--input lines must contain printable ASCII")
                ready = getattr(args, "input_ready", None)
                steps = ([{"wait_marker": ready}] if ready else [{"delay_ms": 500}])
                steps += [{"type_text": line} for line in inputs]
                markers["run"] = {"command_actions": {guest_command: steps}}
            if app.kind == "gui":
                # Only this installed app is autostarted; compositor owns launch.
                config = overlay / "sdk-desktop.toml"
                config.write_text(
                    '[meta]\nschema_version = 2\n[dock]\nentries = [' + json.dumps(app.id) + ']\n'
                    '[launcher]\nentries = [' + json.dumps(app.id) + ']\n'
                    '[startup]\nentries = [' + json.dumps(app.id) + ']\nself_test = false\n'
                    '[shortcuts]\ncmd_mod = "super"\nwin_close = true\n')
                exit_marker = f"[GUI-EXIT] app={app.id} kind=0 code=0"
                presented = f"[GUI-PRESENT] app={app.id}"
                markers["required"] = ["[TERM-007] Starting main loop", "gui_server: desktop ready", exit_marker]
                steps = []
                if tests:
                    markers["required"].append("[SDKTEST] OK count=")
                else:
                    markers["required"].append(presented)
                    steps = [{"wait_marker": presented, "timeout": args.timeout},
                             {"wait_marker": "gui_server: desktop ready", "timeout": args.timeout},
                             {"delay_ms": 2000},
                             {"execute": "send-key", "arguments": {"keys": [
                                 {"type": "qcode", "data": "meta_l"}, {"type": "qcode", "data": "q"}], "hold-time": 80}}]
                steps.append({"wait_marker": f"[GUI-EXIT] app={app.id} ", "timeout": args.timeout})
                markers["run"] = {"command_actions": {"exec /app/gui_server": steps}}
                markers["forbidden"] += ["gui_server: FAIL", "gui_server: PANIC",
                                         "[WELCOME] Live DWM client started",
                                         "[WELCOME-INSTALLER] private worker ready"]
            marker_path = staging / "markers.json"
            marker_path.write_text(json.dumps(markers))
            kernel_features=[] if app.kind=="gui" else ["--features","boot-smoke-tests"]
            checked([cargo(), "check", "--release", *kernel_features,
                     "-Z", "build-std=core,alloc,compiler_builtins",
                     "-Z", "build-std-features=compiler-builtins-mem", "-Z", "json-target-spec"], cwd=checkout / "kernel", env=native_environment)
            command = [sys.executable, str(checkout / "tools/qemu_test.py"), "--build",
                       "--initrd-overlay", str(overlay), "--markers-file", str(marker_path),
                       "--accel", args.accel, "--timeout", str(args.timeout),
                       "--boot-timeout", str(args.timeout), "--cmd-timeout", str(args.timeout),
                       "--post-boot-delay", "3", "--settle", "4",
                       "--cmd", guest_command]
            if app.kind == "gui":
                command[-2:] = ["--cmd", "exec /app/setup import-desktop /sdk-desktop.toml", "--cmd", "exec /app/gui_server"]
                command += ["--image-profile","dwm","--config","limine_sdk_terminal.conf"]
            checked(command, cwd=checkout, env=native_environment)


def main(argv=None):
    parser = argparse.ArgumentParser(prog="cargo dunit", description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    new = commands.add_parser("new", help="create a native CLI/TUI/GUI application")
    new.add_argument("path", type=Path)
    new.add_argument("--id")
    new.add_argument("--name")
    new.add_argument("--kind", choices=("cli", "tui", "gui"), default="cli")
    new.add_argument("--build-profile", choices=("portable", "x86_64"),
                     help="default: portable for CLI in a source checkout, x86_64 otherwise")
    for name in ("build", "run", "test"):
        command = commands.add_parser(name)
        command.add_argument("--manifest-path", type=Path, default=Path("Cargo.toml"))
        if name == "build":
            profiles = command.add_mutually_exclusive_group()
            profiles.add_argument("--build-profile", choices=("portable", "x86_64"),
                                  help="override Cargo project build profile for this invocation")
            profiles.add_argument("--portable-preview", action="store_true", help="explicit experimental dual native static CLI artifact set (source checkout only)")
            command.add_argument("--portable-output", type=Path, help="new exclusive host generation directory for a portable build")
            command.add_argument("--portable-resources", type=Path, help="explicit common asset directory for a portable build")
        if name != "build":
            command.add_argument("--accel", choices=("auto", "kvm", "tcg"), default="auto")
            command.add_argument("--timeout", type=float, default=240)
            command.add_argument("args", nargs="*", help="guest arguments (after --)")
            if name == "run":
                command.add_argument("--input", action="append", default=[], help="type a line into the guest, repeatable")
                command.add_argument("--input-ready", help="wait for an application prompt before typing")
    arguments = list(sys.argv[1:] if argv is None else argv)
    if arguments[:1] == ["dunit"]:
        arguments.pop(0)
    args = parser.parse_args(arguments)
    os.environ["RUSTUP_TOOLCHAIN"] = "nightly"
    # Make's cargo and the subprocesses must use the same rustup toolchain.
    os.environ["PATH"] = str(Path(cargo()).parent) + os.pathsep + os.environ["PATH"]
    try:
        if args.command == "new":
            create(args)
        else:
            if args.command != "build":
                execution_checkout()
            native_environment = os.environ.copy()
            configure_sdk_cargo_home(args.manifest_path)
            manifest, package, app = project(args.manifest_path)
            profile = resolve_build_profile(package, getattr(args, "build_profile", None))
            if args.command == "build" and args.portable_preview:
                profile = PORTABLE_PROFILE
            if args.command == "build" and profile == PORTABLE_PROFILE:
                require_portable_profile(app.kind)
                from dunit_portable import build_preview
                workspace = Path(checked([cargo(), "locate-project", "--workspace", "--message-format", "plain",
                    "--manifest-path", str(manifest)], capture_output=True, text=True).stdout.strip()).parent
                lock = workspace / "Cargo.lock"
                if not lock.is_file():
                    checked([cargo(), "generate-lockfile", "--manifest-path", str(manifest)], cwd=workspace)
                base = Path(os.environ.get("CARGO_TARGET_DIR", str(workspace / "target"))).resolve() / "dunit-portable-build"
                # Explicit preview retains its original exclusive output contract.
                # Ordinary profiled builds publish an immutable, verified generation
                # by content identity; repeated identical builds need no new space.
                cached = args.portable_output is None and not args.portable_preview
                output = args.portable_output or workspace / "target/dunit/portable" / app.id
                if cached:
                    output = workspace / "target/dunit/portable-profile" / app.id
                def compile_target(arch):
                    try:
                        return build(manifest, package, app, architecture=arch, target_dir=base / arch, locked=True)
                    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
                        raise RuntimeError(f"portable static CLI compilation failed for {arch}; no new generation published. "
                                           f"Check nightly rust-src, target-compatible dependencies and static SDK support; "
                                           f"use --build-profile x86_64 only to intentionally build a single ISA. {error}") from error
                build_preview(output, app, args.portable_resources, compile_target, lock, ROOT, cached=cached)
            else:
                if args.command == "build" and (args.portable_output is not None or args.portable_resources is not None):
                    raise ValueError("portable options require a portable build profile")
                if args.command != "build" and profile == PORTABLE_PROFILE:
                    if app.kind != "cli":
                        raise ValueError("portable project profile is valid for native static Rust CLI only")
                    print(f"[dunit] {args.command}: native x86_64 execution/test only; general ARM launcher is not qualified", flush=True)
                artifact = build(manifest, package, app, args.command == "test")
                if args.command != "build":
                    boot(args, app, artifact, args.command == "test", native_environment)
        return 0
    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"[dunit] {error}", file=sys.stderr)
        if isinstance(error, subprocess.CalledProcessError) and error.stderr:
            print(error.stderr, file=sys.stderr)
        return 1
