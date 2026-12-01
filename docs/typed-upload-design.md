# Typed upload: what a texture copy can skip

Status: design spike (W7 / the copy-model question), no code. The acceptance for this step
is this written invariant, the failure modes, and a one-file prototype plan that can be
measured; not a performance claim.

## The invariant

Title memory is the source of truth. A host GPU resource is a cache of it, and a staging
buffer is a way to write that cache. A copy is justified only when the consumer cannot
address the producer's memory, or when a stable snapshot is required. "We have always copied
the whole texture" is not a justification.

Two consequences follow:

1. The GPU resource cannot be removed; a title address is not a D3D12 resource address.
2. Most of the copy cost is not "copy vs no copy", but **how much of the texture is copied
   for the pages that changed**, and which levels, planes and views are copied at all.

## What cannot be done here: importing title memory

D3D12 placed and reserved resources are backed by a device heap (`CreateHeap` /
`CreatePlacedResource` / `CreateReservedResource`). A title address is CPU-mapped memory
with the runtime's own protections (`CreateFileMapping2`/`VirtualProtect`/remaps, write
watching or read-only guards). There is no D3D12 call that samples an arbitrary host virtual
address, and no supported way to hand the runtime's mapping to the device as a heap. BAR
mapping of the whole title allocation is not available either.

So the design does not attempt an import. It reduces the copies that bridge the two address
spaces.

## The chain today (texture.rs)

For a texture the title writes (streamed pages, layout-library copies, movie frames, glyph
atlases):

1. The title writes its tiled memory; the write watch or the guards mark 4 KiB/64 KiB pages
   ([`texture.rs`](../../crates/victory-gpu/src/texture.rs) module comment).
2. A submission that samples the texture detiles it into a staging buffer and copies the
   staging buffer into the host texture. Today a change detiles the **whole texture**, not
   the pages that changed (the `shortcut:` note in the module comment). Only plane 0 is
   uploaded; every mip and array slice of it.
3. Only textures read through descriptor tables are brought up to date; a texture read
   through a directly indexed view is not known per draw.
4. `VICTORY_PLANE_SAME` already leaves a linear video plane out when its memory is the same
   as the last asking. That is the first typed upload, and its numbers are the shape of the
   win: a fifth of the submitting thread's samples were in `fill_plane`, and a frame line had
   19 ms and 25 MB of textures.

The host texture is a GPU resource; the staging buffer is CPU-visible. The removable copy is
the **whole-texture detile/upload**, not the GPU resource.

## What "typed" means

Typed means: use the texture's format and layout to turn the changed pages into the smallest
set of subresource regions that covers them, and copy those.

- **Linear textures** (movie planes, glyph atlases with a linear layout): a changed page is a
  row range. Copy the rows, respecting row pitch and the destination footprint.
- **Block-compressed textures** (BC1/3/4/5/7): a changed page covers 4x4-texel blocks; round
  the rectangle to block boundaries and detile only those blocks.
- **Tiled console layouts**: the page-to-texel mapping is the layout's; use the layout's
  block/slice mapping to produce a destination rectangle per changed page. If the mapping
  cannot be expressed as a rectangle for the host's row-major copy, fall back to the whole
  texture for that texture, not for every texture.
- **Mips and slices**: a change in one mip/slice copies that level only; a level the title
  cannot read yet (`crate::tiles`, levels on demand) is not copied.
- **Planes**: plane 0 only, as today, unless a view of another plane is sampled.

## Smallest prototype (one file, one switch)

`VICTORY_TYPED_UPLOAD=1` (off by default), in `texture.rs`:

1. Take the changed page set the write watch already produces.
2. Keep a per-texture, per-level table from a page to the level and rectangle it covers; build
   it once per texture (format + layout + dimensions), not per frame.
3. For a changed page set whose rectangles cover less than the whole level, detile and upload
   those rectangles into the staging buffer at their footprints and record
   `CopyTextureRegion` for each. Otherwise use today's whole-texture path.
4. Restrict the prototype to **single-mip, single-slice, non-MSAA, non-depth** textures,
   linear and BC only; other textures take today's path. This keeps the first measurement
   honest and the fallback total.
5. Count bytes uploaded and rectangles copied, and say them on the frame line.

The host texture, views and cache keys do not change. No shader translation change.

## Invariants the prototype must preserve

- A texel the title wrote since the last upload is covered by a copied rectangle.
- A texel the title did not write may be stale; a draw that reads it must not see a promise
  the layer cannot keep. If the changed page set is not exact (a write the watch missed, a
  direct-index view, a remap), the whole texture is the safe answer.
- The staging buffer's layout and footprints are the host texture's; a partial copy must not
  write outside its subresource's footprint.
- The upload is recorded before the list that samples it runs; the fence/ring rules stay as
  they are.
- No new CPU-visible copy of title memory is introduced.

## Failure modes

- **Tiled page to texel mapping**: a 64 KiB page may straddle mips or array slices; the table
  must cut at the subresource boundary or fall back.
- **BC alignment**: a rectangle that is not 4x4-aligned either reads outside the block or
  misses texels; round out, never in.
- **sRGB/typeless/format views**: the resource format and the view format differ; the
  rectangle is in the resource's texels, not the view's.
- **MSAA**: a partial copy of a multisample surface is not a rectangle of samples; keep the
  whole-texture fallback.
- **Depth/stencil and extra planes**: only plane 0 today; a typed upload must not start
  copying a plane a view does not read.
- **Directly indexed views**: they are not known per draw; without a whole-texture fallback,
  typed upload would promise less than the shader may read.
- **Write watch misses**: a `memcpy`/loop or a remap the watch did not see leaves a stale
  rectangle. The hash/guard path must still invalidate the whole texture.
- **Levels on demand**: a level that is not there must not be "copied as zeros" and cached as
  if it were real.
- **Staging cost**: one `CopyTextureRegion` per dirty page can cost more than one whole-level
  copy; merge adjacent rectangles before recording.

## Measurement

Same save, route and time of day as `docs/measurements.md`; `tools/measure.ps1` for the table.

- median and p10 fps; preparing split (textures, staging, copies);
- room line in use, and the texture/staging bytes;
- new counters: bytes uploaded, rectangles, whole-texture fallbacks;
- a 10-minute session with no black texture and no missing pass;
- A/B with the switch off on the same scene; a delta under 15 % is noise.

The expected win is not fps on a CPU-bound scene; it is fewer bytes copied, less staging
memory and a lower room line. If the room line does not move, the typed path is not worth a
switch.

## Non-goals

- Importing title memory as a placed/tiled resource (not possible through D3D12 as used
  here).
- Removing the host GPU texture.
- Rewriting buffer copies (`shadow.rs`); this is about texture uploads.
- Typed upload for views the layer cannot name without a whole-texture fallback.
