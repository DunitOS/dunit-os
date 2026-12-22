#!/usr/bin/env python3
"""Host contract tests for the mixed C++ runtime workload auditing entry point."""
from contextlib import contextmanager
import hashlib
import json
from pathlib import Path
import shutil
import struct
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent / "sdk/runtime"))
import build_libcxx_shared as shared
import verify_runtime_workload as audit
import dunit_cxx_runtime_project as project
import dunit_cxx_runtime_shared as sdk_shared
import release_archive


# Source-derived demangled spellings, not output of a native link in these tests.
CV_CLOCK = ("std::__1::condition_variable::notify_all()", "std::__1::chrono::steady_clock::now()",
            "std::__1::chrono::system_clock::now()")
WAIT = ("std::__1::__atomic_monitor_global(void const*)",
        "std::__1::__atomic_wait_global_table(void const*, long)")
NOTIFY = "std::__1::__atomic_notify_all_global_table(void const*)"
WORKERS = ("workload_start_bridge_thread", "workload_worker", "workload_clocks")
FS = tuple(shared.FILESYSTEM_NAMESPACE + operation + "path const&)" for operation in shared.FILESYSTEM_FUNCTIONS)


def listing(names, prefix=" U "):
    return "".join(prefix + name + "\n" for name in names)


def mock_elf(kind):
    return b"\x7fELF\x02\x01\x01" + b"\0" * 9 + struct.pack("<HH", kind, 62) + b"\0" * 44


class WorkloadAuditTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def write(self, name, data):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        return path

    def test_dynamic_core_needs_c_clock_and_real_std_runtime(self):
        data = listing((*CV_CLOCK, *WAIT, "clock_gettime"))
        audit.require_bridge_imports(data, filesystem=False)
        for absent in ("clock_gettime", "__atomic_monitor_global", "__atomic_wait_global_table",
                       "steady_clock::now", "condition_variable"):
            with self.subTest(absent=absent), self.assertRaisesRegex(ValueError, "bridge import table lacks strong"):
                audit.require_bridge_imports(data.replace(absent, "not_present"), filesystem=False)

    def test_dynamic_filesystem_needs_real_cpp_imports_not_posix_facades(self):
        data = listing((*CV_CLOCK, *WAIT, "clock_gettime"))
        fs = listing(FS)
        audit.require_bridge_imports(data + fs, filesystem=True)
        with self.assertRaisesRegex(ValueError, "core dynamic fixture unexpectedly uses filesystem"):
            audit.require_bridge_imports(data + fs, filesystem=False)
        for invalid in (" U rename\n U readdir\n", listing(FS, " w ")):
            with self.subTest(invalid=invalid), self.assertRaisesRegex(ValueError, "strong native ELF"):
                audit.require_bridge_imports(data + invalid, filesystem=True)

    def test_workload_elf_checks_atomic_and_worker_roles_not_just_any_import(self):
        profile = self.write("runtime.json", b"controlled profile")
        image = self.write("app", b"marker used only to digest fixture")
        bridge = self.write("bridge.so", b"different marker bytes")
        provider = self.write("libc++.so.1", b"simulated provider")
        sizes = {key: {"library_sha256": audit.sdk.digest(provider)} for key in project.ARCHIVES}
        executables = {
            (image, "--undefined-only"): listing((*WORKERS, NOTIFY)),
            (bridge, "--undefined-only"): listing((*CV_CLOCK, *WAIT, "clock_gettime")),
            (bridge, "--defined-only"): listing(WORKERS, "00010 T "),
            (image, "--defined-only"): listing((*WORKERS, *CV_CLOCK, *WAIT, NOTIFY, *FS), "00010 T "),
        }

        def nm(command, **_):
            return executables[(command[-1], next(flag for flag in command if flag.endswith("-only")
                                                  and flag != "--extern-only"))]

        with (patch.object(audit, "llvm_programs", return_value={"llvm-nm": "mock-nm"}),
              patch.object(audit, "verify_image") as verify_elf,
              patch.object(audit, "project_provider", return_value=audit.RuntimeProject(
                  self.root, self.root, {"libcxx": provider}, sizes)),
              patch.object(audit, "verify_lineage", return_value=None),
              patch.object(audit.subprocess, "check_output", side_effect=nm),
              patch.object(audit.subprocess, "run") as static_check,
              patch.object(audit.sdk, "require_profile_image")):
            audit.verify("dynamic", image, bridge, profile, self.root, runtime_lineage="stock-da0463d6")
            self.assertEqual(verify_elf.call_count, 3)
            valid = executables.copy()
            for path, flag, replacement, issue in (
                (image, "--undefined-only", listing((*WORKERS, *WAIT)), "PIE import table lacks strong"),
                (bridge, "--undefined-only", listing((*CV_CLOCK, NOTIFY, "clock_gettime")), "bridge import table lacks strong"),
                (bridge, "--defined-only", listing(WORKERS, "00010 W "), "bridge export table lacks strong"),
            ):
                with self.subTest(path=path, issue=issue), self.assertRaisesRegex(ValueError, issue):
                    executables[(path, flag)] = replacement
                    audit.verify("dynamic", image, bridge, profile, self.root, runtime_lineage="stock-da0463d6")
                executables.update(valid)
            audit.verify("static-filesystem", image, None, profile, self.root, runtime_lineage="stock-da0463d6")
            static_check.assert_called_once()
            executables[(image, "--defined-only")] = listing(FS, "00010 T ")
            with self.assertRaisesRegex(ValueError, "static workload definition table lacks strong"):
                audit.verify("static-filesystem", image, None, profile, self.root, runtime_lineage="stock-da0463d6")

    def local_project(self, mode, filesystem, *, native_tls=False):
        sysroot = self.root / "sysroot"
        for name in ("stdio.h", "string.h", "dunit/syscall.h"):
            self.write(f"sysroot/include/{name}", name.encode())
        for name in ("crt1.o", "Scrt1.o", "crti.o", "crtn.o"):
            self.write(f"sysroot/lib/{name}", mock_elf(1))
        static_musl = self.write("sysroot/lib/libc.a", b"!<arch>\n" + bytes([native_tls]))
        stock = mock_elf(3) + bytes([native_tls])
        self.write("sysroot/lib/libc.so", stock)
        self.write("sysroot/" + audit.sdk.LOADER_INPUT, stock)
        resource = self.write("resource/include/stddef.h", b"compiler resource").parent
        source = self.root / "relocated test project"
        shutil.copytree(audit.FIXTURE, source, dirs_exist_ok=True)
        name = f"packages-{mode}"
        abi_headers = self.write(f"{name}/libcxx/include/c++/v1/__config_site", (
            f"#define _LIBCPP_ABI_VERSION 1\n#define _LIBCPP_HAS_MUSL_LIBC 1\n"
            f"#define _LIBCPP_HAS_FILESYSTEM {int(filesystem)}\n").encode())
        for header in ("vector", "string", "charconv"):
            self.write(f"{name}/libcxx/include/c++/v1/{header}", header.encode())
        packages = {key: self.root / name / key for key in project.ARCHIVES}
        packages["builtins"] = self.root / "builtins"
        files = {}
        receipts = {}
        for key, archive in project.ARCHIVES.items():
            shared = mode == "dynamic" and key != "builtins"
            soname, field = sdk_shared.LIBS[key] if shared else (None, "archive_sha256")
            data = mock_elf(3) + key.encode() if shared else b"!<arch>\n" + key.encode()
            relative = f"lib/{soname}" if shared else archive
            files[key] = self.write((packages[key] / relative).relative_to(self.root), data)
            receipts[key] = {"target": audit.sdk.TARGET, "llvm_version": audit.sdk.LLVM_VERSION,
                             "source_sha256": project.runtime.source_sha256(), field: audit.sdk.digest(files[key])}
            if shared:
                receipts[key]["soname"] = soname
        base = audit.sdk.sysroot_inputs(sysroot, pie=mode == "dynamic")
        for key in ("libunwind", "libcxxabi", "libcxx"):
            receipts[key]["sysroot_inputs"] = base
            if key != "libunwind":
                receipts[key].update(unwind_sha256=audit.sdk.digest(files["libunwind"]),
                                     builtins_sha256=audit.sdk.digest(files["builtins"]))
        receipts["libcxx"]["cxxabi_sha256"] = audit.sdk.digest(files["libcxxabi"])
        if filesystem:
            receipts["libcxx"]["filesystem"] = True
        if native_tls:
            receipts["libcxxabi"]["native_tls_destructors"] = True
            if mode == "dynamic":
                parent = self.root / "packages-static/libcxxabi/lib/libc++abi.a"
                receipts["libcxxabi"]["static_abi_sha256"] = audit.sdk.digest(parent)
        for key, receipt in receipts.items():
            self.write((packages[key] / "build.json").relative_to(self.root), json.dumps(receipt).encode())
        _, _, inputs = project.actual_inputs(mode, sysroot, packages, resource)
        profile = self.write(f"runtime-{mode}.json", json.dumps({**project.identity(mode), "sysroot": "sysroot",
                             "project_source": source.name,
                             "packages": {key: str(path.relative_to(self.root)) for key, path in packages.items()},
                             "inputs": inputs}).encode())
        lineage = audit.Lineage(audit.sdk.digest(static_musl), hashlib.sha256(stock).hexdigest(), native_tls)
        return profile, files, source, resource, abi_headers, lineage

    def refresh_profile(self, profile, resource):
        data = json.loads(profile.read_text())
        packages = {key: self.root / name for key, name in data["packages"].items()}
        data["inputs"] = project.actual_inputs(data["mode"], self.root / "sysroot", packages, resource)[2]
        profile.write_text(json.dumps(data))

    def test_static_profile_real_receipt_chain_rejects_text_and_swapped_dependency(self):
        profile, files, source, resource, _, _ = self.local_project("static", True)
        original = files["libcxx"].read_bytes()
        with patch.object(project.runtime, "toolchain", return_value=(None, None, resource)):
            chosen = audit.project_provider(profile, "static-filesystem", self.root, {})
            self.assertEqual(chosen.files, files)
            self.assertEqual(chosen.inputs["libcxx"]["library_sha256"], hashlib.sha256(original).hexdigest())
            files["libcxx"].write_bytes(b"not a native archive")
            path = files["libcxx"].parent.parent / "build.json"
            metadata = json.loads(path.read_text())
            path.write_text(json.dumps({**metadata, "archive_sha256": audit.sdk.digest(files["libcxx"])}))
            with self.assertRaisesRegex(ValueError, "expected ordinary archive"):
                audit.project_provider(profile, "static-filesystem", self.root, {})
            files["libcxx"].write_bytes(original)
            path.write_text(json.dumps({**metadata, "cxxabi_sha256": "0" * 64}))
            with self.assertRaisesRegex(ValueError, "pinned static package chain: libcxx"):
                audit.project_provider(profile, "static-filesystem", self.root, {})
            path.write_text(json.dumps(metadata))
            (source / "main.cpp").write_bytes(b"not the exact workload")
            with self.assertRaisesRegex(ValueError, "exact workload source: main.cpp"):
                audit.project_provider(profile, "static-filesystem", self.root, {})

    def test_dynamic_profile_real_receipt_chain_distinguishes_core_and_optional_filesystem(self):
        # Only readelf's result is mocked; all actual profile, receipt and file digests are computed.
        with patch.object(sdk_shared, "image_metadata"):
            profile, files, _, resource, abi_headers, _ = self.local_project("dynamic", False)
            with patch.object(project.runtime, "toolchain", return_value=(None, None, resource)):
                self.assertEqual(audit.project_provider(profile, "dynamic", self.root, {}).files, files)
                with self.assertRaisesRegex(ValueError, "exact libc\\+\\+ filesystem mode"):
                    audit.project_provider(profile, "dynamic-filesystem", self.root, {})
                with self.assertRaisesRegex(ValueError, "mode does not match"):
                    audit.project_provider(profile, "static-filesystem", self.root, {})
                path = files["libunwind"].parent.parent / "build.json"
                receipts = json.loads(path.read_text())
                path.write_text(json.dumps({**receipts, "sysroot_inputs": {}}))
                with self.assertRaisesRegex(ValueError, "pinned shared package chain: libunwind"):
                    audit.project_provider(profile, "dynamic", self.root, {})
                path.write_text(json.dumps(receipts) + "\n")
                with self.assertRaisesRegex(ValueError, "inputs changed"):
                    audit.project_provider(profile, "dynamic", self.root, {})
                # Independently selected opt-in provider/headers, with a freshly generated profile.
                cxx_receipt = files["libcxx"].parent.parent / "build.json"
                original = json.loads(cxx_receipt.read_text())
                cxx_receipt.write_text(json.dumps({**original, "filesystem": True}))
                self.refresh_profile(profile, resource)
                with self.assertRaisesRegex(ValueError, "exact libc\\+\\+ filesystem mode"):
                    audit.project_provider(profile, "dynamic-filesystem", self.root, {})
                abi_headers.write_text(abi_headers.read_text().replace("FILESYSTEM 0", "FILESYSTEM 1"))
                self.refresh_profile(profile, resource)
                self.assertEqual(audit.project_provider(profile, "dynamic-filesystem", self.root, {}).files, files)
                with self.assertRaisesRegex(ValueError, "exact libc\\+\\+ filesystem mode"):
                    audit.project_provider(profile, "dynamic", self.root, {})
                abi_headers.write_text(abi_headers.read_text() + "#define _LIBCPP_HAS_FILESYSTEM 0\n")
                self.refresh_profile(profile, resource)
                with self.assertRaisesRegex(ValueError, "exact libc\\+\\+ filesystem mode"):
                    audit.project_provider(profile, "dynamic-filesystem", self.root, {})

    @contextmanager
    def tls_symbol_output(self, static, shared):
        # Format-accurate llvm-nm and readelf adapter outputs. Production
        # verify_tls_archive / strong_* parsers are unmocked.
        sysroot = static.sysroot
        libc_a, libc_so = sysroot / "lib/libc.a", sysroot / "lib/libc.so"
        abi_a, abi_so = static.files["libcxxabi"], shared.files["libcxxabi"]
        provider, entry = audit.TLS_PROVIDER, audit.TLS_ENTRY
        archive = {(libc_a, True): f"{provider} T 0 1\n", (abi_a, True): f"{entry} T 0 1\n",
                   (abi_a, False): f"{provider} U \n"}
        dsos = {libc_so: f" 1: 0000000000000010 5 FUNC GLOBAL DEFAULT 4 {provider}\n",
                abi_so: f" 1: 0000000000000010 5 FUNC GLOBAL DEFAULT 4 {entry}\n"
                        f" 2: 0000000000000000 0 FUNC GLOBAL DEFAULT UND {provider}\n"}

        def output(command, **_):
            path = Path(command[-1])
            if command[0] == "readelf":
                return dsos.get(path, "")
            if command[0] == "mock-nm":
                return archive.get((path, "--defined-only" in command), "")
            raise AssertionError(command)

        with patch.object(audit.subprocess, "check_output", side_effect=output):
            yield archive, dsos

    def test_exact_static_pin_rejects_mixed_sysroot_even_with_updated_all_static_receipts(self):
        profile, files, _, resource, _, stock = self.local_project("static", True)
        with patch.object(project.runtime, "toolchain", return_value=(None, None, resource)):
            original = audit.project_provider(profile, "static-filesystem", self.root, {})
            with patch.object(audit.subprocess, "check_output", return_value=""):
                self.assertIsNone(audit.verify_lineage("stock", stock, original, None,
                                                       dynamic=False, nm="mock-nm", env={}))
            self.write("sysroot/lib/libc.a", b"!<arch>\nseparately built archive")
            new = audit.sdk.sysroot_inputs(original.sysroot, pie=False)
            for key in ("libunwind", "libcxxabi", "libcxx"):
                path = files[key].parent.parent / "build.json"
                data = json.loads(path.read_text())
                path.write_text(json.dumps({**data, "sysroot_inputs": new}))
            self.refresh_profile(profile, resource)
            mixed = audit.project_provider(profile, "static-filesystem", self.root, {})
            with self.assertRaisesRegex(ValueError, "pinned static libc.a"):
                audit.verify_lineage("stock", stock, mixed, None, dynamic=False, nm="mock-nm", env={})

    def test_native_tls_requires_matching_pair_receipts_and_strong_wrapper_provider(self):
        with patch.object(sdk_shared, "image_metadata"):
            static_profile, _, _, resource, _, tls = self.local_project("static", True, native_tls=True)
            shared_profile, _, _, _, _, _ = self.local_project("dynamic", True, native_tls=True)
            with patch.object(project.runtime, "toolchain", return_value=(None, None, resource)):
                static = audit.project_provider(static_profile, "static-filesystem", self.root, {})
                shared = audit.project_provider(shared_profile, "dynamic-filesystem", self.root, {})
                with self.tls_symbol_output(static, shared) as (archive, dsos):
                    def verify(selected=shared, paired=static, lineage=tls):
                        return audit.verify_lineage("native-tls", lineage, selected, paired,
                                                   dynamic=True, nm="mock-nm", env={})

                    self.assertEqual(verify(), shared)
                    with self.assertRaisesRegex(ValueError, "requires a paired"):
                        verify(paired=None)
                    mismatches = (static._replace(sysroot=self.root / "other-sysroot"),
                                  static._replace(inputs={**static.inputs, "builtins": {}}))
                    for other in mismatches:
                        with self.subTest(other=other), self.assertRaisesRegex(ValueError, "same SDK sysroot and builtins"):
                            verify(paired=other)
                    with self.assertRaisesRegex(ValueError, "pinned shared libc and loader"):
                        verify(lineage=tls._replace(libc_so_sha256="0" * 64))
                    loader = static.sysroot / audit.sdk.LOADER_INPUT
                    original_loader = loader.read_bytes()
                    loader.write_bytes(mock_elf(3) + b"wrong loader only")
                    with self.assertRaisesRegex(ValueError, "loader and link-time libc.so differ"):
                        verify()
                    loader.write_bytes(original_loader)
                    shared_receipt = shared.abi_package / "build.json"
                    data = shared_receipt.read_text()
                    attrs = json.loads(data)
                    attrs.pop("static_abi_sha256")
                    shared_receipt.write_text(json.dumps(attrs))
                    with self.assertRaisesRegex(ValueError, "paired static ABI archive"):
                        verify()
                    shared_receipt.write_text(data)
                    for current in (static, shared):
                        receipt = current.abi_package / "build.json"
                        data = receipt.read_text()
                        for wrong in (None, False, 1):
                            with self.subTest(receipt=receipt, flag=wrong):
                                attrs = json.loads(data)
                                if wrong is None:
                                    attrs.pop("native_tls_destructors")
                                else:
                                    attrs["native_tls_destructors"] = wrong
                                receipt.write_text(json.dumps(attrs))
                                with self.assertRaisesRegex(ValueError, r"libc\+\+abi TLS receipt"):
                                    verify()
                        receipt.write_text(data)
                    for key, replacement in (((static.sysroot / "lib/libc.a", True), ""),
                                              ((static.files["libcxxabi"], True), f"{audit.TLS_ENTRY} W 0 1\n"),
                                              ((static.files["libcxxabi"], False), "")):
                        with self.subTest(key=key):
                            initial, archive[key] = archive[key], replacement
                            with self.assertRaisesRegex(ValueError, "provider|strong text"):
                                verify()
                            archive[key] = initial
                    for path, replacement in ((static.sysroot / "lib/libc.so", ""),
                                              (shared.files["libcxxabi"], ""),
                                              (shared.files["libcxxabi"], dsos[shared.files["libcxxabi"]].replace(
                                                "GLOBAL DEFAULT UND", "WEAK DEFAULT UND"))):
                        with self.subTest(path=path, replacement=replacement):
                            initial, dsos[path] = dsos[path], replacement
                            with self.assertRaisesRegex(ValueError, "provider|forwarding|unexpected dynamic TLS"):
                                verify()
                            dsos[path] = initial

    def test_valid_same_family_alternate_static_abi_cannot_be_substituted(self):
        with patch.object(sdk_shared, "image_metadata"):
            static_profile, static_files, _, resource, _, tls = self.local_project("static", True, native_tls=True)
            shared_profile, _, _, _, _, _ = self.local_project("dynamic", True, native_tls=True)
            with patch.object(project.runtime, "toolchain", return_value=(None, None, resource)):
                static = audit.project_provider(static_profile, "static-filesystem", self.root, {})
                shared = audit.project_provider(shared_profile, "dynamic-filesystem", self.root, {})
                with self.tls_symbol_output(static, shared):
                    self.assertEqual(audit.verify_lineage("native-tls", tls, shared, static,
                                                           dynamic=True, nm="mock-nm", env={}), shared)
                    abi = static_files["libcxxabi"]
                    abi.write_bytes(abi.read_bytes() + b"another independently validated same-family archive")
                    changed = audit.sdk.digest(abi)
                    for key, field in (("libcxxabi", "archive_sha256"), ("libcxx", "cxxabi_sha256")):
                        path = static_files[key].parent.parent / "build.json"
                        data = json.loads(path.read_text())
                        path.write_text(json.dumps({**data, field: changed}))
                    self.refresh_profile(static_profile, resource)
                    alternate = audit.project_provider(static_profile, "static-filesystem", self.root, {})
                    self.assertEqual(alternate.inputs["libcxxabi"]["library_sha256"], changed)
                    with self.assertRaisesRegex(ValueError, "paired static ABI archive"):
                        audit.verify_lineage("native-tls", tls, shared, alternate,
                                             dynamic=True, nm="mock-nm", env={})

    def test_native_pack_expected_bytes_are_lineage_and_companion_specific(self):
        profile = self.write("runtime-static.json", b"static profile")
        companion = self.write("runtime-dynamic.json", b"shared profile from same synthetic SDK")
        image = self.write("static-app", b"test bytes, not a native ELF")
        library = self.write("libc++.a", b"test bytes, not a native archive")
        definitions = listing((*WORKERS, *CV_CLOCK, *WAIT, NOTIFY, *FS), "00010 T ")
        selected = audit.RuntimeProject(self.root, self.root, {"libcxx": library},
                                        {"libcxx": {"library_sha256": audit.sdk.digest(library)}})
        shared = selected._replace(inputs={key: {"library_sha256": hashlib.sha256(key.encode()).hexdigest()}
                                          for key in ("libcxx", "libcxxabi", "libunwind")})
        lineage = audit.LINEAGES["native-tls-7492af8"]
        with (patch.object(audit, "llvm_programs", return_value={"llvm-nm": "mock-nm"}),
              patch.object(audit, "project_provider", side_effect=(selected, shared)) as provider,
              patch.object(audit, "verify_lineage", return_value=shared) as family,
              patch.object(audit.sdk, "require_profile_image"),
              patch.object(audit.subprocess, "check_output", return_value=definitions),
              patch.object(audit.subprocess, "run"),
              patch.object(audit, "verify_packed", return_value={"verified": True}) as pack):
            result = audit.verify("static-filesystem", image, None, profile, self.root,
                                  runtime_lineage="native-tls-7492af8", paired_profile=companion,
                                  iso=self.root / "image.iso", iso_sha256="a" * 64)
            self.assertEqual(provider.call_args_list[1].args[:2], (companion, "dynamic"))
            self.assertEqual(family.call_args.args[1:4], (lineage, selected, shared))
            expected = pack.call_args.args[2]
            self.assertEqual(expected["/system/lib/libc.so"], lineage.libc_so_sha256)
            self.assertEqual(expected[audit.sdk.INTERPRETER], lineage.libc_so_sha256)
            self.assertEqual(expected["/system/lib/libc++.so.1"], shared.inputs["libcxx"]["library_sha256"])
            self.assertEqual(set(expected), {audit.APP_PATHS["static-filesystem"], audit.sdk.INTERPRETER,
                                             "/system/lib/libc.so", "/system/lib/libc++.so.1",
                                             "/system/lib/libc++abi.so.1", "/system/lib/libunwind.so.1"})
            self.assertEqual(result["paired_package_inputs"], shared.inputs)
            self.assertEqual(result["runtime_lineage"], "native-tls-7492af8")

    def test_packed_iso_hash_and_actual_archive_paths_and_bytes(self):
        iso = self.write("image.iso", b"deterministic ISO stand-in, no VM")
        iso_hash = audit.sdk.digest(iso)
        files = {audit.APP_PATHS["dynamic"]: b"native-workload", audit.sdk.INTERPRETER: b"stock-musl",
                 "/system/lib/libc.so": b"stock-musl", "/system/lib/libc++.so.1": b"current-cxx",
                 "/system/lib/libc++abi.so.1": b"current-abi", "/system/lib/libunwind.so.1": b"current-unwind",
                 "/system/lib/" + audit.BRIDGE: b"current-bridge"}
        expected = {name: hashlib.sha256(payload).hexdigest() for name, payload in files.items()}

        def mock_extract(command, **_):
            self.assertEqual(command[-3:-1], ["-extract", "/boot/root-archive.bin"])
            raw = b"DUNITRD1" + struct.pack("<I", len(files))
            for name, payload in files.items():
                name = name.encode()
                raw += struct.pack("<II", len(name), len(payload)) + name + payload
            Path(command[-1]).write_bytes(raw)
            return audit.subprocess.CompletedProcess(command, 0)

        with patch.object(release_archive.subprocess, "run", side_effect=mock_extract) as xorriso:
            with self.assertRaisesRegex(ValueError, "ISO SHA-256 mismatch"):
                audit.verify_packed(iso, "0" * 64, expected)
            xorriso.assert_not_called()
            self.assertEqual(audit.verify_packed(iso, iso_hash, expected)["payload_sha256"], expected)
            for path in expected:
                with self.subTest(path=path):
                    data = files.pop(path)
                    with self.assertRaisesRegex(ValueError, "missing or mismatched"):
                        audit.verify_packed(iso, iso_hash, expected)
                    files[path] = b"other bytes"
                    with self.assertRaisesRegex(ValueError, "missing or mismatched"):
                        audit.verify_packed(iso, iso_hash, expected)
                    files[path] = data


if __name__ == "__main__":
    unittest.main()
