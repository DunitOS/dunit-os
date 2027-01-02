#!/usr/bin/env python3
"""Image composition policy shared by the build, initrd packer and installer.

The full profile is the existing developer/test payload. Release compositions
are declared in images/<name>/profile.json and never depend on leftover files.
"""
from __future__ import annotations
import argparse
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
PROFILES = ("full", "minimal", "dwm")


def load_profile(name: str = "full", architecture: str = "x86_64", *,
                 pbc_github_source_fetch_v1: bool = False) -> dict:
    if pbc_github_source_fetch_v1 and (name not in ("minimal", "dwm") or architecture != "x86_64"):
        raise ValueError("PBC GitHub source fetch requires x86_64 Minimal/DWM release profile")
    if name not in PROFILES:
        raise ValueError(f"unknown image profile: {name}")
    if architecture not in ("x86_64", "aarch64") or (architecture == "aarch64" and name != "minimal"):
        raise ValueError(f"unsupported image profile architecture: {name}/{architecture}")
    if name == "full":
        return {"name": name, "boot_config": "limine.conf", "apps": None, "assets": ["**/*"],
                "desktop": True, "toolchain": True, "services": None,
                "boot_services": ["netd.toml"], "libexec": ["netd", "netd_fixture", "browser_netd", "net_socket_test", "net_socket_posix", "net_dns_test", "net_dns_posix", "net_listen_test", "net_listen_posix", "net_reno_test", "net_http_test", "net_https_test", "net_ipv6_test", "net_ipv6_posix", "net_acceptance_test"]}
    data = json.loads((ROOT / "images" / name / "profile.json").read_text())
    if data.get("name") != name:
        raise ValueError(f"profile name mismatch: {name}")
    basenames = ("apps", "services", "c_apps", "libexec", "boot_services")
    for key in (*basenames, "assets"):
        if key in ("c_apps", "libexec", "boot_services") and key not in data:
            continue
        values = data[key]
        if not isinstance(values, list) or len(set(values)) != len(values):
            raise ValueError(f"invalid profile list: {name}.{key}")
        for value in values:
            if not isinstance(value, str) or not value or value.startswith("/") or ".." in value.split("/"):
                raise ValueError(f"invalid profile path: {name}.{key}")
            if key in basenames and not all(c.isascii() and (c.isalnum() or c in "_-.") for c in value):
                raise ValueError(f"profile entry must be a safe basename: {value}")
    if set(data["apps"] + data.get("c_apps", [])) & set(data.get("libexec", [])):
        raise ValueError(f"boot executable is also declared as a public app: {name}")
    for key in ("desktop", "toolchain"):
        if type(data[key]) is not bool:
            raise ValueError(f"invalid profile flag: {name}.{key}")
    boot = data["boot_config"]
    if not isinstance(boot, str) or not boot.endswith(".conf") or not all(c.isascii() and (c.isalnum() or c in "_-.") for c in boot):
        raise ValueError(f"invalid boot config: {name}")
    size = data["installer_esp_mib"]
    if type(size) is not int or not 64 <= size <= 128:
        raise ValueError(f"invalid installer FAT32 size: {name}")
    if architecture == "aarch64":
        # The ARM bootstrap remains the independently qualified ordinary-EL0
        # utility set; it has no x86 physical console/network supervisor.
        # Do not place unqualified boot roles in its archive or execute them
        # as bootstrap command witnesses.
        data["apps"] = [app for app in data["apps"] if app != "init"]
        data.pop("libexec", None)
        data.pop("boot_services", None)
        data["boot_config"] = "limine_minimal.conf"
    if pbc_github_source_fetch_v1:
        # Ordinary app and service manifests are unchanged; the immutable
        # source route/policy/trust data is not a generic service catalog.
        data["pbc_github_source_fetch_v1"] = True
        data["libexec"] = [*data.get("libexec", []), "pbc_fetcher"]
    return data


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("profile", choices=PROFILES)
    parser.add_argument("--field", choices=("apps", "programs", "toolchain", "desktop", "boot_config"))
    parser.add_argument("--architecture", choices=("x86_64", "aarch64"), default="x86_64")
    parser.add_argument("--pbc-github-source-fetch-v1", action="store_true")
    args = parser.parse_args()
    profile = load_profile(args.profile, args.architecture,
                           pbc_github_source_fetch_v1=args.pbc_github_source_fetch_v1)
    if args.field == "programs":
        value = profile["apps"] + profile.get("libexec", []) if profile["apps"] is not None else None
    else:
        value = profile.get(args.field) if args.field else profile
    if isinstance(value, list):
        print(" ".join(value))
    elif isinstance(value, bool):
        print(str(value).lower())
    else:
        print(json.dumps(value) if not isinstance(value, str) else value)


if __name__ == "__main__":
    main()
