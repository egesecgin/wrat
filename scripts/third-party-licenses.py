#!/usr/bin/env python3
"""Print the open-source licences of everything built into wrat.

    scripts/third-party-licenses.py [--target aarch64-apple-darwin] > THIRD-PARTY-LICENSES.txt

Reads `cargo metadata` for the dependency graph of the platform being
built, then each crate's declared licence and the licence files it ships
(LICENSE*, COPYING*, NOTICE*), so the text that MIT, BSD and Apache-2.0 ask
to be passed on is passed on. Works offline once the dependencies are
fetched; needs nothing but Python and cargo.
"""

import argparse
import json
import os
import subprocess
import sys

NAMES = ("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")
# Fonts and other assets compiled into a crate carry their own licence next
# to them (Rune's embedded Inter and IBM Plex Mono are under the OFL).
ASSET_DIRS = ("assets", "fonts")


def licence_files(root):
    return sorted(f for f in os.listdir(root) if f.upper().startswith(NAMES) and os.path.isfile(os.path.join(root, f)))


def crate_licences(p):
    """The licence files that belong to a package, as (label, path) pairs."""
    root = os.path.dirname(p["manifest_path"])
    found = [(f, os.path.join(root, f)) for f in licence_files(root)]
    if p.get("license_file"):
        lf = os.path.normpath(os.path.join(root, p["license_file"]))
        if os.path.isfile(lf) and lf not in [path for _, path in found]:
            found.append((os.path.relpath(lf, root), lf))
    # A crate inside a git or path workspace often ships no licence file of
    # its own: the one at the top of its repository covers it.
    if not found and not (p.get("source") or "").startswith("registry+"):
        up = root
        for _ in range(3):
            up = os.path.dirname(up)
            files = licence_files(up)
            if files:
                found = [(f, os.path.join(up, f)) for f in files]
                break
            if os.path.exists(os.path.join(up, ".git")):
                break
    # A -sys crate builds the C or C++ library it bundles (whisper.cpp, for
    # one); that library's licence sits in its own folder.
    if p["name"].endswith("-sys"):
        for d in sorted(os.listdir(root)):
            sub = os.path.join(root, d)
            if os.path.isdir(sub) and d not in ASSET_DIRS:
                found += [(f"{d}/{f}", os.path.join(sub, f)) for f in licence_files(sub)]
    for d in ASSET_DIRS:
        sub = os.path.join(root, d)
        if os.path.isdir(sub):
            for f in sorted(os.listdir(sub)):
                if "LICEN" in f.upper() or f.upper().startswith("OFL"):
                    found.append((f"{d}/{f}", os.path.join(sub, f)))
    return found


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--target", help="the platform to list dependencies for (default: this one)")
    ap.add_argument("--manifest-path", default="Cargo.toml")
    args = ap.parse_args()

    cmd = ["cargo", "metadata", "--format-version", "1", "--manifest-path", args.manifest_path]
    if args.target:
        cmd += ["--filter-platform", args.target]
    meta = json.loads(subprocess.run(cmd, check=True, capture_output=True).stdout)

    members = set(meta["workspace_members"])
    packages = {p["id"]: p for p in meta["packages"]}
    # Only what is actually compiled in: walk the resolved graph from the
    # workspace, skipping dev- and build-only edges.
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    seen, todo = set(), list(members)
    while todo:
        pid = todo.pop()
        if pid in seen:
            continue
        seen.add(pid)
        for dep in nodes.get(pid, {}).get("deps", []):
            kinds = [k.get("kind") for k in dep.get("dep_kinds", [])]
            if any(k is None for k in kinds) or not kinds:
                todo.append(dep["pkg"])

    out = sys.stdout
    out.write("Open-source software in wrat\n")
    out.write("============================\n\n")
    out.write("wrat is built on the libraries below. Each is listed with its licence\n")
    out.write("and the licence texts it ships.\n\n")
    for pid in sorted(seen - members, key=lambda i: (packages[i]["name"], packages[i]["version"])):
        p = packages[pid]
        out.write("-" * 72 + "\n")
        out.write(f"{p['name']} {p['version']}\n")
        out.write(f"Licence: {p.get('license') or 'see below'}\n")
        if p.get("repository"):
            out.write(f"Source: {p['repository']}\n")
        for label, path in crate_licences(p):
            with open(path, encoding="utf-8", errors="replace") as fh:
                out.write(f"\n--- {label} ---\n\n{fh.read().strip()}\n")
        out.write("\n")


if __name__ == "__main__":
    main()
