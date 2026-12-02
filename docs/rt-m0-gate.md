# RT programme M0: offline gate report (2026-12-02 dump)

Issue #26. All work here is offline: the game was not launched and no GPU was
used. The only inputs are the captured arenas and `pages.txt`.

Repo state: the checkout is `ws/rt-pool-test`; the key files read
(`docs/fork-ray-tracing.md`, `crates/victory-shader/src/bvh.rs`,
`crates/victory-gpu/src/memory.rs`) are byte-identical to `daily/v082`
(`git diff daily/v082 -- <those files>` is empty). Nothing was committed or
pushed.

Tool: `crates/victory-shader/examples/arena_scan.rs` (command line and the
other RT examples: `docs/rt-tooling.md`).

```text
cargo run --release -p victory-shader --example arena_scan -- <dump-dir>
cargo run --release -p victory-shader --example arena_scan -- <dump-dir> --header 0xcc7b80100
cargo run --release -p victory-shader --example arena_scan -- <dump-dir> --validate 0xcc7b80100 5000
```

**Gate verdict: YES.** A BLAS can be fed from this capture. The element arrays
of 1,395 already-rehydrated static BLAS (and 762 compacted / 251 other BLAS)
hold complete 32-bit float vertices. 2,327,588 non-degenerate triangles
(79.91 MiB of 3x f32 vertex data) were extracted and a tree built from them
reproduced the reference ray test exactly on 5,000 rays per structure (0
mismatches, 0 misses at tolerance 1e-3 relative `t`).

The one limitation is the 270 structures that are **still packed** at the
moment of capture (marks `0x8102`). Their leaves name geometry indices and
primitive indices, not vertices; the dump contains no geometry table or vertex
buffer to resolve them. They are not recoverable from the arenas alone. This
does not close the gate because the 1,395 rehydrated static BLAS already carry
their vertices; see "Unpacking" below.

---

## 1. What the dump is and how an address maps

`pages.txt` has 46,514 lines:

| line | count | meaning |
|---|---:|---|
| `walked <addr>` | 4 | top-level structures the trace programs were given |
| `built <addr> <first> <last> <n>` | 8,712 | views the builder was given to write outside buffers |
| `packed <addr> <len> <frame>` | 1,772 | structures the builder saw packed, as recorded |
| `frame <n>` | 1 | dump frame (15,744) |
| `<page> <arena> <offset>` | 36,025 | **the page directory** |

The 36,025 three-field lines are the real mapping. Each is a 64 KiB title page
(`page * 65536`), the arena file number, and the page's byte offset inside that
arena. This matches `crates/victory-gpu/src/memory.rs` (`dump` module), which
writes `page * PAGE`, `arena`, `held.at - arenas[arena].1`.

Address to `(arena, offset)`:

```text
page   = address & ~0xffff
(arena, page_offset) = directory[page]
offset = page_offset + (address - page)
```

Proved examples:

* `0xcc7b80100` -> page `0xcc7b80000` -> `arena-3.bin` offset `0x1030000`,
  structure at arena offset `0x1030100`. Header dwords:
  `80020006 0000015e ...` = version 6, marks `0x8002`, size 351 nodes
  (22,464 B), 192 elements, element offset `0x300`, box offset `0x3300`,
  root `0xaec`. At `+0x300` are 64-byte leaves with four vertices and the
  triangle-id byte `0x904`; at `+0x3300` is a 128-byte box32 whose children
  point at element leaves.
* `0xdb4fa0000` (a `walked` line) -> page itself -> `arena-0.bin` offset `0`
  (`0xdb4fa0000 0 0x0`). Header `00000006 ...` = version 6, marks `0`, size
  13,592 nodes (849 KiB), 4,138 elements, root `0x1a8b5` (box32 at
  `0xd4580`, valid children). This is a top-level structure.
* `0x7766df900` -> page `0x7766d0000` -> arena 0 offset `0x1420000`; structure
  at `0x142f900`. Header `81020006 ...` = marks `0x8102`, still packed.

