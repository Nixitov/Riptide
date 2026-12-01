# Riptide — what we can improve, ranked by measured size

Every number here is from a real session on this machine, not an estimate. Where an
item is an estimate it says so. Update it as items are proven or killed.

Base: foxhound **v0.8.2** (`7281175`) plus our wave64 folding, memory fault caps and
BC7 32-slot decode. Target: GTA VI Xbox 1.0.2.1 on an **RTX 5070 12 GB**, 1080p
output, **1440p internal**, the title's own ray tracing on.

## The frame, measured (Series X, 1440p internal, `VICTORY_TEXTURE_NO_WAIT=1`)

| draws/frame | fps | frame | preparing | card |
|---|---|---|---|---|
| 3k+ | 18.6 | 54 ms | ~30 ms | mostly idle |
| 6k+ | 13.2 | 76 ms | 58 ms + 21 ms copy-back | ~9 % busy |
| 9k+ | 9.8 | 102 ms | 60–80 ms | 30–45 ms |

The card is almost never the wall. The frame is CPU-bound on our side, and while
moving it is also **streaming-bound**: the title waits on textures even when the
card is idle.

### Where the submitting thread's time goes (6k draws, median)

| item | ms |
|---|---|
| asking the write watch | 19–21 |
| lists' steps (refreshes) | 22–26 |
| copies in the card's memory | 12–20 |
| copying back | 21 |
| heaps' records | 5–9 |
| planning steps on the card | 6–8 |

## Proven and adopted

| change | effect | note |
|---|---|---|
| BC7 32-slot dictionary decode | 2,101,646 of 2,866,176 streamed blocks were decoded wrong before | after trustno1 `f9de61c5`; tables byte-identical to the reference |
| wave64 folding (2 console lanes per host lane) | five shadow-mask programs run instead of being dropped | `VICTORY_WAVE_FOLDED=1` |
| fault budget + builder read-ahead switches | 1,395 → 103 holes/frame | `VICTORY_MEMORY_FAULTS`, `VICTORY_MEMORY_READY_MB` |
| `VICTORY_TEXTURE_NO_WAIT=1` | median **5.3 → 10.4 fps**, peaks 14–15 while moving | the single biggest moving-fps win so far |

## The queue

Each item states how it will be accepted. A change is not "done" until its counter
or its measurement says so.

### 1. Lamp / light-atlas — **fixed** by folding the cluster program (2026-12-01)

Interior lamps read too bright and some areas too dark. The forms tool answered the
question offline: with `VICTORY_WAVE_FOLDED=1`, the two light-atlas programs and both
shadow-mask programs are already exact, and the **only approximate program in the set was
`CS_ClusterLightsWorldSpace`** — folding was attempted, refused at one instruction (a lane
mask read as data), and the program fell back to `local-waves (APPROXIMATE)`.

`VICTORY_FOLD_APPROXIMATE=1` gives the folded program the options it lacked (no early-outs,
no skips, lane-mask branches wave-wide) and only after the plain fold refuses. Offline it
flips exactly that one program; across all 5,580 shaders nothing else changes and none is
dropped. **Confirmed in game: the lights look better.**

The program is ~2× ALU and runs every frame; watch the indoor frame. Escape hatch:
`VICTORY_WAVE_FOLDED_SKIP=CS_ClusterLightsWorldSpace`, no rebuild.
Branch `parity/fold-approx` (`5b85664`); switch default off until the indoor cost is
measured across more scenes.

### 2. Descriptor-slot marks (implemented, measured, no gain — closed)

The layer compared ~600,000 descriptor slots a frame. The six title stores are now
marked, the `memcpy`/`memmove` destinations are hooked through the import binder, the
fallback compares written ranges only, and slices turn on rendered frames.

It works — and it does not move the frame:

| | before | after |
|---|---|---|
| full heap passes/frame | 1.00 | 0.13 |
| view records missed | 446 | 1.57 |
| slots compared | 57,678 | 11,279 |
| card busy | 98 % | 9 % |
| median fps | 10.4 (`stream`) | 10.8 (noise) |

`asking the write watch` stays at 19–20 ms: the marks replace the slot comparison, not
that call. Branch `parity/descriptor-marks`, switch off by default. Closed with the
numbers on issue #3.

### 2b. The write watch and the refresh flushes (open — the real CPU line)

The split at 6k draws: `asking the write watch` 19–20 ms, and **~5,200 of ~6,700 refresh
flushes are already "known to copy nothing"** and still flushed. That waste is counted by
the log, not estimated.

**Task:** attribute asks-per-frame and parts-scanned, then skip no-op flushes and fuse the
watch asks where the same parts are asked for twice, keeping 4 KiB part precision.

**Accept:** `asking the write watch` falls on the split line at the same draw count, no
picture change, and a written argument for why a skipped flush provably copied nothing.

### 3. 16 MiB sections of title pages (open)

Mapping holds measured 43.2 → 8.9 ms on a sibling fork.

**Accept:** mapping-thread time down, no change in picture, and write-watch
coverage proven over a session.

### 4. Staging-ring proof (open)

A texture's single CPU staging buffer can be overwritten by submission N+1 before
N's `CopyTextureRegion` runs; one 64 KiB page is exactly 128×128 texels, which is
the size of the square shadow artifacts.

**Accept:** a counter that fires when a detile meets an earlier copy of the same
texture still on the card. If it never fires in a moving session, this is not the
cause and the item closes.

### 5. Double window for host copies (built, unproven)

A second side per title buffer, queued into the visible one ahead of the
submission. Implemented behind `VICTORY_DOUBLE_WINDOW=1`. In the only parity run
so far it never engaged (0 copies given a second side), so it is neither credited
nor disproven.

**Accept:** engagement count non-zero in a session with visible stretching, and the
stretching disappears.

### 6. Tearing — reproduce first (watch)

The cap/body stretch appears in some heavy streaming sessions and not in others.
Two host-copy race counters have read **0.0**, so the next step is a reliable
reproduction: area, activity, fps when it happens.

**Accept:** a repeatable repro before any more code.

### 7. Static-only DXR (advanced, later)

Build the title's prebuilt static BVH into a DXR BLAS once at load, never refit,
leave skinned geometry on the software walk. Estimated 8–12 ms; the only credible
hardware-ray path on 12 GB that nobody has built yet.

**Accept:** device survives a 20-minute session, and the frame line shows the
software walk replaced for static geometry only.

## Rejected — do not research again

- Reflection tile fill from VIctory-NVIDIA #4347: inert when the BVH builder runs
  (`on()` is false, and upstream skips `CS_RayMiss` entirely).
- Read-ahead 64 MiB: worse (6.7 vs 13.2 fps, more late pages).
- Cross-refresh settle: its counter read 0.0 across a full run.
- Static-sampler canonical order: already in this tree (`pipeline/samplers.rs`).
- The 65,535-group dispatch cut: never fires in any log.
- DexNom `921d8d3` quad/sparse port: 0.9 fps on our tree, reverted.
- maren native DXR: removes the device at frame 4 on this card.
- Ported constants in place, single-sided WC_BAR, mimalloc: measured worse.

## How we work now

1. One variable per build, behind a switch, default off until proven.
2. A counter in the log must prove the mechanism fires before a fix is credited.
3. The maintainer plays it; nothing merges on a benchmark alone.
4. Absolute numbers from other machines do not transfer — only deltas.
5. Every result is appended to `docs/riptide-journal.md`.
