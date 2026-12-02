# The ray-tracing programme

Goal: put the title's ray-traced lighting on the RT cores instead of emulating the console's node
test in general ALU, without changing the picture, on a 12 GB card at 1440p internal.

This document is the plan and the gate. It exists so a contributor can take one milestone and finish
it offline, and so nobody spends weeks on a path that cannot work.

## What we know, and where it is written

**The title ray traces with hardware, and we emulate that instruction.** On the console the node test
is an instruction (`image_bvh64_intersect_ray`); the translator recognises it (`emit/lower.rs:6186`)
and emits DXIL that performs it (`emit/intersect.rs:64-224`), tested bit-for-bit against a Rust
reference (`crates/victory-shader/src/bvh.rs`, harness `emit/intersect_tests.rs:504`). That is why the
frame pays for ray tracing in ordinary ALU.

**The geometry is inside the structure, not in separate buffers.** A triangle node carries **five
vertices inline** (3 × f32 each, bytes 0–59) plus a dword of barycentric weights; triangle `k`'s
vertices come from a constant map (`bvh.rs:39-56`, `74-76`). There is no index buffer and no stride to
find. Box nodes carry bounds and four children (`bvh.rs:15-37`).

**Statics ship packed.** Static structures arrive marked `0x100` (still packed) and are unpacked in
place by the title's own rehydration programs; only the header is understood in our code
(`docs/fork-ray-tracing.md:66-81`, `memory.rs:894-903`). **This is the gate.**

**Instances exist.** The top-level header names an element count and offset; each element is a
128-byte instance with a 3×4 transform and the bottom-level address (`docs/fork-ray-tracing.md:66-76`).
The format is documented but nothing parses it.

## Why retail DXR and not clustered geometry

Verified 2026-12-02 (`devblogs.microsoft.com/directx/clas-ptlas-preview/`, 28 Oct 2026):

| feature | state | usable by a layer people run |
|---|---|---|
| CLAS, PTLAS | **preview**, Agility 1.722, requires **Windows Developer Mode** | no |
| OMM, SER | retail, Agility 1.619/1.620, driver 595+ | yes |

So the first path is a plain BLAS built by us from extracted triangles, with the node test lowered to
`RayQuery`. Clustered geometry is a later phase, only when Microsoft ships it retail. OMM and SER come
after M3, and only if a counter says the remaining cost is alpha or divergence.

## Milestones

Each one ends with an artifact and a number. A milestone that cannot show its evidence does not
count as done, and the next one does not start.

### M-1 — Replay works with the builder

**Why first:** every later milestone needs a captured frame that can be replayed, or contributors need
the title running to test anything, which makes parallel work impossible.

**What is known:** a builder dispatch is recorded as a plain `Cmd::Dispatch` (`record.rs:2037`) and
replayed verbatim (`play.rs:2709`). The hang is not the dispatch: it is that the host-side work which
makes title memory ready *before* a builder dispatch and lands results *after* submission
(`memory.rs:29-63`) is not replayed, and replay's restore set is every 64 MiB arena plus every
copy in the raw-view run (`play.rs:1858-2093`). The exact fault is not pinned by code — instrument
the ready/land step and the fault buffer first.

**Done when:** a capture with the builder on replays three times without hanging, and the note says
what had to be added (ready-before, land-after, or both). **If it cannot be made to work, say so and
stop the programme**: without replay, this road is single-machine work.

### M0 — Rehydrate one static structure and extract its triangles

**Why:** the gate. If a packed structure cannot be unpacked and walked, there is no geometry for a
BLAS and the rest of the plan is fiction.

**Done when:** from one captured arena, the walker produces the triangles of one static structure
(position triples + the node's barycentric map), and a CPU ray cast over them agrees with
`crates/victory-shader/src/bvh.rs` for a few thousand random rays. Counts reported: structures packed
vs unpacked, triangles per structure, bytes of vertex data.

**Stop condition:** if the rehydration stages cannot be run on a captured arena, or a packed leaf's
layout is not recoverable, stop and write down what is missing. That is a complete result.

### M1 — One static BLAS, built at load

Plain retail DXR: resource, prebuild info, scratch, build, one district, **no refit**. Report build
time and AS bytes. No frame change is expected yet.

### M2 — One trace program on the hardware

Lower the node test to `RayQuery` for a single translated trace program, behind a switch. Compare
against the emulated path on the same captured frame (bit-exact where the arithmetic allows, bounded
difference otherwise). Report GPU ms before and after. **This is the milestone that says whether the
road pays.**

### M3 — All trace programs

Same comparison for every one; a fallback and a reason for any that cannot. This also closes the five
programs that do not translate at all (#24) or proves they are not needed.

### M4 — Moving geometry

Refit or a second structure for peds and vehicles. Picture comparison on a moving scene, cost per
frame.

### M5 — OMM and SER, only if M3 says so

Retail and available today, but they treat alpha and divergence, not a custom node test. The counter
that says which is left decides whether this happens.

## What a contributor needs

- `docs/fork-ray-tracing.md` for the structures, `bvh.rs` for the reference and the vertex map.
- The existing GPU test harness (`emit/intersect_tests.rs`) — it already runs emitted DXIL on hardware
  and WARP against the reference, so a new emitter path can be tested the same way, with no title.
- `VICTORY_MEMORY_DUMP` for an arena capture, and the replay tool for a frame.
- The rules in `CONTRIBUTING.md`: one switch, default off, a counter that proves it fired, no picture
  claim without a before/after.

## Risks, ranked

1. **Packed statics** — the gate. Rehydration is the title's own program set; if it cannot run on a
   capture, nothing downstream exists.
2. **Replay** — if RT captures cannot be replayed, every milestone needs the game and the programme
   slows to single-machine speed.
3. **Hit semantics** — edge rules, the sign of the determinant and the barycentric denominators must
   match `bvh.rs:228-270`; DXR's candidate/hit kinds are not the same shape.
4. **Memory on 12 GB** — the arena pool is already 0.9–3.0 GB; AS scratch, BLAS and a TLAS sit on top.
5. **Build cost per frame** — the title rebuilds and refits structures; a BLAS per structure per frame
   would cost more than the emulation it replaces. M1 measures this before M2 trusts it.

## What this is not

Not a rewrite of the title's GI, not a kernel driver, not a CLAS bet on a preview API. If the gate
closes, the programme closes, and the emulated path stays as it is — which is where every other public
fork is.
