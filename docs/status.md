# Status

Done / in progress / blocked. Every line carries a commit, a log path or an issue. If a line has none,
it is a claim, not a status.

**As of 2026-12-02.**

## Done, with evidence

| item | evidence |
|---|---|
| M0 gate: dump → structures → triangles | `docs/rt-m0-gate.md`; reproduced by hand: 360 triangles, 5,000 rays, 0 mismatches |
| descriptor cache works (100 % hits, 0.18 µs) | journal 12-02; 2 % of frame, **not credited** |
| indirect merge: 0 of ~11,600 executions join | journal 12-02 |
| constants-once: 81 % fills collapse, no frame change | journal 12-02; rejected |
| placed-map shards: contention 7.2 % → 0.7 % | journal 12-02; not credited |
| refresh sift (skip 5,200 of 6,700 flushes) | journal 12-01; **adopted** |
| staging-ring race: 0 across 499 frame lines | #7 closed |
| depth twin barrier: no difference either way | journal 12-02; profile archived |
| picture proof tool | #22 / PR #28 |
| four of five shadow-mask trace programs translate | #30 merged; not yet ported into our build |
| **M2a**: hardware vs emulated traversal | journal 12-02: 0.124 ns/ray hardware vs 11.54 ns/ray emulated (**93x**), 1.06M node tests exact |
| **M1**: static BLAS on retail DXR | journal 12-02: 65.47 MiB compacted for 2.32M triangles, 0 mismatches on 3x1,000 rays, 1.48 s to build the world |
| A/B harness with warm-up and draw-band refusal | `tools/measure.ps1`, `docs/measurements.md` |

## In progress

| item | where |
|---|---|
| M2c: arena readback (BLAS source) | #27; probe confirmed (	itle 0x81020006 / rena 0x80020006), design note written, readback next |
| Native-port project (separate repo) | session `ses_dcb90d0ceffeRTo1efBehB2S9z`, `repos\riptide-native` |

## Blocked / parked, with the reason

| item | why |
|---|---|
| #4 tearing | three negatives; needs a clip that names the profile |
| #9 real budget + LRU | hard; no design that survives the black-load history yet |
| CLAS/PTLAS | preview + Windows Developer Mode; revisited when retail |
| typed upload (#23) | design merged, prototype not started |

## Open issues

#25 replay with the builder · #27 M1+M2 · #24 five trace programs · #23 typed upload · #29 builder
dispatch count · #21 A/B that refuses · #9 budget · #4 parked · #1 lamps
