#!/usr/bin/env python3
"""Read the opt-in installed System and independent ESP rescue payloads."""

from dataclasses import dataclass
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import stat
import tempfile

from check_userspace_elf import check, InvalidElf
from pack_initrd import pack


MANIFEST = Path("images/minimal/installed-system-v1.json")
NATIVE_C_MANIFEST = Path("images/minimal/installed-native-c-v1.json")
LAYOUT_MARKER = b"DUNIT-LAYOUT-V1\n"
RESCUE_LIMIT = 2 * 1024 * 1024
TERMINAL_MANIFEST = "/system/services/terminal.toml"
LAYOUT_PATH = "/system/share/dunit-layout.v1"

# Scope guards, not an artifact selection list. The profile manifest chooses
# the payload; these constraints keep a malformed profile from provisioning
# an unbootable System or unrelated artifacts on the recovery ESP.
_REQUIRED_SYSTEM_DIRS = {"/dev", "/devices", "/persist", "/run", "/system/lib",
                         "/tmp", "/users", "/var"}
_REQUIRED_SYSTEM_EXECUTABLES = {"/system/bin/init", "/system/bin/dsh", "/system/bin/fsck_dunit"}
_REQUIRED_SYSTEM_DATA = {TERMINAL_MANIFEST, LAYOUT_PATH}
_DATA_ANCHORS = {"/users", "/var"}
_RESCUE_PATHS = {"/app/dsh", "/assets/exec-path"}

# Add-on v1 is a closed inventory. The manifest declares its typed layout;
# the loader checks this exact set so it cannot override init, provision
# arbitrary executables, or change which paths/roles belong to the rescue.
_NATIVE_C_LAYOUT = {
    "/apps/native-c/bin/musl_ldso": ("musl_ldso", "pie"),
    "/apps/native-c/bin/musl_ldso_nopie": ("musl_ldso_nopie", "dynamic-exec"),
    "/system/lib/ld-musl-x86_64.so.1": ("ld-musl-x86_64.so.1", "loader"),
    "/system/lib/libc.so": ("libc.so", "runtime"),
    "/system/lib/libdunit_test_dep.so": ("libdunit_test_dep.so", "dso"),
    "/system/lib/libdunit_test_plugin.so": ("libdunit_test_plugin.so", "dso"),
}


@dataclass(frozen=True)
class InstalledSystem:
    system_directories: tuple[str, ...]
    system_files: dict[str, bytes]
    executables: frozenset[str]
    data_directories: tuple[str, ...]
    rescue_archive: bytes


def _unique_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise RuntimeError(f"duplicate installed System manifest key: {key!r}")
        result[key] = value
    return result


