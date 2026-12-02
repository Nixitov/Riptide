# What to do next

Read this first. It is the only file that answers "what now" in under a minute, and it is rewritten
at the end of every work session. If it disagrees with the journal, the journal wins and this file is
wrong — fix it.

**Updated:** 2026-12-02, after the M0 gate.

## Now

**RT programme, milestone M1** — build one static BLAS at load from the triangles M0 extracted, report
build ms / AS bytes / scratch, no refit. Running in a subagent (`ws/rt-blAS` branch). When it returns:
verify the numbers, then put them in `docs/status.md` and the journal.

## Next three, in order

1. **M2** — one translated trace program lowered to `RayQuery` against that BLAS, behind
   `VICTORY_RT_RAYQUERY=1`, compared against the emulated path on the same captured frame. This is the
   milestone that says whether hardware traversal pays on a 12 GB card. Issue #27.
2. **M-1** — make a replay capture work with the builder on (#25). Nothing can be contributed offline
   until this works; it is also how contributors without the game can test.
3. **#24** — the five trace programs that do not translate. Completeness, and a self-contained shader
   job for a contributor.

## Waiting on the user

- Nothing blocking. The two picture checks are done (tearing: three negatives, parked; depth twin
  barrier: no difference either way, profile archived).

## Last results, with their numbers

| date | change | result | verdict |
|---|---|---|---|
| 12-02 | **M0 gate**: dump → structures → triangles | 2,682 structures, 1,395 static with inline vertices, **2,327,588 triangles**, 15,000 rays **0 mismatches** (reproduced by hand: 360 triangles, 5,000 rays, 0) | **gate passed** |
| 12-02 | descriptor cache (`VICTORY_DESC_CACHE`) | 1,641 hits, **0 misses**, 0.18 µs a hit vs 1.32 a make = ~1.8 ms of 90 = 2 %; pins 0 KB of its own | works, **not credited**, switch off |
| 12-02 | indirect merge (`VICTORY_INDIRECT_MERGE`) | **0 of ~11,600** executions a frame could join | batching unavailable at this layer |
| 12-02 | constants-once memo | 81 % of fills collapse, frame unchanged | rejected as a performance change |
| 12-02 | placed-map shards | contention 7.2 % → 0.7 %, per lookup 170 → 110 ns, frame unmoved | verified, not credited |
| 12-01 | refresh sift | askings 19–20 ms → 12.4, 5,200 of 6,700 flushes skipped | **adopted** |

## Open work

`docs/riptide-rt-programme.md` is the RT road and its gate. `docs/riptide-hard-roads.md` ranks the hard
items. `docs/riptide-bvh-spillovers.md` is what the BVH work unlocks beyond RT. Issues #25, #27, #24,
#23, #29, #21, #9, #4 (parked), #1.
