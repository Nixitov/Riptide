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
`RayQuery`. Clustered geometry is a later phase, only when Microsoft ships it retail.

One nuance worth stating because the numbers below force it: clusters exist exactly for the cost that
sank the previous attempt (per-frame build/refit). The maintainer is willing to enable Developer Mode
on their own machine, so a **clustered prototype branch** is legitimate *as an experiment* — it just
cannot be the path a release depends on. Retail first, clusters as the follow-up if M2 shows the
remaining cost is the build. OMM and SER come
after M3, and only if a counter says the remaining cost is alpha or divergence.

## Prior attempts, and what they measured

Two things have already been built for this title, and both are evidence for what the milestone
numbers will have to beat. Both families went offline in the 2026-12-01 DMCA, which is why the code
is not vendored here.

| attempt | what it built | numbers | source |
|---|---|---|---|
| VIctory-NVIDIA `v2026.11.30.01`, `VICTORY_HW_RT=1` (lineage of PR #3706) | host DXR **BLAS/TLAS from the title's builder calls**, `RayQuery` lifted per loop, with software fallback for any loop it could not lift | **9–10 fps with it on, 17–18 off**, RTX 5070, 1440p | release notes, 2026-11-30 |
| Leslie-d-a `VIctory-NVIDIA-HWRT` (dakisback lineage) | same idea, broader lifting, BLAS refits | ~25 light / 22–23 mid / 19 heavy fps, RTX 5080, 1440p, short runs | repo README, 2026-11-30 |
| Kemerd `Broadside-RT`, `VICTORY_RT_HW` | hardware finds the nearest hit, the title's code still tests the leaf | trace 11–20 ms/frame, worlds vetoed | branch, 2026-11-29 |

**The important number is the first one: on a 5070, hardware traversal was about half the speed of the
emulated path.** That is not a reason to stop — it is a reason to be precise about why. The hypothesis
was the one we already suspected: they refit or rebuilt acceleration structures per frame, so the build
cost ate the traversal gain. That is what our milestones were ordered to test — and the 2026-12-02
measurement below retired it for the title's builder.

The two milestones that were to test it:

- **M1 measures build cost with no refit at all** (one static BLAS, built once at load),
- **M2 compares one trace program against the emulated path on the same captured frame.**

> **Measured, 2026-12-02: the build hypothesis does not explain the 45 ms.** The title's
> structure builder is **2.1 ms a frame in 359 GPU commands**, the node tests **0.0 ms**, and
> the title's other compute 7.6 ms (baseline - it runs with RT off too). Of a ~45 ms RT-on
> penalty only ~2 ms is RT-specific compute; the rest is not in compute at all and is
> suspected memory, filed under W1 in `memory-plan.md`. M2 has run its course: traversal is
> proven and cheap, the measured session traces 81 lanes a frame, and no lift was written.
> This does not measure the shipped 9-10 fps attempt's host DXR builds; those remain a
> separate data point.

If hardware traversal cannot beat the emulation even with a structure built once, the road is closed
and we will know in weeks, not months. If it does beat it, the question becomes how much of the world
can be static — and that is where clusters would later earn their preview status.

Nobody has shipped hardware RT on by default, nobody has published a parity comparison against the
software path, and no third party has shown the RT cores did the work (no PIX/RGP capture). Those
three are the gaps this programme is meant to close first.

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
5. **~~Build cost per frame — now the top risk, with evidence.~~ Measured and closed,
   2026-12-02: the title's builder is 2.1 ms a frame in 359 GPU commands (~2 % of a 100 ms
   timing frame), so a rebuild/refit policy would chase 2 % and is not worth doing. The
   ~45 ms RT-on penalty is not compute; it is filed as a memory question under W1 in
   `memory-plan.md`.** What this does not cover is the shipped 9-10 fps attempt's own
   host-side DXR build cost, which remains a separate data point.

## What this is not

Not a rewrite of the title's GI, not a kernel driver, not a CLAS bet on a preview API. If the gate
closes, the programme closes, and the emulated path stays as it is — which is where every other public
fork is.
