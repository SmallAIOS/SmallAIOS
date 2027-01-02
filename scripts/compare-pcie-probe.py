#!/usr/bin/env python3
# Copyright 2026 SmallAIOS Contributors
# SPDX-License-Identifier: Apache-2.0
"""Compare what the PCIe probe printed with what QEMU's monitor says.

Used by test-orin-pcie-probe.sh.

  compare-pcie-probe.py ask <monitor socket> <file>      write the monitor's answers
  compare-pcie-probe.py compare <that file> <serial log> compare them

The monitor's `info pci` gives IDs, buses and regions. It does not list
capabilities, so those come from configuration space as the monitor dumps it
(`xp`), decoded here and not by the kernel's code.
"""
import re
import socket
import sys

ECAM = 0x40_1000_0000
PLACES = {"port": 1 << 15, "chip": 1 << 20}


def ask(path, out):
    with socket.socket(socket.AF_UNIX) as monitor, open(out, "w") as file:
        monitor.settimeout(10)
        monitor.connect(path)

        def answer(command=None):
            if command:
                monitor.sendall(command.encode() + b"\n")
            text = b""
            while not text.endswith(b"(qemu) "):
                part = monitor.recv(65536)
                if not part:
                    raise EOFError
                text += part
            return text.decode(errors="replace").replace("\r", "")

        answer()
        file.write(answer("info pci"))
        for name, place in PLACES.items():
            file.write(f"\n== {name}\n" + answer(f"xp /1024wx {ECAM + place:#x}"))


def space(text, name):
    """Configuration space as 1024 words."""
    dump = text.split(f"== {name}\n")[1].split("\n== ")[0]
    words = []
    for line in re.findall(r"^[0-9a-f]{16}:(.*)$", dump, re.M):
        words += [int(word, 16) for word in line.split()]
    assert len(words) == 1024, len(words)
    return words


def capabilities(words):
    if not words[1] >> 20 & 1:
        return []
    found, at = [], words[13] & 0xFC
    while at:
        found.append((words[at // 4] & 0xFF, at))
        assert len(found) < 64, "it loops"
        at = words[at // 4] >> 8 & 0xFC
    return found


def extended(words):
    found, at = [], 0x100
    # All ones: the device has only the first 256 bytes.
    while at and words[at // 4] not in (0, 0xFFFFFFFF):
        found.append((words[at // 4] & 0xFFFF, at))
        assert len(found) < 1024, "it loops"
        at = words[at // 4] >> 20
    return found


def devices(text):
    """From `info pci`: bus, IDs and regions of each device."""
    for part in re.split(r"^  (?=Bus)", text.split("\n== ")[0], flags=re.M)[1:]:
        bus, slot = re.match(r"Bus +(\d+), device +(\d+)", part).groups()
        ids = re.search(r"PCI device ([0-9a-f]{4}:[0-9a-f]{4})", part).group(1).upper()
        regions = {}
        for index, kind, address in re.findall(
            r"BAR(\d): (.*?) at (0x[0-9a-f]+)", part
        ):
            # All ones: the region has no address.
            if int(address, 16) not in (0xFFFFFFFF, 0xFFFFFFFFFFFFFFFF, 0):
                regions[int(index)] = int(address, 16)
        yield (int(bus), int(slot)), ids, regions


def printed(log, name):
    """The blocks the probe printed for the port or the chip, one per read."""
    blocks = []
    for line in log.splitlines():
        if match := re.match(rf"\[pcie\] {name}: IDs (\S+) ", line):
            blocks.append({"ids": match[1], "regions": {}, "open": True})
        elif not blocks:
            continue
        elif match := re.match(r"\[pcie\]   region (\d): \S+ @ (0x\w+)", line):
            if blocks[-1]["open"]:
                blocks[-1]["regions"][int(match[1])] = int(match[2], 16)
        elif match := re.match(rf"\[pcie\] {name}: (ext\w* )?capabilities:(.*)", line):
            blocks[-1]["open"] = False
            blocks[-1]["extended" if match[1] else "capabilities"] = [
                tuple(int(part, 16) for part in entry.split("@"))
                for entry in match[2].split()
            ]
    return blocks


def compare(monitor, serial):
    text = open(monitor).read()
    log = open(serial, errors="replace").read()
    known = {place: (ids, regions) for place, ids, regions in devices(text)}
    bad = 0
    for name, place in (("port", (0, 1)), ("chip", (1, 0))):
        ids, regions = known[place]
        words = space(text, name)
        blocks = printed(log, name)
        listed = re.search(
            rf"^\[pcie\] UEFI lists 0:{place[0]}:{place[1]}\.0 IDs (\S+)", log, re.M
        )
        for what, ours, theirs in [
            ("how often", len(blocks), 2),
            ("IDs from UEFI", listed and listed[1], ids),
        ] + [
            check
            for block in blocks
            for check in [
                ("IDs", block["ids"], ids),
                ("regions", block["regions"], regions),
                ("capabilities", block["capabilities"], capabilities(words)),
                ("extended capabilities", block["extended"], extended(words)),
            ]
        ]:
            if ours != theirs:
                bad += 1
                print(f"DIFFERS {name} {what}: probe {ours}, monitor {theirs}")
        print(
            f"compared {name} {ids}: {len(regions)} region(s), "
            f"{len(capabilities(words))} + {len(extended(words))} capabilities"
        )
    return bad


if __name__ == "__main__":
    action, source, target = sys.argv[1:]
    if action == "ask":
        ask(source, target)
    else:
        sys.exit(compare(source, target) != 0)
