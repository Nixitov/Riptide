# Hard roads

This is the list of things that are hard, slow, and therefore mostly untried on Windows/NVIDIA. It
exists so a reader can pick one up and start from a real number instead of a hunch, and so we do not
talk ourselves into a switch that cannot matter.

Every number below is either ours (measured, with the command that produced it) or a third party's
self-report, marked **UNVERIFIED**.

## First, the arithmetic that filters everything

| | value | source |
|---|---|---|
| draws a frame | 6,800 (band 5,800–9,300) | our logs |
| per draw, all descriptor-table work | 13.9 µs | split, `victory-tablesplit` |
| of which view resolution | 8.2 µs | same |
| 6,800 × 8.2 µs | **55.8 ms** of CPU a frame | arithmetic |
| frame at 12 fps | 83 ms | our harness |
| card busy in frame time | 84 % | same |
| so GPU work is about | **70 ms** | 0.84 × 83 |
| 25 fps needs both under | **40 ms** | arithmetic |

Two near-equal walls. Cutting descriptor work alone lands you on the GPU wall (about 14 fps); cutting
the GPU alone leaves the CPU wall in place (about 14). Any plan that does not move both is a 1 fps
plan. That is the filter used below.

## What we already have (do not re-propose it)

- **Deferred list translation.** `VICTORY_THIN=1` is already on in our build: list calls are written
  down as words and replayed by eight threads. Last measured frame:
  `46,862 calls translated in 203.7 ms (all threads), 224 lists, 364 pieces`. This is the mechanism
  the other public layers advertise; we are not behind on it. The headroom left is thread count
  (8 on an 8-core/16-thread 9800X3D) and the bake-in-order carve-out, not the design.
- **Shader-side heap indexing.** Shaders that compute their descriptor index already read the host
  heap directly — `draw.rs` `heap_buffers`, `HostHeap::strides_gpu`, and the SM 6.6 probe in
  `examples/lut3d_probe.rs` (`Texture3D<float4> tex = ResourceDescriptorHeap[1]`). So "index the heap
  from the shader" is not hypothetical here; one path already does it.
