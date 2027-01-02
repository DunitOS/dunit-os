#!/usr/bin/env python3
"""Actual PBC command using a private two-origin TLS Release asset fixture."""
import argparse
from pathlib import Path
from pbc_github_fixture import generate, MODES
from test_pbc_release_acquisition import iso,boot

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("stock","fetcher","source","workdir"):
        p.add_argument("--"+name,type=Path,required=True)
    p.add_argument("--reviewed-bundle",type=Path)
    p.add_argument("--bundle-worker",type=Path)
    p.add_argument("--modes",nargs="+",choices=MODES,default=[m for m in MODES if m!="github-bundle"])
    a=p.parse_args();work=a.workdir.resolve();work.mkdir(parents=True,exist_ok=False)
    if "github-bundle" in a.modes and not (a.reviewed_bundle and a.bundle_worker):
        p.error("bundle witness requires both exact reviewed capsule and private full worker")
    if any(m!="github-bundle" for m in a.modes):
        fixture=work/"source-fixture";generate(a.source,fixture)
        media=work/"private-source-test.iso";iso(a.stock.resolve(),a.fetcher.resolve(),fixture,media)
        for mode in a.modes:
            if mode!="github-bundle":boot(media,work/mode,fixture,mode)
    if "github-bundle" in a.modes:
        fixture=work/"bundle-fixture";generate(a.reviewed_bundle,fixture,bundle=True)
        media=work/"private-bundle-test.iso"
        iso(a.stock.resolve(),a.fetcher.resolve(),fixture,media,bundle_worker=a.bundle_worker.resolve())
        boot(media,work/"github-bundle",fixture,"github-bundle")
