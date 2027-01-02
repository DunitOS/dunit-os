#!/usr/bin/env python3
"""Synthetic release-gate oracle tests. They are not native/public evidence."""
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import os

import test_pbc_release_public as gate
from test_pbc_release import manifest as offline_manifest


def submit(cmd):
    return "[STDOUT] \x1b[?2004l\x1b8\x1b[J\x1b[36mdsh / $ \x1b[39m"+cmd


def child(cmd, pid, marker, code, before=()):
    return [submit(cmd), f"[SPAWN] ready pid={pid}", *before, "[STDOUT] "+marker,
            f"[PROCESS-RUN] exited pid={pid} code={code}", f"[WAIT] pid={pid} kind=0 code={code}"]


def synthetic(profile):
    plan = gate.marker_plan(profile, Path("/synthetic-only"))
    # Synthetic token sequence verifies the strict oracle only; not a fake
    # guest run, and never written anywhere the public gate accepts evidence.
    session = (gate.STOP,gate.INIT_EXIT,gate.CLEAN,gate.DMA_RETIRED,gate.DWM_AFTER)
    baseline = [m for m in plan["required"] if m not in gate.COMMON_REQUIRED and m not in session]
    lines = baseline + [gate.ENTROPY+"fixture",gate.NETD_GRANT,gate.NETD_SPAWN+"21",gate.DHCP]
    commands = gate.CASES
    lines += child(commands[0][0],10,commands[0][1],commands[0][2])
    lines += child(commands[1][0],11,commands[1][1],commands[1][2],before=[
        gate.REQUEST,gate.ADMIT,gate.GRANT,gate.SPAWN+"22",gate.OUTBOUND,gate.REDIRECT,gate.FETCH,
        "[PROCESS-RUN] exited pid=22 code=0","[WAIT] pid=22 kind=0 code=0",
        "[INIT] pbc-fetcher: exited cleanly (code 0)","[INIT] pbc-fetcher: stopped (restart policy)", gate.RESULT])
    for pid,index in ((12,2),(13,3)):
        command,marker,code=commands[index]
        lines += child(command,pid,marker,code)
    if profile=="minimal":
        lines += [submit("exit"),"[PROCESS-RUN] exited pid=3 code=0","[WAIT] pid=3 kind=0 code=0",
                  gate.DMA_RETIRED,"[WAIT] pid=21 kind=0 code=-9",gate.STOP,gate.INIT_EXIT,gate.CLEAN]
    else:
        lines += [submit("echo DUNIT_PBC_PUBLIC_DESKTOP_READY"),gate.DWM_AFTER]
    return "\r\n".join(lines)+"\r\n",plan