- **Freed-target pooling with exact barriers** (contributor PR #16) — correct, measured, does not pay
  at 12 GB.
- **Cross-list table caching** — 0–1 reuses a frame. The misses are per-list; see the census below.

## The census that kills the easy ideas

```
table misses a frame: 9,167 tables, 58,058 records
  placed 41,154 (71 %), constants 11,676 (20 %), textures 2,920 (5 %, static 2,407),
  buffers 2,091 (3.6 %), other 217
```

9,167 tables for ~5,800 draws: **there is more than one table per draw and almost nothing repeats**.
So dedup/interning of tables buys nothing — the census already answered it. Only *not building a
table at all* can help.

---

## 1. Descriptor collapse: stop copying tables into the heap per draw

**The problem.** The console gives a draw a descriptor set at an arbitrary offset in guest memory; we
mirror it into host heaps per draw so the root signature can name a contiguous range. That mirroring
is the 8.2 µs.

**What exists.** D3D12 has no `VK_EXT_descriptor_buffer`, but SM 6.6 dynamic resources index a heap
of 1M descriptors, and our shader lowering already emits heap-indexed fetches for one path.

**First prototype (2 weeks).** Rewrite one opaque-PBR shader family to take a base index in a root
constant instead of a root descriptor table, and index `ResourceDescriptorHeap[base + n]`. Bind the
already-bound view heap for the whole pass. Measure the two numbers that matter: descriptors rebuilt
per frame, and `tables` ms in `draws a frame`.

**Payoff.** 13.9 → ~1–2 µs a draw: CPU 56 → 10 ms. **Risk** low-medium (aliasing of the heap across
passes; non-uniform indexing; the 1M cap). **Without** road 2 this lands at the GPU wall, ~14 fps.

**Why nobody does it.** It changes the shader ABI of every draw, and a translator's shaders are
generated, so the change is in the emitter, not in a header.

## 2. Re-enter ray tracing on the hardware

> **Status, 2026-12-02.** CLAS and PTLAS are **preview only** (Agility 1.722, and they require Windows
> Developer Mode), so they are not a first step for a layer people launch from Steam. OMM and SER are
> retail. The programme is now the retail route first — our own BLAS from the title's inline triangles,
> with the node test lowered to `RayQuery` — and the clustered path becomes a later phase. The plan,
> its gate and its milestones are in [riptide-rt-programme.md](riptide-rt-programme.md).

**The problem.** Every public attempt translates the console BVH into a DXR BLAS/TLAS and re-fits it
per frame. RT roughly halves fps and needs hundreds of MB of arenas. Our own RT-on sessions cost
about 45 ms of the 70 ms GPU frame.

**Read the cost correctly.** The shaders already traverse; the expense is build/refit and the
SBT/hit-group/any-hit machinery, not traversal. That is why "translate the ray shaders better" has
failed repeatedly.

**Prototype (8–12 weeks).** One static district: cluster its BVH leaves into CLAS once, PTLAS with a
global partition for the static world and a per-frame partition for peds and cars, OMM built from
the title's alpha textures, inline `RayQuery` instead of per-material hit groups, and SER on the
divergent pass. Measure build vs trace separately in PIX.

**Payoff.** GPU 70 → 45–50 ms; 20 fps native, 30+ with DLSS at 1440p. **Risk** high: the API is
preview-era, and correctness (watertightness, alpha) is the hard part.

**Why nobody does it.** It is a month of work before the first frame that is not broken, and the
scene rewards switches.

## 3. A WDDM page-migration analogue

**The problem.** 3.3 GB of copies a frame, ~11 GB resident on a 12 GB card, and black loads under
pressure.

**What the Linux fork does and we cannot.** `lobomfz/VIctory-xmem` (**UNVERIFIED**, 2026-11-27,
5950X / 9070 XT / Wine 11.22) patches RADV so the title's memory *is* GPU memory at a
application-chosen address, migrating 64 KiB pages. WDDM owns the virtual address space and exposes
no such mapping, so there is no port.

**What changed.** D3D12 Tiled Resource Tier 4 (Agility 1.616, 2025) allows arrayed, full-mip
`64KB_UNDEFINED_SWIZZLE` reserved resources — the console's tile layout — with tile mapping on a copy
queue.

**Prototype (6–8 weeks).** Hook `XMemAlloc`/`Map`/`Unmap`; back each allocation with a reserved
resource and a 64 KiB tile pool; migrate on the copy queue; keep a system-memory shadow for CPU
reads.

**Payoff is not average fps**: it removes the copy traffic, buys 2–3 GB of headroom for road 2, and
fixes hitching. Expect 0–15 % average and a large 1 %-low gain. **Risk** high (fault storms,
corruption). Do not ship a kernel driver; that road is unshippable and is not taken here.

## 4. A real transient aliaser (the correct form of the render-target pool)

The pool we measured (PR #16) holds 884 MB and reuses 13 pieces, because our targets are long-lived.
An aliaser is a different thing: infer first/last use from the command stream, then overlap two
provably disjoint lifetimes with an exact `AliasingBarrier`.

**Prototype (2–4 weeks).** Capture one frame's create/destroy and first/last use, build intervals
offline, alias two targets, validate with the D3D12 debug layer and frame hashes. **Payoff**:
1–2 GB of peak, which is what road 3 also buys — take one of the two, not both. **Risk**
medium-high; a wrong barrier is corruption, not a crash.

## 5. Hard, and not worth it here

- **A kernel miniport / page-table driver** — technically the honest version of road 3, but unsigned,
  anti-cheat-visible, and a BSOD surface. Not shipped.
- **A Vulkan port on Windows** to get descriptor buffers — 6–12 months, and Windows Vulkan still sits
  on WDDM. SM 6.6 gets most of the win for a fraction of the work.
- **Full software BVH traversal** — already slower than the RT cores.
- **Rewriting the title's GI algorithm** — breaks content parity; a translator mirrors, it does not
  redesign the renderer.
- **Work graphs** — the title's command stream does not need them.

## Being ported now

- **`VICTORY_CONSTANTS_ONCE`** — a per-list, content-keyed memo for constant-buffer fills, from
  `ProjectLeonida/mandy` PR #2850. Their numbers: 71 % of 11,578 fills a frame collapse, frame
  −0.39 ms. Ours counts 11,676 constant records a frame. Small, safe, and it is the one slice our own
  cross-list cache explicitly gave up on.
- **Write-through placed views** (assessment) — from `lobomfz/VIctory-xmem`: copies land in the twin
  textures placed over the same memory, with per-subresource write tracking. This is the only idea
  aimed at the 71 % of table records that are placed views.

## Order

Descriptor collapse first, because it is two weeks, it is measurable, and it is a prerequisite for
anything that needs CPU headroom. Then the ray-tracing road, because it is the only one that moves
the *other* wall. Roads 3 and 4 are one decision, not two: pick whichever the next 12 GB session
says is hurting more.

## Where we sit against the field

| project | what it is | its RT path | reported | why it is not our answer |
|---|---|---|---|---|
| `readmet3xt-lab/foxhound` | our parent, NVIDIA/DLSS fork | DXR off by default | — | no RT work |
| `Marvisak/VIctory` | the parent loader/runtime | emulates the node test in DXIL | — | **blocked by DMCA 2026-12-01** |
| `ReTerryDavis/ReVIctory` | RDNA4 fork, 30 fps target | emulated BVH node test, ALU | 25–30 fps capped, ~15 fps RT, 16 GB, 9950X3D (**UNVERIFIED**) | 13.6 GB in use on a 12.5 GB budget; not reproducible on 12 GB |
| `lobomfz/VIctory-xmem` | Linux/RADV | — | ~44 fps at 1080p RT off (**UNVERIFIED**) | needs a driver patch; no WDDM analogue |
| `ProjectLeonida/mandy` | multi-runtime continuation | — | 16–18 fps at 1440p, 4060 Ti 16 GB (**UNVERIFIED**) | closest to us, still CPU-wall bound |
| `trustno1-coder/VIctory-NVIDIA` | Windows fork with in-place heap placement | DXR off by default | — | **blocked by DMCA 2026-12-01** |

The honest reading: we are not behind on the CPU side (deferred translation is already on), we are
behind on the GPU side, and the GPU side is now addressable because the API changed under us.

## Continuity

Upstream `Marvisak/VIctory`, `DexNom/VIctory` and `trustno1-coder/VIctory-NVIDIA` were blocked under a
DMCA notice on 2026-12-01 (HTTP 451, `github/dmca`, `2026-12-01-take-two-6.md`). Our fork's parent,
`readmet3xt-lab/foxhound`, is unaffected so far. Complete git bundles of every Riptide branch are kept
locally by the maintainer; nothing here is derived from game files, and there is no circumvention code
in this tree.
