#!/usr/bin/env python3
"""Write a release's latest.json: the feed wrat's updater reads.

    scripts/make-feed.py --repo wrat --version 0.3.0 --notes notes.md \
        --asset macos-aarch64=dist/wrat-aarch64-apple-darwin.tar.gz \
        --asset linux-x86_64=dist/wrat-x86_64-unknown-linux-gnu.tar.gz \
        [--minimum-os macos=12.0] [--base https://github.com] > dist/latest.json

Each asset's address is <base>/<owner>/<repo>/releases/download/v<version>/<file
name>, which is where `gh release upload` puts it. Several platforms may
share one file (a universal Mac app). The format is read by
wrat-core's src/update.rs; keep the two in step.
"""

import argparse
import hashlib
import json
import os
import re
import sys
from datetime import datetime, timezone

OWNER = "egesecgin"


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", required=True, choices=["wrat", "wrat-app"])
    ap.add_argument("--version", required=True)
    ap.add_argument("--notes", help="a file with the release notes (Markdown is fine)")
    ap.add_argument("--asset", action="append", default=[], help="platform=path")
    ap.add_argument("--minimum-os", action="append", default=[], help="os=version")
    ap.add_argument("--base", default="https://github.com")
    args = ap.parse_args()

    if not re.fullmatch(r"\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?", args.version):
        sys.exit(f"not a version: {args.version}")
    tag = f"v{args.version}"
    base = args.base.rstrip("/")
    platforms = {}
    for spec in args.asset:
        key, _, path = spec.partition("=")
        if not re.fullmatch(r"(macos|linux|windows)-(aarch64|x86_64)", key) or not path:
            sys.exit(f"--asset is platform=path, platform like macos-aarch64: {spec}")
        name = os.path.basename(path)
        if not re.fullmatch(r"[A-Za-z0-9._+-]+", name):
            sys.exit(f"file names are plain: {name}")
        platforms[key] = {
            "url": f"{base}/{OWNER}/{args.repo}/releases/download/{tag}/{name}",
            "sha256": sha256(path),
            "size": os.path.getsize(path),
        }
    if not platforms:
        sys.exit("no --asset given")
    minimum_os = {}
    for spec in args.minimum_os:
        key, _, version = spec.partition("=")
        minimum_os[key] = version
    notes = ""
    if args.notes:
        with open(args.notes, encoding="utf-8") as f:
            notes = f.read().strip()
    feed = {
        "version": args.version,
        "notes": notes,
        "date": datetime.now(timezone.utc).strftime("%Y-%m-%d"),
        "page": f"https://github.com/{OWNER}/{args.repo}/releases/tag/{tag}",
        "minimum_os": minimum_os,
        "platforms": platforms,
    }
    json.dump(feed, sys.stdout, indent=2)
    sys.stdout.write("\n")


if __name__ == "__main__":
    main()