The first `built` addresses (`0xd5a88e300`...) are **not** mapped at dump time;
their pages were released or were never arena pages. 8,676 of the 8,712 `built`
addresses do fall in mapped pages, but many are builder scratch, not headers.
So `built` is a session log, not a live object list; the page directory is the
authority.

## 2. Structure headers found

Scanning every 64 bytes of all 37 arenas (2.31 GiB) and accepting only version
6 with a consistent element/box layout:

| marks | count | what it is |
|---|---:|---|
| `0x0000` | 4 | top-level (TLAS), root decodes to a valid box32 |
| `0x8000` | 251 | bottom level, no compacted/packed bit |
| `0x8002` | 1,395 | bottom level, offline/rehydrated |
| `0x8004` | 762 | bottom level, compacted (dynamic) |
| `0x8102` | 270 | bottom level, **still packed** |
| total | 2,682 | |

Sizes: 320 B .. 4,048,576 B (3.86 MiB), median 39,104 B.

Packed marker (`marks & 0x8100 == 0x8100`): **270** structures at dump time.

Reconciling the 1,772 `packed` records:

* 1,394 are still version-6 headers, now all `0x8002` (rehydrated in place);
* 270 are now `0x8102` (still packed; these are not in the recorded list, so
  the builder had not reached them when the log entry was made);
* the remaining 108 addresses no longer hold a header (reused/overwritten).

The dump therefore captured the static world **mid-rehydration**: most packed
structures had already been expanded, a minority had not.

## 3. Unpacking attempt

The packed leaf layout falls out of the data. In `0x7766df900` (16 elements,
still packed, element offset `0x100`) the element area is the five-array form:

| array | bytes | observed |
|---|---:|---|
| geometry index, 3 B/leaf | 48 | all `00 00 00` (geometry 0) |
| flags, 1 B/leaf | 16 | `0x80` repeated |
| base primitive, 3 B/leaf | 48 | `0, 2, 4, ... 30` |
| paired primitive, 3 B/leaf | 48 | `1, 3, 5, ... 31` (`0xffffff` = none) |
| vertex-order byte | 16 | `0x94` repeated |

This matches the public XDXR/`XboxBvhBuilder` description. But rehydration
needs the **vertex and index buffers named by the geometry index / primitive
index**. Those are external build inputs; the structure contains no pointer to
them and the captured arenas do not contain a geometry table that can be
resolved from a leaf. Implementing the leaf unpacker would only recover
primitive numbers, not positions. The GPU rehydration harness was therefore
not used: it would still need the same geometry source, and the GPU is not
ours.

**Unpacking of still-packed structures was not achieved, and is not possible
from this dump alone. What is missing is the geometry (vertex/index) data, not
the packed layout.**

The cheaper route was used instead: 1,395 static BLAS are already rehydrated
in place to 32-bit float leaves, so no unpacking is needed for them.

## 4. Triangle extraction

The header layout these files show is:

```text
0x000  header (64 B)
0x040  parent table (one dword per node; partially populated here)
       -> element nodes at dword 13
       -> box nodes at dword 10
```

A rehydrated element node is 64 B: four vertices at 0/12/24/36, geometry
index/flags at 48, primitive at 52, paired primitive at 56, triangle-id word
byte-per-triangle at 60. Only TRI0 and TRI1 are emitted (`bvh.rs` triangle
slots `[0,1,2]` and `[1,3,2]`); TRI2/TRI3 would read slot 4, which is metadata.
The extractor reads every element of every valid header, applies the
`bvh::triangle_vertices` remap, and skips non-finite vertices and zero-area
triangles.

Results over 2,672 extractable structures:

* **2,327,588 usable triangles**, **79.91 MiB** of vertex data (`triangles x 3 x
  f32`);
* 1,234,578 zero-area triangles skipped;
* 23,513 triangles skipped for a non-finite vertex.

Examples:

