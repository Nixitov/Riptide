# Riptide — progress

A fork of [foxhound](https://github.com/readmet3xt-lab/foxhound) (itself a fork of
[VIctory](https://github.com/Marvisak/VIctory)) that runs an Xbox Series title on Windows from
files you supply. This page is the honest scoreboard: what we measure, what we adopted, and what we
tried and rejected — with numbers, so nobody repeats the work.

**Snapshot: 2026-12-02.** RTX 5070 12 GB, Windows 11 26200, driver 621.40, 1080p output,
**1440p internal**, the title's own ray tracing on.

## Latest

- **2026-12-02** — read the field's best RT layer (`ReTerryDavis/ReVIctory`, RDNA4, 30 fps target)
  line by line. Its headline CPU mechanism — deferred list translation — **is already on in our
  build** (46,862 calls a frame, eight threads), so we are not behind there. Its RT is an emulated
  node test in ALU, 15 fps on a 16 GB card that uses 13.6 GB of a 12.5 GB budget; not reachable at
  12 GB. What is worth taking is the *method*: residency watermarks, bounded staging, and a real
  cluster-granularity RT path. Written up in [docs/riptide-hard-roads.md](docs/riptide-hard-roads.md).
- **2026-12-02** — `docs/riptide-hard-roads.md` published: the hard roads ranked by payoff against
  our own arithmetic (two walls, ~56 ms CPU and ~70 ms GPU), each with a first prototype and the
  reason nobody is doing it.
- **2026-12-02** — the submission path, measured and split. 81 % of per-draw time is descriptor
  tables; per draw that is 13.9 µs, of which **view resolution is 8.2 µs** and `readable` only 0.6.
  A census of the misses: **placed views 71 %**, constants 20 %, textures 5 %, buffers 3.6 %.
  Two caches were built and both are dead ends — cross-list reuse found **0–1 tables a frame**, and
  a placed-word cache targets 0.69 µs of the 13.9. The next step is a design decision, not a
  switch. ([journal](docs/riptide-journal.md))
- **2026-12-01** — contributor work measured on our stand: their render-target pool holds 884 MB and
  reuses 13 pieces with no change to the room line (held open, not merged); their staging-ring
  counter is the proof for our issue #7; their negative on the tearing issue #4 moved the lead from
  VRAM to `shaders touched pages that had no copy`.
- **2026-12-01** — refresh sift (`VICTORY_REFRESH_SIFT`) adopted: the write-watch ask drops 35 %,
  the frame's prepare time follows it down.

## Where we are

| metric | value |
|---|---|
| median fps, 6.8k draws | **12.0** (p10 8.2) |
| frame | 83 ms — preparing 44 ms, copying back ~20 ms |
| card | **84 % busy** in frame time; the frame is CPU-bound |
| memory | ~11 GB held (copies 3.3 GB, textures 3.4 GB, targets 2.1–2.9 GB) |
| stability | 0 device removals in RT sessions; black loads under VRAM pressure remain |

For reference: the public field's RT-on averages are ~9.7–12.6 fps on 12 GB cards (PortWatch), and
the best Linux/AMD fork reaches 27–36 fps at 1440p by patching the driver to map GPU memory
directly — a mechanism WDDM does not expose.

## Adopted (measured, in the build)

| change | effect |
|---|---|
| BC7 32-slot dictionary decode | 2,101,646 of 2,866,176 streamed blocks were decoded wrong before |
| wave64 folding | five shadow-mask programs run instead of being dropped |
| memory fault budget + read-ahead switches | 1,395 → 103 holes a frame |
| `VICTORY_TEXTURE_NO_WAIT=1` | median 5.3 → 10.4 fps while moving |
| cluster-light program folded to the exact form | interior lamps fixed (user-confirmed) |
| refresh sift (`VICTORY_REFRESH_SIFT`; the skip itself is off with `VICTORY_LIGHT_REFRESH=0`) | write-watch ask −35 % |

## Tried and rejected (with the numbers)

| idea | result |
|---|---|
| card-copy budget 2 GB | −44 % fps; the card idles on PCIe reads for copies never made |
| GPU-upload class (small CPU-written buffers) | 1.8 MB/frame read — negligible |
| 16 MiB page sections | bench 6.8×, **no in-game gain** |
| cross-list descriptor table cache | **0–1 reuses** a frame; misses are per-list |
| descriptor slot marks | sound, **no fps gain** |
| render-target pool (contributor PR #16) | 884 MB held, 13 reuses, no room-line change |
| `VICTORY_LEVELS_ON_DEMAND=1` | worse: 13.4 GB (tiled path replaces held levels) |
| read-ahead 64 MiB | worse: 6.7 vs 13.2 fps |

## Open work

- **Submission path** — 81 % of per-draw time is descriptor tables, of which view resolution is
  8.2 µs. Cross-list caching fails (0–1 reuses) and interning is dead too: 9,167 tables for ~5,800
  draws, so almost nothing repeats. Only *not building the table* helps — see
  [docs/riptide-hard-roads.md](docs/riptide-hard-roads.md) #1.
- **Ray tracing** — the cost is AS build/refit, not traversal. The one road that moves the GPU wall:
  cluster granularity (CLAS/PTLAS), OMM, SER. [hard-roads #2](docs/riptide-hard-roads.md).
- **Tearing** — a contributor's negative narrowed it: the stretch correlates with
  `shaders touched pages that had no copy`, not with VRAM or host copies.
- **Staging ring proof** — counter being added (contributor PR #18) to decide if the race exists.

## What we already have

Worth knowing before proposing it: deferred list translation (`VICTORY_THIN=1`, 46,862 calls a frame
across eight threads) and shader-side heap indexing (`ResourceDescriptorHeap`, SM 6.6) are both in
this tree and in use. The CPU side is not where we are behind.

## How we work

One variable per build, behind a switch, **default off until a counter proves it fired**. The
maintainer plays it; nothing merges on a benchmark alone. Public numbers use
`tools/measure.ps1` (menu frames and compile hitches excluded) and `tools/focus-and-enter.ps1`
for unattended runs.

Issues carry the acceptance condition for each item. The full record is in
[docs/riptide-journal.md](docs/riptide-journal.md) (append-only) and
[docs/memory-plan.md](docs/memory-plan.md).
