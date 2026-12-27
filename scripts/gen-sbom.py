#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""Generate a CycloneDX 1.5 SBOM for simIR from Cargo.lock.

Every package in Cargo.lock is a simIR workspace crate, so the SBOM is derived from the
lock file alone: no toolchain and no network access are needed. Output is deterministic.
"""

import argparse
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LOCK = ROOT / "src" / "rust" / "Cargo.lock"
WORKSPACE_TOML = ROOT / "src" / "rust" / "Cargo.toml"
REPOSITORY = "https://github.com/kingkongtree/simIR"

PACKAGE_RE = re.compile(r'^name = "([^"]+)"\nversion = "([^"]+)"', re.M)


def workspace_version() -> str:
    in_package = False
    for line in WORKSPACE_TOML.read_text(encoding="utf-8").splitlines():
        if line.startswith("["):
            in_package = line.strip() == "[workspace.package]"
            continue
        if in_package:
            m = re.match(r'^version\s*=\s*"([^"]+)"', line)
            if m:
                return m.group(1)
    raise SystemExit("workspace version not found in Cargo.toml")


def build(version: str) -> dict:
    packages = sorted(set(PACKAGE_RE.findall(LOCK.read_text(encoding="utf-8"))))
    if not packages:
        raise SystemExit("no packages parsed from Cargo.lock")
    components = []
    for name, pkg_version in packages:
        purl = f"pkg:cargo/{name}@{pkg_version}"
        components.append({
            "type": "library",
            "bom-ref": purl,
            "name": name,
            "version": pkg_version,
            "licenses": [{"license": {"id": "Apache-2.0"}}],
            "purl": purl,
        })
    product_ref = f"pkg:generic/simIR@{version}"
    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "tools": {
                "components": [{
                    "type": "application",
                    "name": "simir-gen-sbom",
                    "version": version,
                }]
            },
            "component": {
                "type": "application",
                "bom-ref": product_ref,
                "name": "simIR",
                "version": version,
                "licenses": [{"license": {"id": "Apache-2.0"}}],
                "purl": product_ref,
                "externalReferences": [{"type": "website", "url": REPOSITORY}],
            },
        },
        "components": components,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate a CycloneDX SBOM from Cargo.lock.")
    parser.add_argument("output", nargs="?", default="-", help="output file (default: stdout)")
    parser.add_argument("--version", default=None, help="simIR version (default: workspace version)")
    args = parser.parse_args()
    version = args.version or workspace_version()
    text = json.dumps(build(version), indent=2) + "\n"
    if args.output == "-":
        sys.stdout.write(text)
    else:
        Path(args.output).write_text(text, encoding="utf-8")
    return 0


if __name__ == "__main__":
    sys.exit(main())