def _read_bounded(root: Path, source: str, limit: int) -> bytes:
    relative = PurePosixPath(source)
    if relative.is_absolute() or ".." in relative.parts or relative.as_posix() != source:
        raise RuntimeError(f"invalid installed System artifact path: {source!r}")
    path = root / relative
    if not path.resolve().is_relative_to(root) or path.is_symlink() or not path.is_file():
        raise RuntimeError(f"missing or invalid installed System artifact: {source}")
    with path.open("rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit:
            raise RuntimeError(f"installed System artifact exceeds size bound or is empty: {source}")
        data = stream.read(info.st_size + 1)
    if len(data) != info.st_size:
        raise RuntimeError(f"installed System artifact changed during read: {source}")
    return data


def _read_program(root: Path, source: str, limit: int) -> bytes:
    if PurePosixPath(source).parent != PurePosixPath("build/userspace"):
        raise RuntimeError(f"invalid installed System executable source: {source}")
    return _checked_static_program(root, source, limit)


def _read_managed_pbc(root: Path, limit: int) -> bytes:
    # Separate fixed path; never use the Live discovery client as a private worker.
    return _checked_static_program(root, "build/pbc-private/pbc", limit)


def _checked_static_program(root: Path, source: str, limit: int) -> bytes:
    data = _read_bounded(root, source, limit)
    try:
        check(data)
    except InvalidElf as error:
        raise RuntimeError(f"invalid static installed System ELF {source}: {error}") from error
    return data


def _path_list(value):
    if (not isinstance(value, list) or not all(isinstance(item, str) for item in value)
            or len(value) != len(set(value))):
        raise RuntimeError("invalid or duplicate installed System directory entry")
    return tuple(value)


def _path_map(value):
    if not isinstance(value, dict) or not all(isinstance(item, str) for item in value.values()):
        raise RuntimeError("invalid installed System file map")
    return value


def _read_native_artifact(directory: int, name: str, limit: int) -> bytes:
    # All callers supply fixed producer basenames. Open a regular file under
    # the pinned directory, without following a swapped symlink or blocking on
    # a FIFO before we can verify its kind.
    try:
        fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
    except OSError as error:
        raise RuntimeError(f"missing or invalid installed native-C artifact: {name}") from error
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit:
            raise RuntimeError(f"installed native-C artifact exceeds size bound or is not regular: {name}")
        with os.fdopen(fd, "rb", closefd=False) as stream:
            data = stream.read(info.st_size + 1)
    finally:
        os.close(fd)
    if len(data) != info.st_size:
        raise RuntimeError(f"installed native-C artifact changed during read: {name}")
    return data


def _native_c_files(root: Path, remaining: int) -> tuple[dict[str, bytes], frozenset[str]]:
    # Only the explicit add-on needs the producer or readelf. The default
    # image and the static installed session do not depend on either.
    from build_installed_native_c import (
        ARTIFACTS, INTERPRETER, MAX_ARTIFACT_BYTES, MUSL_COMMIT, OUTPUT_NAME,
        build_environment, verify_artifacts,
    )

    try:
        spec = json.loads(_read_bounded(root, str(NATIVE_C_MANIFEST), 4096), object_pairs_hook=_unique_pairs)
    except ValueError as error:
        raise RuntimeError("invalid installed native-C layout manifest") from error
    entries = {path: {"artifact": name, "role": role} for path, (name, role) in _NATIVE_C_LAYOUT.items()}
    if spec != {"version": 1, "entries": entries} or type(spec.get("version")) is not int:
        raise RuntimeError("unexpected installed native-C v1 artifact layout or role")

    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW
    try:
        build = os.open(root / "build", flags)
        try:
            directory = os.open(OUTPUT_NAME, flags, dir_fd=build)
        finally:
            os.close(build)
    except OSError as error:
        raise RuntimeError("missing or invalid build/installed-native-c; run make installed-native-c") from error
    chunks = {}
    try:
        try:
            provenance = json.loads(_read_native_artifact(directory, "artifacts.json", 4096),
                                    object_pairs_hook=_unique_pairs)
        except ValueError as error:
            raise RuntimeError("invalid installed native-C producer provenance") from error
        if (not isinstance(provenance, dict) or set(provenance) != {"target", "musl_commit", "artifacts"}
                or provenance["target"] != "x86_64-dunit" or provenance["musl_commit"] != MUSL_COMMIT
                or not isinstance(provenance["artifacts"], dict)
                or set(provenance["artifacts"]) != set(ARTIFACTS)):
            raise RuntimeError("installed native-C producer requires exact artifacts from pinned Dunit musl")
        for name in ARTIFACTS:
            record = provenance["artifacts"][name]
            if not isinstance(record, dict) or type(record.get("bytes")) is not int:
                raise RuntimeError(f"invalid installed native-C provenance record: {name}")
            data = _read_native_artifact(directory, name, min(remaining, MAX_ARTIFACT_BYTES))
            if record != {"bytes": len(data), "sha256": hashlib.sha256(data).hexdigest()}:
                raise RuntimeError(f"installed native-C artifact does not match provenance: {name}")
            chunks[name] = data
            remaining -= len(data)
    finally:
        os.close(directory)

    if chunks[INTERPRETER] != chunks["libc.so"]:
        raise RuntimeError("installed native-C interpreter does not match libc.so")
    # Check the exact bytes that will be formatted, not a second read of a
    # producer path that could have changed since validation. The same strict
    # ELF/PT_INTERP/DT_NEEDED/RUNPATH checks run even with --no-build.
    with tempfile.TemporaryDirectory(prefix="dunit-native-c-validate-") as temporary:
        snapshot = Path(temporary)
        for name, data in chunks.items():
            (snapshot / name).write_bytes(data)
        verify_artifacts(snapshot, build_environment())
    files = {path: chunks[name] for path, (name, _) in _NATIVE_C_LAYOUT.items()}
    executables = frozenset(path for path, (_, role) in _NATIVE_C_LAYOUT.items()
                            if role in {"pie", "dynamic-exec", "loader"})
    return files, executables


def load_installed_system(root: Path, system_limit: int, *, native_c_v1: bool = False, pbc_v1: bool = False, network_v1: bool = False, fetch_fixture: Path | None = None, fetch_on_request: bool = False) -> InstalledSystem:
    """Load only declared artifacts, bounding reads before image staging."""
    if native_c_v1 and pbc_v1:
        raise RuntimeError("installed PBC and native-C add-ons must remain separate")
    if fetch_on_request and fetch_fixture is None:
        raise RuntimeError("request trigger requires explicit HTTPS fixture")
    if fetch_fixture is not None and not network_v1:
        raise RuntimeError("HTTPS fixture requires sealed network profile")
    if network_v1 and not pbc_v1:
        raise RuntimeError("installed network profile requires protected PBC")
    root = root.resolve()
    try:
        spec = json.loads(_read_bounded(root, str(MANIFEST), 32 * 1024),
                          object_pairs_hook=_unique_pairs)
    except ValueError as error:
        raise RuntimeError(f"invalid installed System manifest: {error}") from error
    if (not isinstance(spec, dict) or set(spec) != {
            "version", "system_directories", "system_executables", "system_data",
            "data_directories", "rescue_files",
        } or type(spec["version"]) is not int or spec["version"] != 1):
        raise RuntimeError("unsupported installed System manifest")
    directories = _path_list(spec["system_directories"])
    data_dirs = _path_list(spec["data_directories"])
    programs = _path_map(spec["system_executables"])
    assets = _path_map(spec["system_data"])
    rescue = _path_map(spec["rescue_files"])
    if (not _REQUIRED_SYSTEM_DIRS.issubset(directories) or set(data_dirs) != _DATA_ANCHORS
            or not _REQUIRED_SYSTEM_EXECUTABLES.issubset(programs)
            or not _REQUIRED_SYSTEM_DATA.issubset(assets) or set(programs) & set(assets)
            or set(rescue) != _RESCUE_PATHS):
        raise RuntimeError("invalid installed System or rescue layout")

    system_files = {}
    remaining = system_limit
    for target, source in programs.items():
        if not target.startswith(("/system/bin/", "/apps/")):
            raise RuntimeError(f"invalid installed System executable path: {target}")
        data = _read_program(root, source, remaining)
        system_files[target] = data
        remaining -= len(data)
    for target, source in assets.items():
        if (not target.startswith(("/system/services/", "/system/share/"))
                or PurePosixPath(source).parent != MANIFEST.with_suffix("")):
            raise RuntimeError(f"invalid installed System data artifact: {target}")
        limit = min(1024, remaining) if target == TERMINAL_MANIFEST else remaining
        data = _read_bounded(root, source, limit)
        system_files[target] = data
        remaining -= len(data)
    if system_files[LAYOUT_PATH] != LAYOUT_MARKER:
        raise RuntimeError("invalid installed System layout marker")

    # Rescue has no authority-bearing executable or disk system metadata.
    if rescue["/app/dsh"] != programs["/system/bin/dsh"] or rescue["/assets/exec-path"] != "assets/exec-path":
        raise RuntimeError("invalid installed System rescue artifact")
    rescue_dsh = system_files["/system/bin/dsh"]
    rescue_asset = _read_bounded(root, rescue["/assets/exec-path"], 1024)
    if len(rescue_dsh) > RESCUE_LIMIT:
        raise RuntimeError("installed System rescue shell exceeds 2 MiB")
    rescue_archive = pack([("/app/dsh", rescue_dsh), ("/assets/exec-path", rescue_asset)])
    if len(rescue_archive) > RESCUE_LIMIT:
        raise RuntimeError("installed System rescue archive exceeds 2 MiB")
    executables = frozenset(programs)
    if native_c_v1:
        addon, addon_execs = _native_c_files(root, remaining)
        if system_files.keys() & addon.keys():
            raise RuntimeError("installed native-C add-on overlaps the static System inventory")
        system_files.update(addon)
        executables |= addon_execs
    if pbc_v1:
        extra = {
            "/system/bin/pbc": _read_managed_pbc(root, remaining),
        }
        remaining -= len(extra["/system/bin/pbc"])
        base = "images/minimal/installed-pbc-v1/"
        for target, name, expected in (
            ("/system/share/dunit-managed-root.v1", "dunit-managed-root.v1",
             b"DUNIT-MANAGED-ROOT-V1\nvar/pbc\n"),
            ("/system/services/pbc.toml", "pbc.toml",
             b'name = "pbc"\nexec = "/system/bin/pbc"\nroot = "var/pbc"\ninbox = "var/pbc-inbox"\n'),
        ):
            value = _read_bounded(root, base + name, min(256, remaining))
            if value != expected:
                raise RuntimeError("invalid installed PBC policy " + name)
            extra[target] = value
            remaining -= len(value)
        if system_files.keys() & extra.keys():
            raise RuntimeError("installed PBC add-on overlaps the static System inventory")
        system_files.update(extra)
        executables |= frozenset(("/system/bin/pbc",))
        data_dirs += ("/var/pbc", "/var/pbc-inbox")
    if network_v1:
        import tomllib
        extra = {"/system/libexec/netd": _read_program(root, "build/userspace/netd", remaining)}
        remaining -= len(extra["/system/libexec/netd"])
        marker = _read_bounded(root, "images/minimal/installed-network-v1/dunit-network.v1", min(64, remaining))
        if marker != b"DUNIT-INSTALLED-NETWORK-V1\n":
            raise RuntimeError("invalid installed network marker")
        extra["/system/share/dunit-network.v1"] = marker
        remaining -= len(marker)
        netd = _read_bounded(root, "services/boot/netd.toml", min(1024, remaining))
        expected = {"name":"netd","exec":"/system/libexec/netd","net_device":0,
                    "net_service":True,"restart":"on-failure","critical":False,"max_restarts":3}
        if tomllib.loads(netd.decode("utf-8")) != expected:
            raise RuntimeError("invalid installed netd single-interface policy")
        extra["/system/boot-services/netd.toml"]=netd
        remaining -= len(netd)
        defaults = _read_bounded(root, "assets/network/defaults.toml", min(1024, remaining))
        # The controlled profile uses stock DHCP, never an ambient/static override.
        config=[line.strip() for line in defaults.splitlines() if line.strip() and not line.lstrip().startswith(b"#")]
        if config != [b"version = 1",b"[nic0]",b"metric = 10",b"dad_probes = 1",b"ipv4 = dhcp",b"ipv6 = none"]:
            raise RuntimeError("invalid installed DHCP defaults")
        extra["/system/share/network/defaults.toml"]=defaults
        if system_files.keys() & extra.keys():
            raise RuntimeError("installed network add-on overlaps System inventory")
        system_files.update(extra)
        executables |= frozenset(("/system/libexec/netd",))
    if fetch_fixture is not None:
        # Never a default production trust store. This is a generated, isolated
        # OpenSSL fixture for a single exact reviewed binary bundle.
        from pbc_network_fixture import POLICY
        if fetch_fixture.is_symlink() or not fetch_fixture.is_dir():
            raise RuntimeError("HTTPS fixture must be a regular directory")
        policy = _read_bounded(fetch_fixture.resolve(), "pbc-fetch.v1", 1024)
        roots = _read_bounded(fetch_fixture.resolve(), "roots.dcrt", 16 * 1024)
        if policy != POLICY or not roots.startswith(b"DCRT"):
            raise RuntimeError("invalid isolated HTTPS package fixture")
        exe = _read_program(root, "build/userspace/pbc_fetcher", remaining)
        remaining -= len(exe)
        service = _read_bounded(root, "images/minimal/installed-network-v1/pbc-fetcher.toml", min(1024, remaining))
        expected_service = b'name = "pbc-fetcher"\nexec = "/system/libexec/pbc_fetcher"\nnet_connect = 2\nrestart = "never"\ncritical = false\nmax_restarts = 0\n'
        if service != expected_service or len(policy) + len(roots) + len(service) > remaining:
            raise RuntimeError("invalid installed HTTPS fixture service")
        extra = {"/system/libexec/pbc_fetcher": exe, "/system/boot-services/pbc-fetcher.toml": service,
                 "/system/boot-services/pbc-fetch.v1": policy, "/system/boot-services/pbc-roots.dcrt": roots}
        if fetch_on_request:
            marker = b"DUNIT-PBC-FETCH-ON-REQUEST-V1\n"
            if len(policy)+len(roots)+len(service)+len(marker)>remaining:
                raise RuntimeError("request trigger exceeds System capacity")
            extra["/system/boot-services/pbc-fetch-on-request.v1"]=marker
        if system_files.keys() & extra.keys():
            raise RuntimeError("HTTPS fixture overlaps System inventory")
        system_files.update(extra)
        executables |= frozenset(("/system/libexec/pbc_fetcher",))
    return InstalledSystem(directories, system_files, executables, data_dirs, rescue_archive)


# One closed, opt-in payload, layered on the exact Minimal installed layout.
# App source/target identities and assets are explicit. The four stock theme
# archives, extra programs/services and all boot-authority manifests stay out.
_DWM_PROGRAMS = {
    "/system/bin/gui_server": "build/userspace/gui_server",
    "/apps/gui_terminal/bin/gui_terminal": "build/userspace/gui_terminal",
    "/apps/gui_calc/bin/gui_calc": "build/userspace/gui_calc",
}
_DWM_PACKAGE = "images/minimal/installed-dwm-v1"
_DWM_DATA = {
    "/system/share/dunit-dwm.v1": f"{_DWM_PACKAGE}/dunit-dwm.v1",
    "/system/share/dwm/compact.toml": f"{_DWM_PACKAGE}/compact.toml",
    **{f"/system/share/{name}": f"assets/{name}" for name in (
        "fonts/DejaVuSans.ttf", "fonts/DejaVuSansMono.ttf", "fonts/DejaVu-LICENSE.txt",
        "dwm/sdk/base.dss", "dwm/sdk/shell.dss", "dwm/sdk/dark.dss",
        "dwm/cursor.txt", "dwm/palettes/default.toml", "wallpapers/wallpaper.bmp",
        "images/logo.rgba", "icons/breeze/gui_calc.rgba", "icons/breeze/gui_terminal.rgba",
        "icons/breeze/LICENSE", "icons/breeze/NOTICE.md",
    )},
}


def load_compact_dwm(root: Path, system_limit: int) -> InstalledSystem:
    """Reject missing, overlapping, invalid or oversized inputs before staging."""
    root = root.resolve()
    base = load_installed_system(root, system_limit)
    files = dict(base.system_files)
    remaining = system_limit - sum(map(len, files.values()))
    if set(_DWM_PROGRAMS) & set(_DWM_DATA) or files.keys() & (_DWM_PROGRAMS.keys() | _DWM_DATA.keys()):
        raise RuntimeError("compact Installed DWM paths overlap")
    for path, source in _DWM_PROGRAMS.items():
        data = _read_program(root, source, min(8 * 1024 * 1024, remaining))
        files[path] = data
        remaining -= len(data)
    for path, source in _DWM_DATA.items():
        data = _read_bounded(root, source, min(8 * 1024 * 1024, remaining))
        files[path] = data
        remaining -= len(data)
    if files["/system/share/dunit-dwm.v1"] != b"DUNIT-DWM-V1\n":
        raise RuntimeError("invalid compact Installed DWM layout marker")
    return InstalledSystem(base.system_directories, files,
                           base.executables | frozenset(_DWM_PROGRAMS),
                           base.data_directories, base.rescue_archive)
