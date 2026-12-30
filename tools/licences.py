"""Writes LICENCES.txt: the licences of everything that is built into Quoll.

    python tools/licences.py

Run it after changing a dependency. The installer puts the file next to Quoll.
"""

import json, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MIT = """Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE."""


def packages(manifest):
    """Everything in the program itself, without what only helps to build it."""
    command = ["cargo", "metadata", "--locked", "--format-version", "1", "--manifest-path", manifest,
               "--filter-platform", "x86_64-pc-windows-msvc"]
    data = json.loads(subprocess.run(command, capture_output=True, check=True).stdout)
    nodes = {node["id"]: node for node in data["resolve"]["nodes"]}
    known = {package["id"]: package for package in data["packages"]}
    found, waiting = {}, [data["resolve"]["root"]]
    while waiting:
        name = waiting.pop()
        if name in found:
            continue
        found[name] = known[name]
        for used in nodes[name]["deps"]:
            if any(kind["kind"] is None for kind in used["dep_kinds"]):
                waiting.append(used["pkg"])
    return [package for package in found.values() if package["source"]]


def texts(package):
    folder = os.path.dirname(package["manifest_path"])
    names = [n for n in os.listdir(folder) if re.match(r"(un)?licen[cs]e|copying|notice", n, re.I)]
    paths = [os.path.join(folder, name) for name in sorted(names)]
    for path in filter(os.path.isfile, paths):
        with open(path, encoding="utf-8", errors="replace") as file:
            yield "\n".join(line.rstrip() for line in file.read().strip().splitlines())


found = {}
for manifest in ("Cargo.toml", os.path.join("installer", "Cargo.toml")):
    for package in packages(os.path.join(ROOT, manifest)):
        found[package["name"], package["version"]] = package

apache = next(text for p in found.values() for text in texts(p) if text.lstrip().startswith("Apache License"))
used_by = {}
lines = []
for (name, version), package in sorted(found.items()):
    lines.append(f"{name} {version} ({package['license']})\n    {package['repository'] or 'https://crates.io/crates/' + name}")
    own = list(texts(package))
    if not own:   # some packages name their licence without adding its text
        if package["license"] == "MIT":
            own = [f"Copyright (c) {', '.join(package['authors']) or 'the authors of ' + name}\n\n{MIT}"]
        elif package["license"] == "Apache-2.0":
            own = [apache]
        else:
            sys.exit(f"{name} has no licence text, so look it up")
    for text in own:
        used_by.setdefault(text, []).append(f"{name} {version}")

with open(os.path.join(ROOT, "tools", "webview2-licence.txt"), encoding="utf-8") as file:
    used_by[file.read().strip()] = ["Microsoft WebView2 loader"]

version = next(v for n, v in found if n == "adblock")
rule = "=" * 78
with open(os.path.join(ROOT, "LICENCES.txt"), "w", encoding="utf-8", newline="\n") as file:
    file.write(f"""Quoll is built with the work of many other people. Thank you.

The ad blocking uses adblock {version} by Brave, under the Mozilla Public License 2.0.
Quoll does not change it. Its source code is at
https://crates.io/crates/adblock/{version} and https://github.com/brave/adblock-rust

SQLite, which keeps the bookmarks and history, is in the public domain.
Web pages are shown by Microsoft Edge WebView2, which is part of Windows and has
its own terms.

Everything below is built into Quoll or its installer.

""")
    file.write("\n".join(lines))
    for text, names in used_by.items():
        file.write(f"\n\n{rule}\n{', '.join(names)}\n{rule}\n\n{text}")
    file.write("\n")
print(f"{len(found)} packages, {len(used_by)} texts")
