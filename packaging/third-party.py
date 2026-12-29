#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
# Copyright (C) 2026 MDO and Claude. See the LICENSE and NOTICE files.
"""Writes THIRD-PARTY-LICENSES.txt: the licence texts of every library built into the program.

Run from the repository root after the dependencies change:  python3 packaging/third-party.py
It reads `cargo metadata --locked`, so it lists exactly what Cargo.lock says (every platform),
and takes each licence file from the library's own sources. Libraries that ship no licence file
are listed at the end by name, with the licence they declare, so that nothing is silently left out.
"""
import hashlib, json, os, subprocess, sys

meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--format-version", "1"], text=True))
pkgs = {p["id"]: p for p in meta["packages"]}
members = set(meta["workspace_members"])
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

# Everything reachable from the program through normal or build dependencies (not dev-only).
seen, todo = set(), list(members)
while todo:
    i = todo.pop()
    if i in seen:
        continue
    seen.add(i)
    for d in nodes[i]["deps"]:
        if any(k["kind"] in (None, "build") for k in d["dep_kinds"]):
            todo.append(d["pkg"])

groups, missing = {}, []
for i in sorted(seen - members, key=lambda i: (pkgs[i]["name"], pkgs[i]["version"])):
    p = pkgs[i]
    root = os.path.dirname(p["manifest_path"])
    texts = []
    for f in sorted(os.listdir(root)):
        up = f.upper()
        if up.startswith(("LICENSE", "LICENCE", "COPYING", "UNLICENSE", "NOTICE")) and os.path.isfile(os.path.join(root, f)):
            with open(os.path.join(root, f), encoding="utf-8", errors="replace") as fh:
                t = fh.read().strip()
            if t:
                texts.append(t)
    if not texts:
        missing.append(f'{p["name"]} {p["version"]} ({p.get("license") or "no licence declared"})')
        continue
    for t in texts:
        h = hashlib.sha256(t.encode()).hexdigest()
        g = groups.setdefault(h, {"text": t, "crates": []})
        label = f'{p["name"]} {p["version"]}'
        if label not in g["crates"]:
            g["crates"].append(label)

out = ["Third-party software in EMAYL",
       "=" * 28, "",
       "EMAYL itself is licensed under the GNU General Public License, version 3 (see LICENSE).",
       "It is built with some of the libraries below (which ones depends on the system). Each keeps its own licence, reproduced here.",
       "The list is made by packaging/third-party.py from Cargo.lock.", ""]
for g in sorted(groups.values(), key=lambda g: g["crates"][0].lower()):
    out += ["-" * 78, "Used by: " + ", ".join(g["crates"]), "-" * 78, "", g["text"], ""]
if missing:
    out += ["-" * 78, "Libraries without a licence file of their own (licence as they declare it):", "-" * 78, ""]
    out += ["  " + m for m in missing] + [""]
with open("THIRD-PARTY-LICENSES.txt", "w", encoding="utf-8", newline="\n") as fh:
    fh.write("\n".join(out))
print(f"{len(seen - members)} libraries, {len(groups)} distinct licence texts, {len(missing)} without a file", file=sys.stderr)