class PublicGateTests(unittest.TestCase):
    def reject(self, serial, profile, plan):
        with self.assertRaises((ValueError, AttributeError)):
            gate.verify_serial(serial,profile,plan)

    def test_exact_published_opt_in_source_pin(self):
        pin=gate.source_pin(gate.ROOT)
        self.assertEqual(pin["source_bytes"],810029)
        self.assertEqual(pin["source_sha256"],"ab5a03176ee106d3f0fa90e381da478ddae405918153cca248e682cd0c4a2269")
        self.assertEqual(pin["roots_sha256"],"1cda571aefdadca3ee42cda9e536071f849aae71a9e2650145d33448bb44d603")

    def test_reuses_actual_stock_console_and_desktop_entry_prefix(self):
        for profile in gate.PROFILES:
            folder=Path("/fixture-only")
            old=offline_manifest(profile,folder,source_fetch=True)["run"]["actions"]
            stop=next(i for i,a in enumerate(old) if a.get("type_text")=="pbc -s FFprobe")
            self.assertEqual(gate.entry_prefix(profile,folder),old[:stop])
            plan=gate.marker_plan(profile,folder)
            self.assertEqual(set(plan["run"]),{"ready_marker","actions","trusted_entropy"})
            self.assertTrue(plan["run"]["trusted_entropy"])
            cmds=[a["type_text"] for a in plan["run"]["actions"] if "type_text" in a]
            self.assertEqual([cmd for cmd in cmds if cmd.startswith("pbc ")],[c[0] for c in gate.CASES])
            self.assertEqual(cmds[-1],"exit" if profile=="minimal" else "echo DUNIT_PBC_PUBLIC_DESKTOP_READY")
            self.assertFalse(any(c.startswith(("pbc -i","pbc -u","pbc --install")) for c in cmds))
            if profile=="dwm":
                self.assertTrue(any("relative_motion" in a for a in old[:stop]))

    def test_qemu_uses_actual_iso_and_only_ordinary_user_net(self):
        argv=gate.qemu_argv(Path("/repo/build/dunit_dwm.iso"),Path("/raw"),Path("/raw/markers.json"),"dwm")
        self.assertEqual(argv[argv.index("--iso")+1],"/repo/build/dunit_dwm.iso")
        self.assertIn("--uefi",argv)
        self.assertIn("--qemu-arg=user,id=pbc-public",argv)
        self.assertIn("--qemu-arg=e1000,netdev=pbc-public",argv)
        for word in ("--disk","--scratch-disk","--build","--net-test","hostfwd","proxy","restrict=off"):
            self.assertFalse(any(word in part for part in argv))

    def test_actual_release_pin_identity_and_mutation_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()
            (root/"build").mkdir()
            paths={profile:root/gate.RELATIVE_ISOS[profile] for profile in gate.PROFILES}
            for p in paths.values():p.write_text(p.name)
            pins=root/"build/release-image-pins.txt"
            correct="".join(f"{gate.sha(p)}  {gate.RELATIVE_ISOS[profile]}\n" for profile,p in paths.items())
            pins.write_text(correct)
            values=gate.release_pins(pins,root)
            for profile,p in paths.items():
                self.assertEqual(gate.verify_release_iso(p,profile,values,root),gate.sha(p))
            with self.assertRaises(ValueError):
                gate.verify_release_iso(paths["minimal"],"dwm",values,root)
            paths["minimal"].write_text("changed")
            with self.assertRaises(ValueError):
                gate.verify_release_iso(paths["minimal"],"minimal",values,root)
            paths["minimal"].unlink()
            paths["minimal"].symlink_to(paths["dwm"])
            with self.assertRaises(ValueError):
                gate.verify_release_iso(paths["minimal"],"minimal",values,root)
            for bad in (correct+correct,correct.splitlines()[0]+"\n",correct.replace("build/dunit_dwm.iso","build/private.iso"),
                        correct.replace("  build/"," build/")):
                pins.write_text(bad)
                with self.assertRaises(ValueError):
                    gate.release_pins(pins,root)

    def test_final_publish_requires_both_bound_positive_receipts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp).resolve()
            (root/"build").mkdir()
            source=gate.source_pin(gate.ROOT)
            pins=root/"build/release-image-pins.txt"
            paths={profile:root/gate.RELATIVE_ISOS[profile] for profile in gate.PROFILES}
            for p in paths.values():p.write_text(p.name)
            pins.write_text("".join(f"{gate.sha(p)}  {gate.RELATIVE_ISOS[profile]}\n" for profile,p in paths.items()))
            receipts={}
            for profile in gate.PROFILES:
                serial,plan=synthetic(profile)
                proof=gate.verify_serial(serial,profile,plan)
                data={"status":"qualified-public-source","profile":profile,
                      "release_iso_sha256":gate.sha(paths[profile]),**source,**proof}
                path=root/"build"/f"pbc-public-{profile}"/"proof.json"
                path.parent.mkdir();gate.write_json(path,data);receipts[profile]=(path,data)
            with patch.object(gate,"source_pin",return_value=source):
                gate.verify_release_receipts(pins,root)
                path,original=receipts["dwm"]
                for bad in ({"status":"not-qualified"},{"release_iso_sha256":"0"*64},
                            {"one_hop":False},{"session":{"desktop_continued":False}},
                            {"cli":[]}):
                    gate.write_json(path,{**original,**bad})
                    with self.assertRaises(ValueError):
                        gate.verify_release_receipts(pins,root)
                path.unlink()
                with self.assertRaises(ValueError):
                    gate.verify_release_receipts(pins,root)

    def test_both_strict_profile_oracles(self):
        for profile in gate.PROFILES:
            serial,plan=synthetic(profile)
            proof=gate.verify_serial(serial,profile,plan)
            self.assertEqual(proof["fetcher_pid"],22)
            self.assertEqual(proof["fetcher_exit"],0)
            self.assertTrue(proof["one_hop"])
            self.assertEqual([item["code"] for item in proof["cli"]],[1,0,0,1])
            if profile=="minimal":
                self.assertEqual(proof["session"]["netd_exit"],-9)
                self.assertTrue(proof["session"]["dma_retired"])
            else:
                self.assertTrue(proof["session"]["desktop_continued"])
                self.assertTrue(proof["session"]["netd_still_owned_by_init"])

    def test_independent_child_log_may_precede_parent_grant_log(self):
        for profile in gate.PROFILES:
            serial,plan=synthetic(profile)
            moved=serial.replace(gate.OUTBOUND+"\r\n","").replace(gate.GRANT,gate.OUTBOUND+"\r\n"+gate.GRANT)
            self.assertTrue(gate.verify_serial(moved,profile,plan)["one_hop"])
            # Actual parent grant/child spawn identities cannot be reordered.
            wrong=moved.replace(gate.GRANT+"\r\n","").replace(gate.SPAWN+"22",gate.SPAWN+"22\r\n"+gate.GRANT)
            self.reject(wrong,profile,plan)

    def test_missing_or_duplicate_fetcher_markers_rejected(self):
        for profile in gate.PROFILES:
            serial,plan=synthetic(profile)
            for marker in (gate.GRANT,gate.SPAWN,gate.REDIRECT,gate.FETCH,gate.RESULT,
                           "[PROCESS-RUN] exited pid=22 code=0","[WAIT] pid=22 kind=0 code=0"):
                self.reject(serial.replace(marker,""),profile,plan)
                self.reject(serial.replace(marker,marker+"\r\n"+marker),profile,plan)

    def test_worker_must_reap_before_result(self):
        serial,plan=synthetic("minimal")
        wait="[WAIT] pid=22 kind=0 code=0"
        self.reject(serial.replace(wait,"").replace(gate.RESULT,gate.RESULT+"\r\n"+wait),"minimal",plan)
        self.reject(serial.replace(wait,"[WAIT] pid=22 kind=0 code=1"),"minimal",plan)
        self.reject(serial.replace(wait,"[WAIT] pid=23 kind=0 code=0"),"minimal",plan)

    def test_typed_cli_sequence_exit_and_wait_not_inferred(self):
        serial,plan=synthetic("dwm")
        self.reject(serial.replace(submit(gate.CASES[1][0]),submit("pbc --fetch-source zlib"),1),"dwm",plan)
        self.reject(serial.replace("[WAIT] pid=12 kind=0 code=0","[WAIT] pid=12 kind=0 code=1"),"dwm",plan)
        self.reject(serial.replace("[SPAWN] ready pid=12","[SPAWN] ready pid=22"),"dwm",plan)
        self.reject(serial.replace(submit(gate.CASES[3][0]),submit("pbc -i dwm"),1),"dwm",plan)
        self.reject(serial.replace(gate.REPEAT,""),"dwm",plan)

    def test_profile_specific_session_contract(self):
        serial,plan=synthetic("minimal")
        for marker in (submit("exit"),gate.DMA_RETIRED,"[WAIT] pid=3 kind=0 code=0",
                       "[WAIT] pid=21 kind=0 code=-9",gate.INIT_EXIT,gate.CLEAN):
            self.reject(serial.replace(marker,""),"minimal",plan)
        serial,plan=synthetic("dwm")
        for marker in (gate.DWM_AFTER,submit("echo DUNIT_PBC_PUBLIC_DESKTOP_READY")):
            self.reject(serial.replace(marker,""),"dwm",plan)
        for unexpected in ("[WAIT] pid=21 kind=0 code=-9",gate.DMA_RETIRED,gate.INIT_EXIT,submit("exit")):
            self.reject(serial+unexpected,"dwm",plan)

    def test_generic_timeout_or_forbidden_mutation_does_not_pass(self):
        for profile in gate.PROFILES:
            serial,plan=synthetic(profile)
            for marker in ("[PBC-FETCH] refused","[PBC-MANAGED]","[PBC-LIVE]","[PANIC]",
                           "[INSTALL] transaction committed","[USER-FAULT]"):
                self.reject(serial+marker,profile,plan)
            self.reject(serial.replace(gate.DONE,"pbc: requested HTTPS source fetch timed out"),profile,plan)

    def test_retains_only_safe_named_diagnostics(self):
        with tempfile.TemporaryDirectory() as tmp:
            root=Path(tmp);raw=root/"raw";safe=root/"safe"
            raw.mkdir();safe.mkdir()
            (raw/"qemu-serial.full.log").write_bytes(b"native fixture no secrets")
            (raw/"result.json").write_text('{"ok": false}')
            (raw/"not-evidence.bin").write_bytes(b"no")
            self.assertTrue(gate.retain_diagnostics(raw,safe))
            # Native AHCI controller signatures are not redirect query data.
            self.assertFalse(gate.SENSITIVE.search(b"[AHCI] port0 sig=00000101"))
            self.assertTrue((safe/"qemu-serial.full.log").is_file())
            self.assertFalse((safe/"not-evidence.bin").exists())
            for i,token in enumerate((b"https://release-assets.githubusercontent.com/path?token=fixture",
                                      b"fixture?sig=example",b"fixture jwt%3dexample",
                                      rb"fixture\u0026signature\u003dexample")):
                out=root/f"withheld-{i}";out.mkdir()
                (raw/"qemu-serial.full.log").write_bytes(token)
                self.assertFalse(gate.retain_diagnostics(raw,out))
                self.assertEqual([p.name for p in out.iterdir()],["diagnostics.withheld"])
                self.assertNotIn(token,(out/"diagnostics.withheld").read_bytes())

    def test_public_gate_requires_hosted_runner_without_proxy(self):
        with tempfile.TemporaryDirectory() as tmp:
            allowed={"GITHUB_ACTIONS":"true","RUNNER_ENVIRONMENT":"github-hosted","RUNNER_TEMP":tmp}
            with patch.dict(os.environ,allowed,clear=True):
                self.assertEqual(gate.hosted_environment(),Path(tmp).resolve())
            for changed in ({"RUNNER_ENVIRONMENT":"self-hosted"},{"GITHUB_ACTIONS":"false"},{"HTTPS_PROXY":"fixture"}):
                with patch.dict(os.environ,{**allowed,**changed},clear=True):
                    with self.assertRaises(ValueError):
                        gate.hosted_environment()


if __name__=="__main__":
    unittest.main(verbosity=2)