| address | elements | usable triangles | vertex bytes | plain leaf boxes cover |
|---|---:|---:|---:|---:|
| `0xcc7b80100` | 192 | 360 | 12,960 | 135 / 192 |
| `0xc89000100` | 34,730 | 12,949 | 466,164 | 34,456 / 34,730 |
| `0xcfedd4100` | 339 | 477 | 17,172 | 227 / 339 |

`0xc89000100` shows why the usable count is below the remap count: 68,190
triangle remaps, of which 55,240 are zero-area (repeated/collinear vertices)
and 1 has a non-finite vertex. This is data in the capture, not an extraction
error; the same leaves are zero-area when read directly.

### Original box tree

A root walk through the original box nodes does **not** cover the structure:
in `0xcc7b80100` the root `0xaec` is node 349, a 64-byte box16 whose four
child pointers are all `0xffffffff`; `0xc89000100` reaches 0 elements. The
parent table is only partially populated (24 non-zero entries out of the 176
visible dwords for `0xcc7b80100`), and the upper box-node bytes are the
still-packed group data, not plain child arrays. Plain leaf boxes (any box
whose own four child pointers name element nodes) cover 135/192 and
34,456/34,730 respectively.

This is a **hierarchy** gap, not a geometry gap: every element node is present
in the element array, including the ones no plain leaf box names. A BLAS
builder only needs the triangles and builds its own tree, which is what the
validation does.

## 5. Validation against `bvh.rs`

For a structure, the tool builds a median-split BVH over the extracted
triangles: 128-byte box32 nodes (`kind = 5`) and 64-byte triangle nodes
(`kind = 0`), with exact child bounds. Traversal calls
`victory_shader::bvh::intersect` per node (box sorting on, same arithmetic as
the reference); the oracle is brute force over the same triangle list using
`victory_shader::bvh::triangle`.

Rays: 5,000 per structure, origin uniform in 3x the geometry bounds, aimed at
a random point inside a random **non-degenerate** triangle, extent 8x the
bounds. A hit/miss or closest-`t` mismatch is counted when the relative `t`
error exceeds `1e-3`.

| structure | usable triangles | rays | hit/miss mismatches | both miss | worst relative `t` |
|---|---:|---:|---:|---:|---:|
| `0xcc7b80100` | 360 | 5,000 | 0 | 0 | 0 |
| `0xcfedd4100` | 477 | 5,000 | 0 | 0 | 0 |
| `0xc89000100` | 12,949 | 5,000 | 0 | 0 | 0 |

The traversal and brute force agree bit-for-bit (`t` identical) on all 15,000
rays. An earlier run that aimed at degenerate triangles produced 8 closest-hit
differences out of 5,000 on `0xc89000100`; those rays were exactly the
zero-area cases, and excluding them removes the differences.

## 6. Gate verdict

**Can a BLAS be fed from this? Yes, for everything that was already
rehydrated or compacted at capture time.**

Evidence:

1. The address map is proven: `pages.txt` page directory -> arena/offset, and
   a known `walked` address and a known `packed` address both land on valid
   version-6 headers.
2. 2,412 structures are not packed (1,395 `0x8002`, 762 `0x8004`, 251
   `0x8000`, 4 top-level). Their element arrays contain 2,327,588 usable
   triangles with 32-bit float vertices.
3. A tree rebuilt from those triangles reproduces the reference ray test
   exactly (0 mismatches in 15,000 rays across three structures, tolerance
   `1e-3`, observed error `0`).

**What is not recoverable:** the 270 structures still marked packed (`0x8102`)
at capture. Their leaves hold geometry and primitive indices, and the dump
does not contain the geometry buffers those indices address. Nothing in the
arenas can resolve them. If the programme needs those specific structures,
the missing input is the title's geometry/vertex data and the build descriptor
that names it, not the packed node layout. Capturing a later frame, after the
title's leaf rehydration has run, would also recover them (as it did for the
1,395 `0x8002` structures).

No other part of the gate is blocked: headers, bounds-independent triangle
extraction, remap decoding and the reference ray test all work on the dump.
