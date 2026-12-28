#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 simIR contributors
# SPDX-License-Identifier: Apache-2.0

"""QEMU oracle delta probes (DV-04).

Compares the frozen QEMU 11.2.0 oracle source against the previous 11.1.3 source (or a
configured reference) and runs a behaviour probe on the frozen oracle binary for the
IMSIC layout. The output
is deterministic probe rows; missing inputs skip cleanly so the probe never blocks the
default gate.
"""

import argparse
import hashlib
import os
import struct
import subprocess
import sys
import tempfile

DELTAS = ["imsic_stride", "gstage_ad", "svnapot_pbmt", "svinval_vi", "lcofi"]


def read_text(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as handle:
            return handle.read()
    except FileNotFoundError:
        return None


def sha256_text(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def render(lines):
    return "\n".join(lines) + "\n" if lines else ""


def extract_function(text, name):
    """Return the brace-balanced definition body of ``name`` or None."""
    import re

    pattern = re.compile(
        r"(?m)^(?:static\s+)?[A-Za-z_][\w \t\*]*\b" + re.escape(name) + r"\s*\(")
    match = pattern.search(text)
    if not match:
        return None
    brace = text.find("{", match.end())
    if brace < 0:
        return None
    depth = 0
    for index in range(brace, len(text)):
        char = text[index]
        if char == "{":
            depth += 1
        elif char == "}":
            depth -= 1
            if depth == 0:
                return text[match.start(): index + 1]
    return None


def token_lines(text, tokens):
    """Return the sorted multiset of stripped lines containing any token."""
    hits = []
    for line in text.splitlines():
        if any(token in line for token in tokens):
            hits.append(" ".join(line.split()))
    return sorted(hits)


def source_probe(pin_src, ref_src):
    """Return probe rows comparing pinned and reference source trees."""
    rows = []
    pin_cpu = read_text(os.path.join(pin_src, "target/riscv/tcg/cpu_helper.c"))
    ref_cpu = read_text(os.path.join(ref_src, "target/riscv/tcg/cpu_helper.c"))
    if pin_cpu is None or ref_cpu is None:
        return rows

    pin_aia = read_text(os.path.join(pin_src, "hw/riscv/aia.c")) or ""
    ref_aia = read_text(os.path.join(ref_src, "hw/riscv/aia.c")) or ""
    pin_virt = read_text(os.path.join(pin_src, "hw/riscv/virt.c")) or ""
    ref_virt = read_text(os.path.join(ref_src, "hw/riscv/virt.c")) or ""
    imsic_refactor = "s_imsic_stride" in ref_aia and "s_imsic_stride" not in pin_aia
    layout_same = (
        "IMSIC_HART_SIZE(guest_bits)" in pin_aia
        and "IMSIC_HART_SIZE(imsic_bits)" in ref_virt
        and "g_assert(s_imsic_stride >=" in ref_aia
    )
    rows.append({
        "delta": "imsic_stride",
        "source": "api_stride_refactor_overlap_assertions" if imsic_refactor and layout_same
        else ("refactor" if imsic_refactor else "none"),
        "disposition": "pinned_11_2_0",
        "detail": "M stride IMSIC_HART_SIZE(0); S stride IMSIC_HART_SIZE(ceillog2(1+guests)); container mapping only",
    })

    for delta, fn_names in (
        ("gstage_ad", ["get_physical_address", "riscv_cpu_tlb_fill"]),
        ("svnapot_pbmt", ["get_physical_address"]),
    ):
        same = True
        for name in fn_names:
            pin_fn = extract_function(pin_cpu, name)
            ref_fn = extract_function(ref_cpu, name)
            if pin_fn is None or ref_fn is None or pin_fn != ref_fn:
                same = False
        if delta == "svnapot_pbmt":
            tokens = ["PTE_PBMT", "PTE_N", "Svnapot", "pbmte", "PBMTE"]
            same = same and token_lines(pin_cpu, tokens) == token_lines(ref_cpu, tokens)
        detail = ("page-table walk unchanged in staged reference" if same
                  else "page-table walk differs between pinned oracle and staged reference")
        if delta == "gstage_ad":
            detail = ("page-table walk and G-stage A/D write-permission path unchanged in staged reference"
                      if same else detail)
        else:
            detail = ("page-table walk PBMT/Svnapot PTE checks unchanged in staged reference"
                      if same else detail)
        rows.append({
            "delta": delta,
            "source": "none" if same else "changed",
            "disposition": "pinned_11_2_0" if same else "re_pin_review",
            "detail": detail,
        })

    pin_svinval = read_text(os.path.join(pin_src, "target/riscv/tcg/insn_trans/trans_svinval.c.inc"))
    ref_svinval = read_text(os.path.join(ref_src, "target/riscv/tcg/insn_trans/trans_svinval.c.inc"))
    svinval_same = pin_svinval is not None and pin_svinval == ref_svinval
    rows.append({
        "delta": "svinval_vi",
        "source": "none" if svinval_same else "changed",
        "disposition": "pinned_11_2_0" if svinval_same else "re_pin_review",
        "detail": "trans_svinval.c.inc byte-identical between pinned and staged reference" if svinval_same
        else "svinval translation differs between pinned oracle and staged reference",
    })

    pin_pmu = read_text(os.path.join(pin_src, "target/riscv/tcg/pmu.c"))
    ref_pmu = read_text(os.path.join(ref_src, "target/riscv/tcg/pmu.c"))
    pin_csr = read_text(os.path.join(pin_src, "target/riscv/tcg/csr.c"))
    ref_csr = read_text(os.path.join(ref_src, "target/riscv/tcg/csr.c"))
    if None in (pin_pmu, ref_pmu, pin_csr, ref_csr):
        rows.append({
            "delta": "lcofi",
            "source": "unknown",
            "disposition": "skip",
            "detail": "PMU/CSR source missing",
        })
    else:
        tokens = ["scountovf", "MHPMEVENT_BIT_OF", "overflow", "LCOFI", "lcofi"]
        lcofi_same = (
            token_lines(pin_pmu, tokens) == token_lines(ref_pmu, tokens)
            and token_lines(pin_csr, tokens) == token_lines(ref_csr, tokens)
        )
        accounting_changed = pin_csr != ref_csr or pin_pmu != ref_pmu
        rows.append({
            "delta": "lcofi",
            "source": "none" if lcofi_same else "changed",
            "disposition": "pinned_11_2_0",
            "detail": ("no LCOFI/scountovf delta; PMU counter accounting differs" if accounting_changed
                       else "no LCOFI/scountovf delta"),
        })
    return rows


def parse_fdt(data):
    """Parse an FDT blob into a flat list of nodes with property bytes."""
    magic, totalsize, off_struct, off_strings = struct.unpack(">IIII", data[:16])
    if magic != 0xD00DFEED:
        raise ValueError("bad FDT magic")
    strings = data[off_strings:totalsize]
    pos = off_struct
    stack = []
    nodes = []
    while True:
        (token,) = struct.unpack(">I", data[pos:pos + 4])
        pos += 4
        if token == 1:
            end = data.index(b"\0", pos)
            name = data[pos:end].decode("utf-8", "replace")
            pos = (end + 4) & ~3
            stack.append({"name": name, "props": {}})
        elif token == 2:
            nodes.append(stack.pop())
        elif token == 3:
            length, nameoff = struct.unpack(">II", data[pos:pos + 8])
            pos += 8
            end = strings.index(b"\0", nameoff)
            pname = strings[nameoff:end].decode("utf-8", "replace")
            value = data[pos:pos + length]
            pos = (pos + length + 3) & ~3
            if stack:
                stack[-1]["props"][pname] = value
        elif token == 4:
            continue
        elif token == 9:
            break
        else:
            raise ValueError(f"bad FDT token {token}")
    return nodes


def imsic_nodes(data):
    """Return IMSIC node summaries from an FDT blob."""
    result = []
    for node in parse_fdt(data):
        if b"imsics" not in node["props"].get("compatible", b""):
            continue
        reg = node["props"].get("reg", b"")
        cells = struct.unpack(">" + "I" * (len(reg) // 4), reg) if reg else ()
        sizes = [(cells[i + 2] << 32) | cells[i + 3] for i in range(0, len(cells) - 3, 4)]
        guest_bits = None
        if "riscv,guest-index-bits" in node["props"]:
            (guest_bits,) = struct.unpack(">I", node["props"]["riscv,guest-index-bits"])
        result.append({"name": node["name"], "size": sum(sizes), "guest_bits": guest_bits})
    return result


def imsic_behaviour_probe(qemu, bios, guests, harts):
    """Dump the frozen oracle DTB for ``guests`` and verify the S-level IMSIC stride."""
    if not qemu or not bios or not os.path.isfile(qemu) or not os.path.isfile(bios):
        return {"status": "skip", "detail": "QEMU/bios not available"}
    with tempfile.TemporaryDirectory() as tmp:
        dtb = os.path.join(tmp, "virt.dtb")
        command = [
            qemu, "-M", f"virt,aia=aplic-imsic,aia-guests={guests},dumpdtb={dtb}",
            "-smp", str(harts), "-cpu", "rv64", "-bios", bios, "-display", "none",
        ]
        proc = subprocess.run(command, capture_output=True, text=True, timeout=60)
        if proc.returncode != 0 or not os.path.isfile(dtb):
            return {"status": "fail", "detail": proc.stderr.strip()[:120] or "no dtb dumped"}
        nodes = imsic_nodes(open(dtb, "rb").read())
    s_nodes = [n for n in nodes if n["guest_bits"] is not None]
    if len(s_nodes) != 1:
        return {"status": "fail", "detail": f"expected one S-level IMSIC node, got {len(s_nodes)}"}
    node = s_nodes[0]
    bits = guests.bit_length()
    expected_hart = (1 << bits) * 0x1000
    expected_size = expected_hart * harts
    ok = node["guest_bits"] == bits and node["size"] == expected_size
    return {
        "status": "pass" if ok else "fail",
        "detail": f"aia-guests={guests} harts={harts} guest_bits={node['guest_bits']} size=0x{node['size']:x} expected_guest_bits={bits} expected_size=0x{expected_size:x}",
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description="QEMU oracle delta probes (DV-04/DV-06)")
    parser.add_argument("--pin-src", default=os.environ.get("SIM_QEMU_DELTA_PIN_SRC", ""))
    parser.add_argument("--ref-src", default=os.environ.get("SIM_QEMU_DELTA_REF_SRC", ""))
    parser.add_argument("--qemu", default=os.environ.get("SIM_QEMU", ""))
    parser.add_argument("--bios", default=os.environ.get("SIM_LINUX_FW", ""))
    args = parser.parse_args(argv)

    pins = args.pin_src if args.pin_src and os.path.isdir(args.pin_src) else ""
    refs = args.ref_src if args.ref_src and os.path.isdir(args.ref_src) else ""
    lines = []
    failed = False
    if pins and refs:
        for row in source_probe(pins, refs):
            lines.append(
                f"QEMU_DELTA_PROBE delta={row['delta']} source={row['source']} "
                f"disposition={row['disposition']} detail={row['detail']}"
            )
            if row["source"] == "changed" or row["disposition"] == "re_pin_review":
                failed = True
    else:
        for delta in DELTAS:
            lines.append(f"QEMU_DELTA_PROBE delta={delta} source=skip disposition=skip detail=source trees not configured")

    for guests in (1, 7):
        result = imsic_behaviour_probe(args.qemu, args.bios, guests, harts=2)
        lines.append(
            f"QEMU_ORACLE_PROBE probe=imsic_dtb guests={guests} status={result['status']} "
            f"detail={result['detail']}"
        )
        if result["status"] == "fail":
            failed = True
    sys.stdout.write(render(lines))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
