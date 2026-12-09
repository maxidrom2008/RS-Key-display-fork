#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Verify the RP2350 family blocks required by the Waveshare AMOLED V2 UF2."""

from __future__ import annotations

import struct
import sys
from pathlib import Path

UF2_BLOCK_SIZE = 512
MAGIC_START0 = 0x0A324655
MAGIC_START1 = 0x9E5D5157
MAGIC_END = 0x0AB16F30
FLAG_FAMILY_ID_PRESENT = 0x00002000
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

    block_count = len(data) // UF2_BLOCK_SIZE
    families: set[int] = set()
    block_numbers: set[int] = set()
    declared_count: int | None = None

    for offset in range(0, len(data), UF2_BLOCK_SIZE):
        block = data[offset : offset + UF2_BLOCK_SIZE]
        (
            magic0,
            magic1,
            flags,
            _target_addr,
            payload_size,
            block_no,
            num_blocks,
            family_id,
        ) = struct.unpack_from("<8I", block)
        magic_end = struct.unpack_from("<I", block, 508)[0]

        if magic0 != MAGIC_START0 or magic1 != MAGIC_START1 or magic_end != MAGIC_END:
            return fail(f"invalid UF2 block magic at byte offset {offset}")
        if payload_size > 476:
            return fail(f"invalid payload size {payload_size} in block {block_no}")
        if declared_count is None:
            declared_count = num_blocks
        elif num_blocks != declared_count:
            return fail("inconsistent numBlocks fields")
        if block_no in block_numbers:
            return fail(f"duplicate block number {block_no}")
        block_numbers.add(block_no)

        if flags & FLAG_FAMILY_ID_PRESENT:
            families.add(family_id)

    if declared_count != block_count or block_numbers != set(range(block_count)):
        return fail(
            f"block numbering/count mismatch: file has {block_count}, "
            f"header declares {declared_count}"
        )

    required = {RP2350_ABSOLUTE_FAMILY, RP2350_ARM_S_FAMILY}
    missing = required - families
    if missing:
        formatted = ", ".join(f"0x{family:08X}" for family in sorted(missing))
        return fail(f"missing RP2350 family ID(s): {formatted}")

    print(
        f"UF2 OK: {block_count} blocks; RP2350 ABSOLUTE "
        f"0x{RP2350_ABSOLUTE_FAMILY:08X} and ARM-S "
        f"0x{RP2350_ARM_S_FAMILY:08X} family IDs present"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
