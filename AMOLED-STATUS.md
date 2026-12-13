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

## Critical hardware identification risk

Official Waveshare documentation found during investigation describes the RP2350 Touch AMOLED 1.8-inch board as using an SH8601 display controller and FT3168 touch controller. The CO5300 + CST820 pairing appears in Waveshare documentation for some ESP32 V2 variants, not clearly for the RP2350 board. Therefore the PR's current CO5300/CST820 profile may not match the user's physical RP2350 board, despite the user's description "V2".

Relevant references:
- Waveshare RP2350 AMOLED wiki: https://www.waveshare.com/wiki/RP2350-Touch-AMOLED-1.8
- Waveshare product page: https://www.waveshare.com/rp2350-touch-amoled-1.8.htm

This is separate from the UF2/BOOTSEL issue: the E10 workaround may fix UF2 acceptance, but it cannot prove the selected panel/touch drivers match the board. Verify the exact PCB revision and controller markings or obtain the official RP2350 demo/BSP before deciding the driver profile. Do not silently assume that ESP32 V2 controller details apply to RP2350.

## Latest validation (2026-12-13)

- Implementation head before the handoff-document commit: `8b20a2c42b2f18f5229ff3470abca0bd09986c06`.
- Handoff document added in commit `8fe66d6c070490a1bbd34c25815a2fcbb8cb3d45`; this is documentation-only and does not change firmware source.
- Latest CI run observed: https://github.com/maxidrom2008/RS-Key-display-fork/actions/runs/49084823009 (run ID `49084823009`), status was `pending` at the time this file was written. Jobs had not yet been returned by the jobs endpoint.
- CodeQL run observed: https://github.com/maxidrom2008/RS-Key-display-fork/actions/runs/49084822934 (run ID `49084822934`), status `queued`.
- Earlier CI run `49080171833` on commit `8d2876f0861ad5bb07875bbfd370f4f0272d76e9` concluded `failure`; do not treat it as passing.
- Earlier AMOLED flavor did compile on commit `eea6c18178296faa86e28bf9fa6bcf41bccbca0f`, but the resulting UF2 was reported by the user as not accepted by the board. It is not a deliverable.
- Old artifact from the separate repository/branch and artifact `16646479538` are historical only; do not link or describe them as the corrected firmware.

## Next actions (in order)

1. Poll CI run `49084823009` and CodeQL run `49084822934`.
2. If CI fails, inspect the failing job logs, make the smallest correction on `work/waveshare-amoled-18`, and wait for a new run.
3. Once CI passes, locate the AMOLED flavor job, inspect its logs and confirm the build command/output.
4. Fetch the artifact from that exact run and validate the UF2 block families and SHA-256.
5. Update this file with exact run/artifact/checksum evidence.
6. Reconcile the RP2350 board's actual display/touch controller with the driver profile before calling the firmware hardware-ready.
7. Only then give the user the new artifact link and concise flashing/verification steps.

## Handoff rule for future chats

Start by reading this file from branch `work/waveshare-amoled-18`, then inspect PR #7 and the latest Actions runs. Treat this file as a status snapshot, not as proof that pending tasks have since succeeded; always refresh live GitHub state before continuing.
