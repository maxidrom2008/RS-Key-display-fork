#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Verify the RP2350 family blocks required by the Waveshare AMOLED V2 UF2.

The ABSOLUTE metadata block and ARM-S payload are separate UF2 block groups.
"""

from __future__ import annotations

import struct
import sys
from pathlib import Path

UF2_BLOCK_SIZE = 512
MAGIC_START0 = 0x0A324655
MAGIC_START1 = 0x9E5D5157
MAGIC_END = 0x0AB16F30
FLAG_FAMILY_ID_PRESENT = 0x00002000
FLAG_EXTENSION_TAGS = 0x00008000
RP2350_ABSOLUTE_FAMILY = 0xE48BFF57
RP2350_ARM_S_FAMILY = 0xE48BFF59


def fail(message: str) -> int:
    print(f"UF2 validation failed: {message}", file=sys.stderr)
    return 1


def main() -> int:
    if len(sys.argv) != 2:
        return fail(f"usage: {Path(sys.argv[0]).name} <firmware.uf2>")

    path = Path(sys.argv[1])
    try:
        data = path.read_bytes()
    except OSError as error:
        return fail(f"cannot read {path}: {error}")

    if not data or len(data) % UF2_BLOCK_SIZE:
        return fail("file size is not a non-zero multiple of 512 bytes")

    total_blocks = len(data) // UF2_BLOCK_SIZE
    families: dict[int, list[tuple[int, int, int, int]]] = {}

    for offset in range(0, len(data), UF2_BLOCK_SIZE):
        block = data[offset : offset + UF2_BLOCK_SIZE]
        (
            magic0,
            magic1,
            flags,
            target_addr,
            payload_size,
            block_no,
            num_blocks,
            family_id,
        ) = struct.unpack_from("<8I", block)
        magic_end = struct.unpack_from("<I", block, 508)[0]

        if magic0 != MAGIC_START0 or magic1 != MAGIC_START1 or magic_end != MAGIC_END:
            return fail(f"invalid UF2 block magic at byte offset {offset}")
        if payload_size > 476:
            return fail(f"invalid payload size {payload_size} at byte offset {offset}")

        if flags & FLAG_FAMILY_ID_PRESENT:
            families.setdefault(family_id, []).append(
                (block_no, num_blocks, flags, target_addr)
            )

    absolute = families.get(RP2350_ABSOLUTE_FAMILY, [])
    arm_s = families.get(RP2350_ARM_S_FAMILY, [])

    if not absolute:
        return fail(f"missing RP2350 ABSOLUTE family ID 0x{RP2350_ABSOLUTE_FAMILY:08X}")
    if not any(flags & FLAG_EXTENSION_TAGS for _, _, flags, _ in absolute):
        return fail("RP2350 ABSOLUTE block is missing the UF2 extension-tags flag")
    if not arm_s:
        return fail(f"missing RP2350 ARM-S family ID 0x{RP2350_ARM_S_FAMILY:08X}")

    declared_counts = {num_blocks for _, num_blocks, _, _ in arm_s}
    if len(declared_counts) != 1:
        return fail("inconsistent numBlocks fields in RP2350 ARM-S payload")
    declared_count = next(iter(declared_counts))
    arm_s_numbers = {block_no for block_no, _, _, _ in arm_s}
    if len(arm_s) != declared_count or arm_s_numbers != set(range(declared_count)):
        return fail(
            f"RP2350 ARM-S block numbering/count mismatch: found {len(arm_s)}, "
            f"headers declare {declared_count}"
        )

    print(
        f"UF2 OK: {total_blocks} total blocks; {len(absolute)} RP2350 ABSOLUTE "
        f"metadata block(s); {len(arm_s)} RP2350 ARM-S payload blocks"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
