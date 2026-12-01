# Riptide

A fork of [foxhound](https://github.com/readmet3xt-lab/foxhound) — itself built on
[VIctory](https://github.com/Marvisak/VIctory) — tuned and measured on one machine:

| | |
|---|---|
| GPU | NVIDIA GeForce RTX 5070, 12 GB |
| Output | 1920×1080, DLSS Quality, Frame Generation |
| Inside | 1280×720 (Series S profile) |
| OS | Windows 11 |

Riptide is not a new emulator. It is the layer, plus a set of measured choices, a
few ports from sibling forks, and launchers that make a build reproducible.

> **This page describes the stable base.** **[PROGRESS.md](PROGRESS.md)** is the live scoreboard —
> current numbers, what we adopted, and every idea we tried and rejected with the number that
> rejected it — and it follows the experimental line (1440p internal, ray tracing on). The
> append-only record is [docs/riptide-journal.md](docs/riptide-journal.md); if a change is not
> merged, the measurement is still there.

## Status

- **Base:** foxhound `v0.8` (`4349ab56`), with Riptide's measured switch set.
  `v0.8` is a direct child of the `v0.2.0-pre.5` we started from; adopting it was
  the single largest gain so far.
- **Playable:** yes. Interiors and city scenes hold ~30 fps; the open world runs
  **24.8 fps at 6,000-9,000 draws** and **20.8 above 9,000**, up from 18.9 and
  14.5 on pre.5 with the same tuning.
- **Where the frame goes:** the card is idle part of the frame. One thread of the
  layer is the limit, and most of its time is spent keeping the card's copy of the
  title's memory up to date. The GPU is not the problem.
- **No code patches.** Riptide carries the upstream release as-is. Three ideas we
  measured here and rejected are written up in `docs/riptide-journal.md` so they
  are not tried again: in-place host memory (`VICTORY_PORT_CONSTANTS`), single
  sided mapped card memory (`VICTORY_WC_BAR`), and a two-sided ring for it.

## What Riptide adds to the base

- **A measured switch set**, and the finding that it matters more than the build:
  `v0.8` with its own recommended 19 keys measured **7.9 fps at 6,000+ draws** on
  a 12 GB card, because it leaves the write-back on (`30.7 ms, 22.3 MB a frame`,
  against `1.2 MB` here) and carries none of the room, pass or texture settings
  that keep 12 GB usable. The same binary with the set below measures **24.8**.
- **One launcher, one Steam option.** `play-riptide.ps1` reads a profile name from
  `%LOCALAPPDATA%\victory\riptide\profile.txt`, so changing builds never means
  editing Steam launch options again. Profiles share a warm pipeline cache and a
  save copy; each has its own prepare stamp.
- **Diagnostics we keep** - host logs, the pipeline book (`VICTORY_PIPELINE_BOOK`),
  and the prepare/warm split so a new build never compiles while you play.

The switch set itself, and the evidence for every value, is in
`docs/riptide-journal.md` and `docs/riptide-roadmap.md`.

## Credits

Riptide exists because of other people's work. None of the following is ours:

- **readmet3xt-lab** and contributors — [foxhound](https://github.com/readmet3xt-lab/foxhound),
  the base of this fork, including the cloud tile sort, LDS bounds, sampler order,
  the placed-view leak fix, card-step joining, and the Series S DLSS + Frame
  Generation work.
- **Marvisak** and contributors — [VIctory](https://github.com/Marvisak/VIctory),
  the layer everything here is built on.
- **trustno1-coder** — [VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA),
  the wave64 paired form, the ambient clamp, NaN scrubbing, and the NVIDIA tuning
  this lineage grew from.
- **fxceless** — [victory-fork](https://github.com/fxceless/victory-fork), the
  dynamic-wait stall fix and the ray-tracing work.
- **Peppacodes** — [playablegames-peppa](https://github.com/Peppacodes/playablegames-peppa),
  the allocator, the retire/land-aside work, and the descriptor lock measurements.
- **avatarmanz** — [VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX),
  port ordering and the RT stand-in.
- **Belobug** — the magenta probe filter and the guard-lock analysis.
- **TaynanGT** — [Vice-Tay](https://github.com/TaynanGT/Vice-Tay), the fill
  read-through and the NVIDIA memory profiles.
- **edsuuu, JokerAttack, MrEjecutor** — `THIN_BAKE`, the wave32 underwater pass,
  and the pre.5 contributions.
- Everyone else in the VIctory lineage whose names are in the git history.

If you are one of them and want a correction or a removal, open an issue.

## Licence

GPL-3.0. The original `LICENSE` is kept unchanged; this fork claims no new
licence over anyone else's work. No game files are included, linked, or
described here.

## Running it

```powershell
# the Steam launch option, set once and never changed again
# -NoProfile -ExecutionPolicy Bypass -File "C:\Users\Nix\Desktop\play-riptide.ps1"

# or choose a build first, then launch from Steam as usual
#   desktop: "Riptide profile"  -> writes the profile name
```

Each profile keeps a prepare stamp, and the pipeline cache is shared and warmed,
so a profile that was prepared once starts in seconds. The first start of a new
build translates shaders and compiles pipelines; the console says so and prints
progress.

## Measured on this machine

| draws/frame | pre.5 + this tuning | v0.8 + this tuning |
|---|---|---|
| 3,000-6,000 | 26.7-29.8 fps | 29.9 |
| 6,000+ | 18.9-20.7 | **24.8** |
| 9,000+ | 14.2-15.4 | **20.8** |
| 12,000+ | 12.8-13.6 | 16.6 |

188 steady samples, compile frames (`being made > 0`) excluded, same save and
route, 0 VRAM warnings and 0 crashes. The gain grows with draw count, which is
the shape of a per-submission copy-path fix.

## Contributing

Issues and pull requests are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md).
The short version: a change is accepted on a measurement, not a description. Send
the same scene before and after, with the frame line and any log line that proves
it, and say what it costs.

## Known issues

- Open world stays well under 30 fps; see the note on the single thread above.
- Open-water dark boxes are not fixed upstream either.
- DLSS is fed no camera matrices by the title, so generated frames can misplace
  geometry; try `-NoFrameGen` when that shows.
- **The switch set is not optional on 12 GB.** The same `v0.8` binary with its own
  recommended settings measures 7.9 fps at 6,000+ draws and writes back 22 MB a
  frame; do not judge a build by its defaults.
- Placeholder note for whoever continues this: the remaining wall is unchanged and
  is upstream's open worklist - split one submission across two threads, and ask
  for the next while this one is sent.
