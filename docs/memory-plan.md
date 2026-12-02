# Memory plan — get under 10 GB at 1440p with RT

Target: **1440p internal, ray tracing on, 12 GB card, under ~10 GB held**, no black
loads, no multi-second frames. Resolution is fixed; the memory model is what moves.

Why this document exists: four investigations agree on the numbers, and the work splits
into pieces that can run in parallel without colliding. Each piece has a measurement that
accepts it.

## The two models

1. **Copy model (today).** Title memory is Windows pages; host copies are GPU buffers.
   At 1440p it costs 4–5 GB: the page table (up to 3.0 GB) plus card copies (1–2 GB)
   before a single texture. It is the shared inheritance of every fork, and it is why the
   community says "the base".
2. **Import model (the rewrite).** Title memory is mapped as a resource; no copy exists.
   Implemented once as `VIctory-xmem`, **AMD + Linux only**, 28.6 fps at 1440p with RT.
   Nobody has it on Windows/NVIDIA. This is the genuinely hard item, and it is workstream 4.

## Workstreams

Each is a branch, an owner, and an acceptance line. Several can run at once.

### W1 — Real budget and LRU eviction (enabler)

Today the layer compares against its own 86 % line, not DXGI's `Budget`, and
`MakeResident` without `DENY_OVERBUDGET` succeeds regardless — so the resident set drifts
over budget and the refusal hands back a black texture.

**Do:** query `QueryVideoMemoryInfo` per frame, refresh on
`RegisterVideoMemoryBudgetChangeNotificationEvent`, treat `Budget` as the ceiling with
200–300 MB headroom, `DENY_OVERBUDGET`, and **evict LRU instead of refusing**.

**Accept:** a session that reaches the ceiling never shows a black texture; the log shows
budget, usage and evictions; no regression in the frame split.

**Filed from the RT programme (2026-12-02): the RT-on penalty is a W1 question.**
A diagnostics timing run attributed the frame's compute: the title's structure builder is
**2.1 ms/frame in 359 GPU commands**, the node tests **0.0 ms**, the title's other compute
**7.6 ms** (baseline, runs with RT off too). So of the ~45 ms RT-on penalty, only ~2 ms is
RT-specific compute; **~43 ms is not in compute at all** and is suspected memory - RT-on adds
~849 MB of arenas and ~1.5 GB of buffer copies, which on a 12 GB card shows as residency churn,
evictions and stalls rather than GPU work.

**Measure:** same spot, RT-on (builder on) versus RT-off (builder off); read the memory lines, not
the fps - room in use and free, evictions, copies MB and ms, pages that had no copy, and the GPU
wait in the frame.

**Accept:** a W1 budget/LRU build moves those lines by the order of the ~43 ms, or the question
closes too, with the number. Source: `rt-m2-rayquery-probe.md`, "The final numbers, and the 45 ms".

### W2 — Acceleration-structure memory (high reward, unmeasured)

Nobody has measured what our BVH/AS structures cost. NVIDIA's 12 GB case compressed dynamic
BLAS from 1027 → 606 MB (−41 %, "critical for 12-GB GPUs") and packing at the 256-byte
alignment removed 570 MB of pure alignment waste.

**Do:** measure our AS bytes (count, live, peak) from the existing structures lines, then
compact (`ALLOW_UPDATE | ALLOW_COMPACTION`, refit only) and pack into container resources.

**Accept:** a logged AS-byte figure before/after; no device removal; hit shaders unchanged.

### W3 — Render-target aliasing (structural)

2.1–2.9 GB at 1440p, created as committed resources, never aliased. Frostbite's 4K numbers
suggest ~45 % of *transient* RT memory is recoverable; expect 0.5–1.5 GB here.

**Do:** placed resources with aliasing barriers for targets whose lifetimes do not overlap;
keep the committed path behind a switch.

**Accept:** RT bytes fall on the room line; no flicker, no missing pass; one switch back.

### W4 — The copy-model rewrite (the hard one, research first)

**Do:** a design spike on Windows/NVIDIA: can title memory be imported as a placed/tiled
resource, or must it stay copied? What breaks (`mprotect`/remaps, CPU reads, write-combined
regions), and what is the smallest version that removes the *texture* copies rather than all
copies. Deliver a design doc with invariants and a prototype plan before code.

**Accept:** a written design that names the invariant it preserves, the failure modes, and a
one-file prototype that can be measured.

### W5 — Capacity switches (cheap, ordered by risk)

- `VICTORY_CARD_BUFFERS_MB=1024`: ~−0.95 GB, moderate risk (512 was 3 fps).
- Pool slack (`BLOCK_MB=16`, `POOL_PACK=1`, `KEEP=0`): −0.4…−0.7 GB, re-upload stutter.
- Page-table cap (`MEMORY_FAULTS=4096,16384`): −2.0…−2.6 GB, **holes → black tiles**.
- `VICTORY_LEVELS_ON_DEMAND=1`: **measured worse** (13.4 GB, tiled path replaces held
  levels). Do not retry without changing the mechanism.

### W6 — The measurement contract (makes everyone useful)

Contributors cannot compare builds without it: moving vs standing, same route/time of day,
the four log lines (`docs/measurements.md`), medians and p10, compile frames excluded.
A small log parser + A/B script in `tools/` is the highest-leverage thing in this list,
because it turns every report into a comparable number.

## Repository shape

- `main` — stable.
- `next` — integration; workstream branches merge here first.
- `ws/<name>` — one per workstream above, owned, short-lived.
- PRs: build + `cargo test` green, the acceptance line in the description, one switch.
- Labels: `memory`, `shaders`, `correctness`, `hard`, `good-first`, `needs-measure`.

## Estimates, calibrated

A base can be assembled in days by many hands. A *measured* fix in a mature tree costs the
measurement, not the typing: one machine runs one build at a time, and every candidate
needs a clean session. So calendars are set by test slots, not by code volume. With the
workstreams above running in parallel and one test session per day, W1 and W5 land in days,
W2 and W3 in one to two weeks, W4 in weeks-to-months — and W4 is the only one that cannot
be compressed by adding people, because there is no second machine to validate it on.

## Definition of done

1440p + RT, under 10 GB, no black load, no multi-second frames, and the four log lines in
`docs/measurements.md` over a 10-minute session.
