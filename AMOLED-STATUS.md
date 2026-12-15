# Waveshare RP2350 AMOLED support — project status

Last updated: 2026-12-13 (UTC)
Canonical working branch: `work/waveshare-amoled-18`
Integration target: `test`
Pull request: https://github.com/maxidrom2008/RS-Key-display-fork/pull/7
Implementation head before this handoff-document commit: `8b20a2c42b2f18f5229ff3470abca0bd09986c06`

This file is the hand-off record for future work/chat sessions. Update the checkboxes and the "Latest validation" section whenever the state changes. Do not treat an unverified build or artifact as a working firmware.

## Goal

Deliver a newly built, verified UF2 for the user's Waveshare RP2350-Touch-AMOLED-1.8 V2, using GitHub Actions runners and the repository's documented Nix build/check procedures. The user has already tested an earlier UF2 and reported that the board did not react / the firmware was not accepted.

## Repository and safety boundaries

- [ ] Final firmware successfully flashes and boots on the user's actual board.
- Work only on `work/waveshare-amoled-18` and PR #7 targeting `test`.
- Never modify or push to `main` for this task.
- Do not flash the user's hardware, sign firmware, or touch OTP.
- Do not merge the PR unless the user explicitly asks.
- Follow `AGENTS.md`, `CONTRIBUTING.md`, and `docs/architecture.md`; run repository commands inside `nix develop`, not bare Cargo.
- Keep changes surgical and update this status file as work progresses.

## Completed

- [x] Confirmed fork `test` was aligned with upstream `main` at base SHA `f27dd2a61de2f4d9200e0690e1b7bc160a40349e`; PR #7 targets `test`, not `main`.
- [x] Created PR #7: https://github.com/maxidrom2008/RS-Key-display-fork/pull/7.
- [x] Added an AMOLED board profile and CO5300 QSPI PIO/DMA panel path, CST820 touch support, build flavor, docs and CI matrix entry. These changes are present in PR #7; hardware compatibility is not yet proven.
- [x] Bumped `bcdDevice` to `0x0BFB` in the PR.
- [x] Investigated the previously supplied UF2 from run `49043324080`. Its UF2 headers and RP2350 ARM-S payload blocks were structurally valid, but it did not contain the RP2350 absolute-family workaround block.
- [x] Identified RP2350-E10/BOOTSEL partition-table handling as a likely cause of the earlier UF2 not being accepted.
- [x] Updated `scripts/build.sh` to request picotool's absolute block when creating the partitioned UF2.
- [x] Added an explanatory comment for the RP2350-E10 workaround.
- [x] Corrected the picotool option placement in commit `12d91e6fa89a3dada276dc938d01b98e034edbea`.
- [x] Refreshed the assurance source-line reference in commit `f4e8da08c0d77d164d98df1f4f89a96714f776fd`.
- [x] Applied rustfmt import ordering in commit `8b20a2c42b2f18f5229ff3470abca0bd09986c06`.

## Not completed / open risks

- [ ] Current CI run must complete successfully; a queued/pending run is not validation.
- [ ] Confirm the dedicated `board-waveshare-amoled-18` flavor succeeds on the current PR head.
- [ ] Inspect that run's logs and confirm the actual picotool command includes the RP2350-E10 absolute-block option in the accepted position.
- [ ] Download the artifact from that exact successful run (never reuse the old artifact).
- [ ] Inspect the new UF2 block table and confirm it contains both the RP2350 ARM-S firmware blocks and the RP2350 absolute-family workaround block.
- [ ] Record the new artifact ID, SHA-256, byte size and run URL here.
- [ ] Resolve the hardware-variant mismatch below before claiming display/touch compatibility.
- [ ] Obtain user-side confirmation that the newly built UF2 is accepted by BOOTSEL and that the board boots/displays correctly.

## Hardware revision clarification

The user clarified that their board is a different hardware revision with different controller ICs. The CO5300 + CST820 pairing in this PR is intentional for the user's revision; do not treat the SH8601 + FT3168 documentation for another RP2350 AMOLED revision as proof that this PR uses the wrong drivers.

- [x] Record that this is a distinct board revision, not an assumed driver mismatch.
- [ ] Still verify the actual panel/touch initialization against this revision's schematic, markings or vendor demo, and confirm on hardware after a valid UF2 is available.

The BOOTSEL/RP2350-E10 UF2 acceptance issue remains a separate build/packaging problem and must be validated independently.

## Latest validation (2026-12-13)

- PR #7 head at the time of this investigation: `f4e1bc8f5c875857701884a7be6a6ac00615a8cd`.
- CI run `49089591662`: **failure**; CodeQL run `49089591671`: success.
- The check job's exact formatter failure is the `#[cfg(any(...))]` attribute in `firmware/src/main.rs`; rustfmt requires a multiline attribute. This source formatting has now been corrected in the working tree update.
- The assurance job fails on the same three matrix findings: 41 unresolved P0-family gaps on each of `firmware-waveshare-amoled-18` and `waveshare-amoled-18` without settling questions, plus stale generated `docs/assurance-matrix.md`. The two missing evidence-route questions have now been added. No dispositions were fabricated.
- The generated matrix page still must be regenerated with `python scripts/matrix_gate.py --write`; until that generated output is committed and the assurance gate passes, this change is not validated.
- Flavor jobs, including the dedicated AMOLED flavor, completed successfully in this CI run, but a successful flavor job does not override the failed global gates. Its artifact is not accepted as a release candidate until the full required gates pass and its UF2 block table is inspected.
- No fresh UF2 has been accepted. The old run `49043324080` artifact remains rejected because it lacked the RP2350-E10 absolute-family workaround block.
- Hardware acceptance remains outstanding: BOOTSEL acceptance, boot, panel output and touch behavior have not been verified on the user's board.
- Next: regenerate and commit the matrix page using the repository generator, rerun the complete CI, then inspect the exact successful AMOLED artifact and record its ID, SHA-256, size and UF2 block-family evidence.
