# RT tooling: the offline M0/M1/M2a harness

Three examples carry the RT programme's measurements. They read a memory dump
and never launch the title; the only GPU work is a plain retail D3D12/DXR
device. The full reports are `docs/rt-m0-gate.md` and the 2026-12-02 entries in
`docs/riptide-journal.md`.

## The dump

The dump is **not in the repository** (it is title data and several GiB). A
diagnostics build writes one: set `VICTORY_MEMORY_DUMP` to an empty folder,
start the title, and create an empty file named `go` in that folder. Twelve
frames later the layer copies every arena out as `arena-<n>.bin` and writes
`pages.txt` (title page, arena, offset), which is the directory the examples
use. See the variable table in `docs/fork-ray-tracing.md`.

```text
cargo build --profile diag -p victory --features diagnostics
set VICTORY_MEMORY_DUMP=<folder>
```

All three examples take `<dump-dir>` as their first argument. The 2026-12-02
capture used below had 36,025 mapped pages, 37 arenas and 2.31 GiB. If the
argument is omitted, the examples fall back to the maintainer's local path; pass
it explicitly.

Build the tools:

```text
cargo build --release -p victory-shader -p victory-gpu --examples
```

## `arena_scan` - M0: are the triangles in the dump?

Finds version-6 structure headers, extracts the triangles rehydration left in
the element arrays, rebuilds a console-format tree and checks it against the
reference node test in `victory_shader::bvh`.

```text
cargo run --release -p victory-shader --example arena_scan -- <dump-dir>
cargo run --release -p victory-shader --example arena_scan -- <dump-dir> --header 0xcc7b80100
cargo run --release -p victory-shader --example arena_scan -- <dump-dir> --validate 0xcc7b80100 5000
```

Measured: **2,327,588 usable triangles** from 2,412 non-packed structures
(79.91 MiB of vertices), and **15,000 rays** (5,000 each on three structures)
with **0 mismatches** and observed relative `t` error 0. Gate verdict: yes.

## `blas_probe` - M1: does the static world fit?

Builds one compacted BLAS per extracted structure on retail DXR
(`PREFER_FAST_TRACE`), times build plus fence, and traces 1,000 `RayQuery` rays
per structure against the CPU oracle.

```text
cargo run --release -p victory-gpu --example blas_probe -- <dump-dir>
cargo run --release -p victory-gpu --example blas_probe -- <dump-dir> 0xc89000100 0xcc7b80100
```

Measured: **2,319,810 triangles in 2,196 built structures** (211 empty),
prebuild 143.22 MiB -> **compacted 65.47 MiB** (45.7 %), **1.48 s** for the
whole captured static world, 0 mismatches on 3,000 hardware rays.

## `rt_cost` and the M2a timing test - M2: what does traversal cost?

`rt_cost` extracts structure `0xc89000100`, builds a BLAS, traces 1,000,000
rays with `RayQuery`, and separately walks a rebuilt console-format tree on the
CPU. It writes the exact (ray, node) tests of a 20,000-ray sample to
`RT_COST_WORK` (default `%TEMP%\rt_cost_work.bin`, magic `RTCW`, version 1).

```text
cargo run --release -p victory-gpu --example rt_cost -- <dump-dir> 0xc89000100 1000000
```

The shader-side half is a test: it feeds those tests through the emitted DXIL,
compares every result dword against `victory_shader::bvh`, and times 10
dispatches with D3D12 timestamp queries. Each thread handles the work item its
**dispatch-wide** id names, so the `VICTORY_DISPATCH_THREAD_ID` switch must be
on. Without the switch or the work file the test says so and passes.

```powershell
$env:VICTORY_DISPATCH_THREAD_ID = "1"   # optional: $env:RT_COST_WORK = "<path>"
cargo test --release -p victory-shader --lib `
    m2_emulated_node_test_cost_on_the_traversal_workload -- --nocapture
```

Measured (RTX 5070, retail DXR): hardware 1,000,000 rays **0.124 ns/ray**
(0.1236 ms median); emulated emitted DXIL, 20,000-ray sample and
**1,065,424 node tests** (53.3 a ray), **11.54 ns/ray** - **93x** the full
hardware pass. All 1,065,424 tests matched the reference dword for dword.
