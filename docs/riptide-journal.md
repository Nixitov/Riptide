# Riptide ΓÇö working journal

Kept so nothing is re-researched. Append, don't rewrite. Each entry: what we
saw, what caused it, what fixed it, and how to spot it next time.

## Project state and rules

- **Project:** Riptide ΓÇö a fork of `readmet3xt-lab/foxhound` (base
  `v0.2.0-pre.5`, `7c53527`), which is built on `Marvisak/VIctory`.
- **Repo (local):** `VIctory-research\repos\foxhound-polish`. Branches:
  `pre5`, `branding` (README), `perf/dynamic-wait` (inert port, local only).
- **GitHub:** `Nixitov/Riptide`. **Rule: nothing is pushed before the user
  tests it.** Only the README has been pushed.
- **Machine:** RTX 5070 12 GB, Win 11, 1080p out / 720p internal, DLSS Quality
  + Frame Generation, Series S profile.
- **Launchers:** `play-gta.ps1` (frozen shipped), `play-gta-pre5.ps1`,
  `play-gta-dynwait.ps1`, `play-gta-lowcopy.ps1`. Each has its own prepare stamp;
  caches live under `%LOCALAPPDATA%\victory\<build>`.
- **Save:** `%LOCALAPPDATA%\victory\foxhound-polish\data`. The Polish/experimental
  builds use a copy so the frozen build's save cannot be corrupted. Sync it with
  robocopy when moving between builds.
- **Prepare** = `victory shaders` (2ΓÇô4 min, or seconds when warm) then
  `victory warm` (about 16 min for ~88k pipelines). A new cache directory needs
  **three** files copied from an older cache before `warm` can work:
  `known-pipelines.bin`, `known-shaders.bin`, `early-pipelines.txt`.
  Without `known-shaders.bin` warm prints `N to make` and then `0 made`,
  exit 0 ΓÇö a silent no-op.

## Measured baseline (pre.5, this machine, same save)

| Scene | fps | Notes |
|---|---|---|
| Menu | 30.0 | 97 draws, GPU idle |
| World driving, >=2k draws | median **20.9** (2.8ΓÇô30.3) | 90 samples |
| Heavy >=6k draws | median **18.9** | 42 samples |
| 5,902 draws | 27.1 | 36.9 ms: copies 11.7 ms/49.6 MB, copy-back 6.7 ms, GPU 0.0 |
| 9,602 draws | 14.0 | 71.4 ms: copies 19.7 ms/77 MB, GPU 2.5 |

The frame is single-thread bound; the GPU is idle. Copy throughput is
~4.2 MB/ms, so the cost follows the bytes the title changes, which follows the
draw count.

## Bug journal

### 1. `0xC0000005`, write to address 0, in a game worker thread
- **Symptom:** prologue loads, goes black, crashes ~51ΓÇô95 s in. Two dumps at the
  same offset (`victory-image-*.dll + 0x23cf683`), preceded by
  `0x80000003` breakpoint in `nvgpucomp64.dll`. No TDR, no Windows error event.
- **Cause:** our hand-ported **compute-pipeline wait** (`VICTORY_PIPELINE_COMPUTE_WAIT`,
  fxceless #1312). Builds with it crashed; the same build without it did not.
- **Fix:** do not carry that patch. pre.5 does not have it and is stable.
- **Detect:** `grep "unhandled exception"` in the log; dump at the same image
  offset twice = deterministic. `0x80000003` in `nvgpucomp64.dll` first is the
  tell.
- **Note:** the dump files land in `%LOCALAPPDATA%\victory\<build>\data\7952987A\temp`.

### 2. Stale/blocky frames: stair-stepped dark blocks on water and skin
- **Symptom:** big rectangular blocks that keep old content.
- **Cause:** VRAM exhaustion ΓÇö Streamline logs `Exceeded VRAM budget` and
  `the output keeps what it had`, so the upscale is skipped and the frame keeps
  stale pixels. FG also turns off (`code=39 out of VRAM`).
- **Fix:** remove VRAM-hungry switches. `VICTORY_RIPE_BLOCKS=12` (+768 MB) and
  `VICTORY_CARD_ROOM_FOR_TARGETS_MB=512` (too little reserved for targets) both
  caused it. Shipped config: `RIPE_BLOCKS=0`, no `CARD_ROOM` override. pre.5
  halves the Series S reserve itself.
- **Detect:** count `Exceeded VRAM budget` per session (want 0 in play; a few in
  a 10-second load window is tolerable).

### 3. "14 fps, but stable" ΓÇö it is the scene, not a cap
- **Symptom:** 14 fps feels like a limit.
- **Cause:** 8,000ΓÇô9,600 draws/frame in the dense open world; 14 fps at 71 ms.
  The same build does 27ΓÇô30 fps at 4,000ΓÇô6,000 draws.
- **Detect:** the frame line prints `N draws/frame`. Compare at matched draws.

### 4. First minutes are terrible (2ΓÇô3 fps)
- **Symptom:** after loading, everything stutters, then settles.
- **Cause:** first-visit pipeline compilation and streaming;
  `VICTORY_FIRST_HOLD` keeps the last picture. Also 121 VRAM warnings inside a
  10-second window at load.
- **Not fixed.** Mitigations: pipeline book + warm; `VICTORY_FIRST_HOLD`.

### 5. `victory warm` silently does nothing
- **Symptom:** "Compiling the pipelinesΓÇª" then `0 made in N s`, stamp written.
- **Cause:** missing `known-shaders.bin` (or the other two book files) in the
  cache's `pipelines` directory.
- **Fix:** copy all three; the launcher now re-asks `warm --limit 0` and only
  stamps if it answers `0 to make`.
- **Detect:** `warm-done.txt` empty after a warm that claimed to run.

### 6. The sky/cloud squares and flickering water tiles
- **Cause:** the cloud pass's tile sort (about 1 tile in 11 lost) and the
  wave64-on-32-lane group barrier inside a loop; out-of-bounds LDS.
- **Fix:** upstream `454ffea` (reflections/water) and pre.2/pre.5
  (`LDS_LOOP_ATOMICS`, `LDS_BOUNDS`). In our base already.
- **Detect:** `does not translate` lines; visual: clear sky after a cutscene.

### 7. Violet/magenta papers, irises, vegetation
- **Cause:** magenta probe leftovers surviving the ambient raise, and the
  screen-probe activation pass being skipped.
- **Fix:** the violet filter (NVIDIA `826ba15`, also in pre.2+) and
  `VICTORY_ACTIVATE_RAYS=1`.
- **Detect:** `no stand-in for the indirect light` in the log.

### 8. `VICTORY_DYNAMIC_WAIT` did nothing (and that is fine)
- **Symptom:** ported the stall fix; no change.
- **Cause:** our host heap has 262,144 dynamic slots and never exhausts them ΓÇö
  the log line reads `0.00 draws found none`, 83kΓÇô134k free.
- **Meaning:** the 19.7 ms stall needs a configuration with far fewer slots.
  Keep the port off; do not claim it.

### 9. The 78ΓÇô298 "dropped draws" are not a bug
- `0x218`/`0x1c8` are `DeserializeCompute/GraphicsPipelineStateX` ΓÇö the title
  offering precompiled *console* pipelines. Declining is correct; it rebuilds.
- The 198 "container without a program" are geometry-stage halves of one
  voxelization pass; no title pipeline has a GS/HS/DS stage.

### 10. Launchers that silently differ from the build
- The repo's own `scripts/play-foxhound.ps1` and `Play-VIctory.cmd` still set
  `NO_WAIT=1` / `LEVELS_ON_DEMAND=1`. Do not launch through them.

## Decision log

- Own upscaler at 0.70 and 810p+ are dead ends (title breakpoint / FSR4 gates).
- DLSS Quality + FG at 720p internal is the path: 29ΓÇô31 fps in light scenes.
- Do not port: compute-wait (crash), thread tickets without a proper A/B,
  wave pairs until the crash question is settled, `TEXTURE_NO_WAIT=1`.
- Keep: `TEXTURE_NO_WAIT=0`, `CATCHUP=1`, `ACTIVATE_RAYS=1`, `PAGE_WRITES=2`,
  `AMBIENT_MOST=2`, `HELPER_PRIORITY=1`, `RIPE_BLOCKS=0`.

## Second audit (2026-11-28, quality + stability)

### Corrections to earlier notes
- **`0.0 on the GPU` is not a GPU measurement on Series S.** Every Series S
  build reads 0ΓÇô2 ms there while `the card's clock` says 60ΓÇô80 % of the frame
  has our work queued. Use the card-clock line, not that field.
- **The 121 VRAM warnings are pool fragmentation, not the target reserve.**
  At the burst the pool had 11,069 MB committed of 11,175 MB while only
  9,748 MB was held: ~1.3 GB of free space *inside* 64 MB blocks. DLSS asked
  for a few hundred MB, found 106 MB free, failed. The 1,536 MB "for targets"
  reserve reads 0 because the title's own targets (~1.9 GB at 720p) consumed it.
- **Our launchers are missing two switches pre.5 ships in its own script:**
  `VICTORY_PASSES_HOT=1` and `VICTORY_TEXSPK_PASS_MS=8`. Texture pass costs
  840ΓÇô1,243 ms per 5 s (Γëê10 ms/frame) and helpers wake late. Upstream measured
  26.8 ΓåÆ 31.3 fps and worst frame 525 ΓåÆ 145 ms.
- **`VICTORY_FIRST_HOLD` is inert on a warm start**: it is gated on
  `cold_start()`, false when the pipeline library loaded. A 1,376-PSO burst gave
  469 ms frames and no hold line.
- **A constant 14.0 fps is a limiter**, not load (upstream #20): check
  `VICTORY_FRAME_INTERVAL_MS`, NVIDIA Max Frame Rate, or the NVIDIA app's DLSS
  Override. Our logs vary with draws, so not us ΓÇö but check the app anyway.

### New bug entries

### 11. VRAM squeeze at scene loads (121 warnings in 11 s)
- **Fix candidates:** `VICTORY_TEXTURE_ROOM_PERCENT=86` (real headroom; then 88)
  or pre-allocating DLSS at startup (proper, code). Not `CARD_ROOM_MB` /
  `_SETTLE_MS` ΓÇö targets already eat that reserve at 720p.
- **Detect:** count `Exceeded VRAM budget`; the first
  `textures made in the PC's memory` is the squeeze.

### 12. First-visit compile burst
- 469.7 ms frame, 1,434 draws dropped, 1,376 PSOs being made, ~90 s of 280 ms
  frames. A never-seen area cannot be smooth; options are extending the hold
  (capped) or pre-creating the early list in-process.
- **Detect:** `N being made` in the frame line; next run should show the library
  loaded and no burst.

### 13ΓÇô15. DLSS/FG facts
- `jitter=[0,0]` is the title's value (`FfxFsr2DispatchDescription`); we cannot
  create jitter without also offsetting the title's projection.
- FG's camera is fabricated: projection from FOV, `camera_pos=[0,0,0]`,
  `clip_to_prev_clip=identity`. Misplaced geometry on turns is expected.
  Cheapest first step: find the scene's projection/view in a RenderDoc capture
  (m11 Γëê 1/tan(fov/2)), then `clip_to_prev_clip = P┬╖V_now ┬╖ (P┬╖V_prev)Γü╗┬╣`.

### 16ΓÇô19. Smaller items
- 198 `texture picked by index changed after its upload` per session: silent
  write, self-corrects; watch if it grows with visible flicker.
- 5 compute programs still have no wave32 form; mostly dormant (1 dropped
  dispatch/session). Do not chase the water boxes here first.
- 43.7 GB of texture uploads in 13 min (684,970 uploads, 71,386 passed over
  unmapped): thrash vs title streaming unresolved.

### 20ΓÇô21. Already fixed, do not re-research
- Eviction slowing over a session: fixed in pre.4 (`let_go_idle` stamp).
- Guard-lock waits: pre.5 defaults `FAULT_UNLOCKED=1`; our log shows 0 ms.
  Do not port `PORT_GUARD` blind.

### Next experiments, in order
1. `VICTORY_PASSES_HOT=1` + `VICTORY_TEXSPK_PASS_MS=8` ΓÇö 10 min, no risk.
2. `VICTORY_TEXTURE_ROOM_PERCENT=86` ΓÇö 10 min, then 88; prove with
   `Exceeded VRAM budget = 0`.
3. Open-water boxes: four screenshots, same spot ΓÇö baseline;
   `AMBIENT_SPECULAR=0`; `LOOPS_WAVE=2` + `WAVE_WHY=1`; `LEAVE_OUT=02384a60ΓÇª`
   only. Whichever changes the box names the pass.
4. Then the refresh cost: 19.3 ms of a 50.9 ms frame at 8,864 draws, 8,290 of
   9,705 ranges copying nothing ΓÇö a per-64 KiB-block last-write summary is the
   structural fix (1ΓÇô2 days).
5. Copy volume: 23.1 ms / 87.4 MB at 8,864 draws, 3.8 MB/ms ΓÇö profile the
   busiest ranges before cutting anything.


### Result: room percent 86 (2026-11-28, 14-minute session)
- Exceeded VRAM budget: **0** (was 5,829 in the 35-minute lowcopy session, 121 in the first pre.5 run).
- Textures in PC memory: 807 lines (was 1,935).
- fps: heavy >=6k median **18.9** (11.5-25.9), world 2-6k **26.0**, menu 30.
- Queue: 9,579 MB in use, 803 free, 86 % of budget, as designed.
- Longest frame 211.6 ms (a 4.7 fps line).
- **Keep VICTORY_TEXTURE_ROOM_PERCENT=86.**

### Result: refresh fast path (reffast, 2026-11-28)
- Texture pass: **763 -> 477 ms per 5 s (-37 %)**, which is the mechanism working.
- Steady state, compile frames (eing made > 0) excluded, same draws:
  2-5k 26.7 -> 30.0; 5-7k 21.5 -> 22.2; 7-9k 18.7 -> 19.7; 9k+ 15.4 -> 14.2 (noise).
- The apparent 6-8k collapse was first-visit pipeline compiles: 1,442 pipelines
  being made, 3.5 fps for ~30 s, then recovery. **Never bucket A/B without
  excluding eing made > 0.**
- Watch changed after its upload (142 -> 200 between sessions): if it grows
  with a visible stale texture, the fast path is skipping a dirty page.
- Verdict: keep as a candidate, small win, no regression. Not pushed.

### GPU-only copyback (maren VICTORY_GPU_ONLY_COPYBACK): rejected, not portable
- **What it is:** promote a large card buffer to GPU-only when the title never
  touches it on the CPU; demote (sticky) on a CPU read or upload. Mode 1 by
  uploads, mode 2 by disjoint pieces.
- **Why it cannot be ported:** our shadow model has **no CPU-read hook**. The
  feature needs to know when the title reads bytes the GPU wrote
  (
ote_cpu_read/gpu_only_note_fetched in maren's host.rs). Our tree has
  zero occurrences of 
ote_cpu_read, 
ote_fetched, gpu_only; the title
  reads title memory directly through data pointers, and the copy-back *is*
  the sync. Skipping it would serve stale bytes with no detection.
- **Size/shape:** maren's shadow.rs is 7,436 lines against our 5,801, with a
  different Card/staging/read model; this is a redesign, not a port.
- **Consequence:** the 87 MB / 23 ms copy-back at 9k+ draws is **not**
  removable by promotion. The only safe reductions are memory-type based
  (VICTORY_WC_NO_BACK, already on) or knowing which buffers the title never
  reads, which we cannot observe.
- **Instead:** VICTORY_FILL_TITLE=1 (documented 30 ms wait in a 130 ms frame;
  peppa measured -11 ms mean), launcher play-gta-fill.ps1 ready. Risk: a
  constant a flight really writes can be read one flight stale.

### One launcher, one Steam option (2026-11-28)
- C:\Users\Nix\Desktop\play-riptide.ps1 is now the only launcher, and the
  permanent Steam target:
  -NoProfile -ExecutionPolicy Bypass -File "C:\Users\Nix\Desktop\play-riptide.ps1"
- The build and switches come from a profile name in
  %LOCALAPPDATA%\victory\riptide\profile.txt, so Steam never changes again.
  Chooser: desktop Riptide profile.cmd (tools\riptide-profile.ps1).
- Profiles: est (victory-pre5.exe, the measured set), 
effast, ill
  (+VICTORY_FILL_TITLE=1), 
effast-fill. One shared cache and save copy, a
  per-profile prepare stamp, so switching never re-prepares a prepared build.
- -Show prints what would run; -ListProfiles shows readiness; -Use x
  overrides for one launch. The window title carries the profile.
- Play-tests stay human (user chose this): I build and instrument, the user
  plays. No unattended game runs.

### Where the frame actually goes (2026-11-28, log 180607, 264 joined samples)
Steady frames only (eing made = 0), each frame line joined to that second's
card-clock line:

| draws | frame | card busy | card idle while WE work |
|---|---|---|---|
| 2-4k | 34.2 | 54 % | 13.2 ms (39 %) |
| 4-6k | 36.3 | 67 % | 10.2 ms (28 %) |
| 6-8k | 75.5 | 47 % | 11.7 ms (16 %) |
| 8-10k | 87.7 | 46 % | 19.8 ms (23 %) |
| 10-12k | 133.8 | 37 % | 23.0 ms (17 %) |

- **The GPU is not the bottleneck at high draws.** At 8k+ the card sits with an
  empty queue 20-26 ms of every frame *while our submitting thread prepares*.
  That is dead GPU time, and it is the single clearest statement of the problem.
- Broken down at 10k+: frame 77.9, preparing 41.9 (copies 24.0, other 10.5,
  copy-back 5.1, textures 2.4), and ~36 ms outside preparing (title threads
  and the 30 fps cap in light scenes).
- So the frame is CPU-bound; removing CPU ms is a direct ms off the frame until
  the GPU work (~40 ms at 8k+) becomes the limit. Ceiling if the CPU side were
  free: ~40-50 ms = 20-25 fps at 9k+, against 12-14 today.
- Consequence: every big item below is judged by "does it remove CPU ms from
  prepare", and the four investigations (lazy upload, in-place, copy
  throughput, texture thrash) all target exactly that.

### Finding: the 43.7 GB of texture uploads is mostly legitimate streaming
Investigated read-only; cites are in the audit, not repeated here.
- Counters: HEAP_TEXTURES / HEAP_TEXTURE_BYTES are incremented once per
  uploaded slot at draw.rs:3665, and the byte value is the whole span from the
  first held level (	exture.rs:1913), so k partial arrivals of one texture
  count k x span. 71,386 "passed over unmapped" is a retry count, not textures:
  ~400-500 placed-heap slots briefly away, each looked at ~150 times.
- 43.7 GB in 13 min is **~56 MB/s**, far under the 96 MiB/frame staging budget.
  Bandwidth is not the problem; the cost is the pass's CPU work per slot.
- Real findable waste: several descriptor slots can share one host texture and
  each re-stages and re-uploads it in the same pass (unstage at draw.rs:3656).
  No counter sees this today.
- Expected: 1-5 ms/frame if repeats are 20-50 %. Not the game-changer; do not
  prioritise over the copy stage.
- Cheapest measurement, no code: VICTORY_CARD_ACCOUNTING=1 and compare
  (LISTED + AHEAD) - (SERVED[0]+SERVED[3]) per frame in the 5-second queue line;
  then VICTORY_TEXTURE_SWEEP=0 to test eviction churn separately (that churn
  shows in copystat "texture uploads recorded", not in HEAP_TEXTURES).

### Finding: in-place (zero-copy) exists but is OFF by default
place: Option<(ID3D12Heap, u64)> at shadow.rs:102-107, decided at shadow.rs:5419-5429
(buffers) and 5756-5763 (windows outside buffers).
- **Default is nothing placed.** VICTORY_INPLACE defaults to 0 (inplace.rs:65-90);
  VICTORY_PORT_CONSTANTS defaults off (port.rs:75-79). With
  VICTORY_PORT_CONSTANTS=1 the title's big 32-bit graphics-heap buffers go in
  place; VICTORY_INPLACE=2 places private-memory buffers (except ig ones).
- The heap is opened on a view **we** map of the same section
  (OpenExistingHeapFromAddress1, inplace.rs:235-245), not on the title's views,
  so the title stays free to remap its own.
- When placed, shadow.rs:3424 (gpu_writes), 3474 (writing), 3592 (copy_back) and
  4118 (update) all return early: no refresh, no snapshot, no compare, no copy-back.
  The 174 MB constants/skinning span is the known target: "17 MB a frame in ~600
  pieces" (port.rs:14-24).
- **Limits:** cannot touch the title's own copies (a placed destination is refused
  at host/place.rs:205 and falls back to CPU - can add work); textures and tiled
  resources are not eligible; private-route pages are pinned with no VirtualFree
  hook; incompatible with LATE_WAIT/relay.
- **Risk to measure:** card copies took heavy passes from 42 ms to 0.19 ms
  (shadow.rs:180-187). Placing that span trades CPU copy ms for PCIe reads - on a
  card that is 46 % busy at high draws this may be free, or may not.
- **Two zero-code experiments ready:** VICTORY_INPLACE_PROBE=1 prints, per live
  buffer/window, the bytes eligible by kind (inplace.rs:1164-1200); then
  VICTORY_PORT_CONSTANTS=1 in a 10-minute same-save run compared on copies ΓÇª ms
  ΓÇª MB, card-idle and fps at matched draws. Expectation: 5-15 ms off the refresh
  half of 24.6 ms, if the eligible span is the big one.

### Finding: lazy upload is already the design; do not rebuild it
- The 24.6 ms / 96.6 MB IS already demand-driven: Step::Refresh(copy,address,len)
  per bound view, merged per submission (host.rs:2404-2431, 8218-8251), executed by
  Shadow::update -> copy_stale, per page if taken == 0 || write > taken
  (shadow.rs:4305). Bound ranges come from translation that happens anyway
  (draw.rs:4482-4494, 5667-5674; descriptor/host.rs:4235-4331). So a page is
  re-read only when a submission binds a covering interval and the journal says
  it changed since.
- Therefore the waste is **over-broad intervals**, not "dirty but unread" pages:
  a root view has no size and is asked to the end of the buffer (draw.rs:1126-1131,
  2183-2185), and a computed bindless index makes every view in the heap ready
  (draw.rs:2386-2392). Shrinking those is where an order of magnitude lives, and
  it is exactly what burned this codebase twice (shadow.rs:2431-2435 "the room
  lost its indirect light and geometry exploded"; draw.rs:1285-1291 "ended runs").
- The one genuinely unimplemented piece is the CPU-side -> card send
  (host/send.rs:193-210): it ships ALL of Card::dirty with the next submission
  whatever it binds. Ceiling is the VICTORY_SEND_OWN line (host.rs:3859-3866),
  likely single-digit MB. A few percent, not a game-changer.
- No mid-list laziness is possible: a list is closed and executed whole
  (host.rs:5984-6040); deferring a take widens the undeclared-write window and
  changes which flights must be waited for (host.rs:5676-5699).

### Result: in-place (VICTORY_PORT_CONSTANTS=1) applied, and made it 2.5x worse
First run of profile inplace (2026-11-28, 9 minutes, log riptide-20261128-185537).
- **The port applied:** 1 region of the title's graphics memory in place (185 MB),
  1 buffer placed; per frame on the CPU 17,131 fills read out of it (6.7 MB).
- **The CPU half worked:** copies **96.6 -> 46.6 MB**, preparing **37 -> 27 ms**.
- **The GPU half failed:** "the submitting thread stood waiting for the card"
  **1-3 ms -> 87-90 ms**; the card **46 % -> 88-92 % busy**; fps at 6k+ draws
  **18.9 -> 7.6**, at 9k+ **~14 -> 7.1**. No crash, no VRAM warning.
- **Cause:** the GPU reads the placed 185 MB heap out of host memory over PCIe on
  every draw. It is latency, not bandwidth: 17 MB a frame of reads would be under
  1 ms at PCIe bandwidth.
- **The code already said so** (shadow.rs:5416-5418): "Not the big ones cards
  puts in the card's memory: those are read too often to stay in the PC's."
- **Verdict: never use VICTORY_PORT_CONSTANTS on this machine.** Keep the profile
  for the record; it is not a candidate.
- **What it proved:** ~50 MB a frame of copies are removable for ~10 ms of prepare,
  **if the GPU keeps reading its own memory**. That is the shape to chase, not a
  host-memory heap.
- **Next:** VICTORY_WC_BAR=1 (profile wcbar) - write-combined copies move to
  card memory the CPU maps (D3D12_HEAP_TYPE_GPU_UPLOAD, shadow.rs:2402-2412,
  5430-5452): the CPU writes straight into VRAM over the bus and the GPU reads
  local memory. That is the best of both, and it is zero code.

### Result: the two-sided ring is not worth building (measurement, 2026-11-28)
Instrumented VICTORY_WC_PROBE=1 (profile wcprobe, normal visuals) to split the
write-combined refresh bytes by whether a descriptor cached across frames names
the copy. 376 one-second lines over a normal session:
- **free (no cached descriptor names it): median 0.00 MB, max 0.20 MB** - a second
  side would almost never avoid descriptor work. Essentially every write-combined
  buffer that churns is named by a view-heap slot or the by-address directory.
- named: dominates. (The absolute magnitude is unreliable: update() is entered per
  list and the print divides by frames, so it double counts; the RATIO is what the
  probe was for and it is decisive.)
- Consequence: a fence-gated ring is still possible but needs the reverse index and
  deferred descriptor rewrites - the bug class that already cost this project three
  device losses - for an uncertain slice. **Decision: do not build it.**

### Why wcbar was fast, and why that is not recoverable
Same-draw comparison of the normal build in the same session:
- normal: 6k+ 20.7 fps, copies 57.4 MB/frame
- wcbar:   6k+ 25.4 fps, copies 51.4 MB/frame
So only ~6 MB/frame of the copy volume disappeared, yet the frame lost ~16 ms.
**The speed came from skipping the write-back of shader writes on those copies,
not from avoiding the copy** (gpu_writes returns early for mapped write-combined
copies, so no snapshot, no compare, no fetch). That is exactly the trade that
produced the flashing lights and the deformed face: the title reads those bytes
back. The 16 ms was the price of correctness, not waste.
- Also kills the idea of moving the CPU side into VRAM + copying back to front:
  that keeps the copy and adds PCIe writes, so it can only be slower.

### Ecosystem check (2026-11-29): we are at parity; upstream is ahead of our base, not of us
Upstream 
eadmet3xt-lab/foxhound docs/findings.md (RTX 4070 SUPER 12 GB, 2026-11-28) says:
heavy scenes 6,000-10,000 draws: **submitting thread 32-37 ms a frame, 18-25 fps**. We measure
18.9-20.7 at 6-9k. So we are at the same wall as upstream's own reference PC, and no public
build is materially better on comparable hardware.
- **Both of our structural rejections were already documented upstream, same causes:**
  VICTORY_PORT_CONSTANTS=1 "moves the frame 34.3 -> 37.2 ms, card 98 % busy (it reads the
  title's memory over the bus)"; VICTORY_WC_BAR=1 "flicker, broken faces". Our numbers are a
  stronger instance of the same result. **Read docs/findings.md before testing a switch.**
- **Also documented as not worth it:** mimalloc ("no change in frame time"), clippy perf lints,
  list translation (its threads 90 % idle), VICTORY_GUARD_HOT alone, COPY_BESIDE,
  DSTORAGE_WORKERS=8, ASYNC_SUBMIT off. Do not spend time on these.
- **Evidence pointer:** upstream heavy-scene profile has "no single place left": refreshes ~30 %,
  guards' lock ~10 %, write watch 8 %, driver/runtime ~25 %.
- **oxhound v0.8 (4349ab56, 2026-11-28) postdates our base and carries fixes we do not have**,
  e.g. "single-channel one-level textures uploaded by every list every frame: 21 % of the
  submitting thread, frames 48-69 ms -> 2 %, 33-43 ms", plus a retired-object release fix
  (533 ms of stalls -> ~100 ms) and the copy-path rewrite (6,300 -> 1,781 copies a frame).
  Profile 08 (its own recommended settings, its own cache) exists to test it.
- Consequence: the productive path is to **adopt v0.8 as the base** and re-apply our few small
  changes, not to keep micro-tuning pre.5. Upstream's open worklist (split a submission over two
  threads, ask for the next while this one is sent, view card buffers where fills copy them) is
  the same wall and remains unshipped.

### Result: foxhound v0.8 is the new base (2026-11-29)
Tested v0.8 two ways, same save and route.
- **v0.8 + its own 19-key settings: 7.9 fps at 6k+, 6.9 at 9k+, frames 144 ms. Worse than us.**
  The line says why: "30.7 copying back 22.3 MB" (ours 1.2 MB - WC_NO_BACK=1 with the
  1 MiB floor), textures 197.9 MB with 6,169 waiting (ours 26-43 MB), and none of
  LEAVE_OUT, PASSES_HOT/TEXSPK_PASS_MS, TEXTURE_ROOM_PERCENT, ACTIVATE_RAYS,
  PAGE_WRITES. Their launcher ships 19 keys; ours has ~40 tuned for 12 GB.
  **Lesson: never compare a new build with different settings and call it the code.**
- **v0.8 code + our measured set (08ours): the win.**
  | draws | pre.5 + ours | v0.8 + ours |
  |---|---|---|
  | 3-6k | 26.7-29.8 | 29.9 |
  | 6k+ | 18.9-20.7 | **24.8** |
  | 9k+ | 14.2-15.4 | **20.8** |
  | 12k+ | 12.8-13.6 | 16.6 |
  188 steady samples, 0 VRAM warnings, 0 crashes, copy-back 1.1-1.3 MB, textures 1.1-1.8 ms.
  The gain grows with draw count - the shape of a per-submission copy-path fix.
- **Adopted:** profile est is now ictory-v08.exe with our measured set and v0.8's own
  cache (prepared-v08ours.txt). pre5 keeps the old base as the fallback.
  fetch tag 0.8 (4349ab56) - a direct child of our old base 7c53527.
- Our own pre.5 changes (refresh fast path, ask_ahead trims, WC probe) are **not carried**:
  none was proven, and they would need re-measuring on the new base. The probe did its job.
- Rejected profiles are labelled REJECTED (inplace, wcbar, v08-with-their-defaults).

### Result: DLSS preset m - sharper AND slightly faster (2026-11-29)
The frame is CPU-bound and the card 46-80 % busy, so reconstruction quality is
nearly free. VICTORY_DLSS_PRESET (default, e, f, j, k, l, m) picks the model.
- Preset m at the same render scale, log riptide-20261129-024940-sharpm:
  **6k+ 25.3 fps (was 24.8), 9k+ 23.3 (was 20.8)**, 0 VRAM warnings, 0 crashes.
  Samples are small (13 and 14 frames) so the 9k+ jump may be part scene; the
  picture is what it was tested for and the user's verdict was "looks nice".
- **Baked into est**: profile est now carries VICTORY_DLSS_PRESET=m.
  sharpk keeps preset k for comparison; sharpm is the same as best.
- Reminder for any future quality test: because the frame is CPU-bound, spending
  GPU headroom on quality costs little or nothing in fps. That is the only lever
  left that does not touch the copy wall.

### Trap: a pinned fps is a throttle, not a measurement (2026-11-29)
v0.8.1 test (log riptide-20261129-151637-v081) looked like a 40 % regression: 14.0 fps at
6k+ and 9k+, against 25.3/23.3 on est. It is invalid:
- fps was **exactly 14.0 across 5,243-10,416 draws and 26.7-55.9 ms of preparing** - a 2x
  spread in load with no change in fps. Real load cannot do that.
- the card sat at **2 % busy** and the frame line's own words were "the rest while the title
  had not submitted" (~62 ms of a 71.4 ms frame).
- the first samples were 30.0 fps (menu, focused); it dropped to 14.0 and stayed.
=> the title was throttled: window unfocused (or paused). **Check before believing a
regression: fps flat across draw counts + card idle + "title had not submitted".**
- Also: the texture-pass total (ms per 5 s) is not comparable between runs at different fps;
  fewer frames mean less pass work. Do not read it out of a throttled run.

### Knob: DLSS preset m (2026-11-29)
VICTORY_DLSS_PRESET=m measured 6k+ 25.3 / 9k+ 23.3 with a sharper picture (user: "looks
nice"); preset k kept as a comparison profile. Values: default, e, f, j, k, l, m - an unknown
value makes DLSS refuse to start, falling back to the title's upscaler.

### Direction change: parity before performance (2026-11-29)
The objective is now **console parity first, fps later** (the user's call, and Whiplash's
order: visuals, then memory, then frame rate). That reverses what the previous entries
optimise for, so read them as the performance-mode history, not as the goal.

What parity means here, and what is already built:
- The title does **not** use DXR. It runs its own compute traversal (per-thread stack, raw
  40-bit addresses, console-format BVH nodes) and one hardware node-test instruction. The
  fork **translates the title's builder and trace programs and emulates that instruction** in
  DXIL (docs/fork-ray-tracing.md; reference in ictory-shader/src/bvh.rs, 311 GPU cases).
  Mapping this onto DXR is not practical: the layer does not know the geometry.
- VICTORY_BVH_BUILDER=1 turns the real indirect light on. Upstream measured **~40 ms more
  card time a frame**; it is off by default. With it on, the ambient stand-in is off.
- The synthetic ambient/reflection estimate (VICTORY_AMBIENT*) is what turns cars, boats and
  other glossy things flat green: every reflection ray that misses takes the whole estimate.
  Under parity it is off entirely.

The parity profile (launcher): console = series-x, VICTORY_NATIVE_1440P=1,
VICTORY_BVH_BUILDER=1, VICTORY_AMBIENT=0, VICTORY_AMBIENT_SPECULAR=0,
VICTORY_AMBIENT_AIR=0, VICTORY_LEAVE_OUT= (nothing skipped), VICTORY_WC_NO_BACK=0
(nothing skipped on the way back), VICTORY_FRAMEGEN=0 (the console has none).
Stage 0 is to run it and see what actually breaks; fps is not the measure yet.

Known blockers, from the same doc, in the order they block a correct picture:
1. **Dynamic structures overlap** (48 of 275 good in one run): the title asks for a
   structure's compacted size, reads it 1-2 frames later without checking, and our submissions
   land up to two frames late, so it reads the previous structure's size and copies over its
   neighbours. A submission-timing bug in the layer. This is the first real fix.
2. **Five shadow-mask trace programs do not translate**: a structure's address comes out of a
   descriptor picked from the heap by a computed index; the host would have to give a table of
   addresses by slot.
3. Captures made with the builder hang the card in replay - do not try.
4. An access to a page that is not there is lost (read gives zero, store dropped).

### Result: foxhound v0.8.2 + our parity set is the best-looking and fastest RT build (2026-11-30)
082parity: v0.8.2, Series X, 1440p internal, VICTORY_BVH_BUILDER=1, ambient stand-ins off,
folding on, nothing left out, our fault budget and read-ahead.
- **6k+ draws: 12.5 fps** (GPU 29.6 ms, preparing 43.3); **9k+: 11.5** (GPU 44.4, preparing 49.7).
  Against parityfold on v0.8.1 (~10) and the Whiplash build (11.4).
- **0 VRAM warnings, 0 crashes**, 1 texture pushed to PC memory.
- User's verdict: "looks very good ... way better than before" (still not native-RTX quality).
- **Base decision: v0.8.2 (7281175, 2026-11-30 08:02 UTC) replaces v0.8.1.** It also carries the
  one measured visual fix in the whole ecosystem sweep: water tiled-light cells, 384 of 3,334
  unlit, "dark rectangle gone", 55.6 -> 45.9 ms of card.

### What the ecosystem sweep established (2026-11-30)
- **Nobody has quality + fps on 12 GB NVIDIA.** PortWatch: foxhound 10.3 fps with RT (41
  testers), VIctory-NVIDIA 9.7 (109). fxceless ~12.6 at 5-7k draws. Whiplash 12-16 on a 3090
  but 14.5 GB VRAM. PawVI claims 18.6-19.1 on an RTX 3060 under Linux with no source at all.
  Our 11.5-12.5 is the field, not behind it.
- **Ruled out for our mosaic, by measurement:** the 65,535-group mesh cut (never fires in any
  log), indirect dispatch cuts (indirect.rs guarantees all valid executions), quad/helper-lane
  and sampleGrad fixes (already in our tree), sparse-texture recovery from DexNom 921d8d3
  (ported, made it 0.9 fps - reverted).
- **Next ports, both small:** trustno1 4c33f1b (1D/3D/cube texture slots have no gray
  stand-in, so a waiting texture reads zeros where a 2D slot reads gray) and 8e53c2c5 (shadow
  rays that miss are read as lit; the title's filter smears each into a disc - documented as
  "a regular grid of white dots on walls, skin and clothes", the closest published match to
  the tank mosaic).

### BC7 dictionary: every streamed BC7 block was decoded one pixel off (2026-12-01)
- **Symptom**: none attributable yet; this is the base of all streamed textures.
- **Cause**: the dictionary's 32 index words are [widths, residual 0 .. residual 30].
  Microsoft's decoder takes word 0 as pixel 0's index, so every stored index lands one
  pixel later and the last spills into set 1 (0 bits). Our parse skipped the widths word
  and read 31 slots — residual 0 went to pixel 0, so the whole prediction was shifted.
- **Evidence**: our cpack-tables.bin is byte-identical to the reference tree
  (77,982 bytes, SHA-256 1F1D4760...); a sibling measured 2,101,646 of 2,866,176 blocks
  of 381 streams wrong the old way and none the new way, checked against the GDK's
  BCPack.dll (BC1-BC6 were alike either way).
- **Fix**: read all 32 slots in order (parity/bc7-slots 2492daa), after trustno1
  9de61c5.
- **Detection**: cargo test -p victory-formats; the table test now asserts layout
  rather than our own anchor inference.

### Moving vs standing: the measurement correction (2026-12-01)
Our quoted medians mixed two poses. Standing still the parity build does 12-14 fps;
**moving it does 7-9**. Every future comparison states which one it is and uses the
same route, the same time of day, and 60 s of movement. The full protocol is in
docs/measurements.md.

### TEXTURE_NO_WAIT=1: the biggest moving-fps win so far (2026-12-01)
- **Symptom**: while moving, the title waited on textures; the card sat ~9 % busy and
  a 174 ms frame had ~90 ms with nothing submitted.
- **Cause**: with NO_WAIT=0 the title waits for a texture it is about to use.
- **Fix**: VICTORY_TEXTURE_NO_WAIT=1 — it gets the stand-in and carries on.
- **Result**: median **5.3 -> 10.4 fps**, peaks 14.6 / 14.4 while moving.
- **Left over**: the texture queue still showed ~1,800 slots due, oldest 121 frames,
  and the room line at 10,933 MB against a 9,419 MB line: VRAM is texture-dominated
  (10,117 MB of copies on the card, 1,116 MB of render targets).

### Two host-copy tear theories eliminated by counters (2026-12-01)
- **Cross-refresh settle** (VICTORY_CROSS_SETTLE):  .0 crossed ranges in 275 samples.
- **Double window** (VICTORY_DOUBLE_WINDOW):  .0 copies given a second side; no
  single-sided title-buffer refresh met a reading flight.
The stretch is therefore most likely GPU-side ordering (a compute write and a draw
read without the right barrier) or outside the read set both counters can see. Next
step is a reliable reproduction, not more switches.

### Staging ring: built, never engaged (2026-12-01)
VICTORY_STAGING_RING gives each changing texture a ring of three staging buffers
keyed by submission. It is built and tested, but the first counter was narrow (it
measured same-slot reuse only, which the ring removes by construction). Re-instrumented
to count any earlier copy of the same texture still on the card; the item stays open
until a moving session shows a non-zero count or proves there is none.

### Launcher: chained like resolved one level (2026-12-01)
A test profile inherited from another profile that itself inherited: the console
setting, frame generation and the BVH builder were silently dropped, and a "parity"
session actually ran Series S at 1080p with frame generation. Fixed by resolving the
whole chain. Guard: print the resolved profile (-Show) before every test.

### Descriptor marks: sound, measured, no gain (2026-12-01)
- **Symptom**: descriptor heap sync was expected to be 6-12 ms of the frame.
- **What was built**: the six title stores patched (all verified byte-for-byte against
  game_scarlett_master.exe), memcpy/memmove hooked through the import binder, the
  fallback restored to written ranges, slices keyed to rendered frames.
- **Result**: full heap passes/frame 1.00 -> 0.13, view records missed 446 -> 1.57,
  slots compared 57,678 -> 11,279, taking 0.068 ms, card 98 % -> 9 % busy.
  **Median fps 10.4 -> 10.8: noise.**
- **Why**: sking the write watch stays at 19-20 ms; the marks replace the slot
  comparison, not that call. The next CPU target is the watch ask itself, and the
  refresh path's ~5,200 of ~6,700 flushes that are "known to copy nothing".
- **Status**: branch kept, switch off by default, issue closed with the numbers.

### Lamps: the cluster-light program was the only approximate one (2026-12-01)
- **Symptom**: interior lamps too bright, some areas too dark.
- **Cause**: CS_ClusterLightsWorldSpace (d3e5b737ea7cc150) was lowered as
  local-waves (APPROXIMATE: every mask and lane read per host wave), so a cell could get
  the wrong light list. The atlas and both shadow masks were already exact (folded); the
  program is approximate because it lowers through the local-waves path rather than being
  stuck, and the plain fold refused at one instruction: "a lane mask holding lanes
  elsewhere read as data is not supported".
- **Fix**: VICTORY_FOLD_APPROXIMATE=1 retries the fold with the options that program
  needed (no early-outs, no skips, lane-mask branches wave-wide), only after the plain fold
  refuses. Offline: exactly one program's emitted code changes (76e5aa1c -> 32958b19), all
  5,580 shaders still translate, none dropped; it validates and builds a host pipeline.
- **Result**: user, in game: "lights look better yes".
- **Cost**: ~2x ALU on a per-frame program; indoor frame is the place to watch.
  VICTORY_WAVE_FOLDED_SKIP=CS_ClusterLightsWorldSpace reverts without a rebuild.
- **Technique worth keeping**: the forms tool (parity/forms, VICTORY_FORMS) answers
  "which lowering did this program get" offline, with no game run and no re-warm.

### W8: a 2 GB budget for card-resident title-buffer copies (2026-12-01)
- **Symptom**: 11.0-11.3 GB held at 1440p with RT; black loads under pressure.
- **Cause/finding**: the card-copy pool had no total cap at all. VICTORY_CARD_BUFFERS_MB is a
  per-buffer size threshold, not a budget; the 3 GiB "page table" is 49,152 x 64 KiB of title-page
  copies behind a 393 KB directory, so capping it trades VRAM for zero-reads.
- **Fix**: VICTORY_CARD_COPIES_MB - a total budget with LRU let-go and re-make; a copy nothing
  else holds may be let go (strong == 1, no descriptor view, no pending write, no kept writes).
- **Measurement**: 3,449 -> 1,024 MB at 1,024 (room 8.8 GB) but steady fps fell to **3.5-4.1**
  because the saving came from copies never made, read over PCIe; at **2,048 MB** the room is
  **9,728 MB** with steady **10.8-11.3 fps** - the knee. Picture clean at both (screenshot).
- **Adopted**: daily = lamps + sift + NO_WAIT + VICTORY_CARD_COPIES_MB=2048.
- **First time under 10 GB at 1440p with RT on.** Caveat: one ~5-minute session; needs a longer run.
- Issue #14, branch ws/copy-budget (e38a151).

### The submission path, measured (2026-12-01 night)
- **Attribution** (ictory-attrib, diagnostics): draws a frame: 5,805 in 100.0 ms (prep 97.3,
  tables 81.2, 5,600 hits, 9,311 misses). So **81 % of per-draw time is descriptor table work**.
- **Split** (ictory-tablesplit): per draw, of 13.9 us in tables - **views 8.2**, other 3.8,
  words 1.1, slot 0.43, hash 0.43. The cost is resolving each record's view (eadable() plus the
  make), not the ring, the hash or the 32-byte copy.
- **Cross-list cache** (ws/table-cache, VICTORY_TABLE_CACHE=1): correct only for static texture
  tables (exact view comparison, pinned slots), and measured **0-1 reused tables a frame against
  ~9,400 misses**. The misses are per-list constants (scratch address), buffers (chosen window) and
  placed/tiled views - the classes the safety argument excludes.
- Open question, being instrumented: the composition of the misses (constants vs buffers vs
  textures) and how much of iews is eadable() (uploads/barriers) vs descriptor construction.
  That decides whether a buffer-table cache (pin + Arc::ptr_eq window) is worth another build or
  the per-draw path needs a structural change.

### What a table miss is made of (2026-12-01 night)
Census at ~5,650 draws, diag build:

`
table misses a frame: 9,167 tables, 58,058 records
  placed 41,154 (71 %), constants 11,676 (20 %), textures 2,920 (5 %, static 2,407),
  buffers 2,091 (3.6 %), other 217
`

Inside iews (8.9 us a draw), **eadable is only 0.6 us** - so the cost is descriptor
construction, not uploads/barriers. The earlier cross-list cache covered only the 4 % that was
static, which is why it saw 0-1 reuses; constants cannot be cached at all.

Next: a per-frame **word cache for placed views**, keyed by (record hash, host texture, base,
grown, first_shown), storing the 32 bytes and copying them into the fresh slots. Its hit rate
decides whether the table path is cacheable or needs restructuring.

## 2026-12-02 - reading the field, and one thing we already do

### ReVIctory (ReTerryDavis), the AMD RDNA4 fork

Read for method, not for switches. Its RT does not use DXR: the title never calls an RT API, so it
translates all 52 builder and 59/64 trace programs and **emulates the node test in DXIL** (slab
tests plus a sorting network, bit-exact against a Rust reference). Reported 25-30 fps driving,
~15 fps RT, on a 9950X3D / RX 9070 XT 16 GB, 1440p render to 2160p output - single machine, self
reported, **UNVERIFIED**. Under RT it holds 13.6 GB on a 12.5 GB budget, which is why it does not
transfer to 12 GB.

Its CPU mechanism is the part that matters, and it turned out to be **already ours**:
VICTORY_THIN=1 has been on in our build all along. Our last frame: `46,862 calls translated in
203.7 ms (all threads), 224 lists, 364 pieces`. So the deferred-list-translation idea is not a gap
between us and them; the gaps are residency discipline and a hardware RT path.

Also worth recording: our layer already has a shader-side heap indexing path for title shaders that
compute their descriptor index (`draw.rs` `heap_buffers`, `HostHeap::strides_gpu`, and the SM
6.6 probe in `examples/lut3d_probe.rs`). That is the precedent road 1 needs.

### The arithmetic to plan against

6,800 draws x 8.2 us = 55.8 ms of CPU a frame. At 12 fps (83 ms) with the card 84 % busy, the GPU
holds about 70 ms. **Two walls of nearly equal height.** Descriptor collapse alone lands on the GPU
wall (~14 fps); RT alone leaves the CPU wall. 25 fps needs both under 40 ms. This is now the filter
for every proposal in `docs/riptide-hard-roads.md`.

### Interning is dead before it starts

9,167 tables a frame for ~5,800 draws. More than one table per draw, almost nothing repeats - so
deduplicating tables cannot help. Only *not building* them can. Recorded so nobody proposes a table
cache a third time.

### Continuity

Upstream `Marvisak/VIctory` and `DexNom/VIctory` returned HTTP 451 under a DMCA notice on
2026-12-01 (`github/dmca` 2026-12-01-take-two-6.md). Our parent `readmet3xt-lab/foxhound` is
unaffected so far. Complete bundles of every Riptide branch are kept locally by the maintainer.

## 2026-12-02 - what the siblings did in the last day, and the one we are taking

Cutoff: merged or authored after 2026-12-01 12:00 UTC.

- **mandy** (ProjectLeonida), PR #2850 / `357c7102`: **`LEONIDA_CONSTANTS_ONCE`** - a per-list,
  content-keyed memo for constant-buffer fills. They measured 11,578 fills a frame (5.8 MB), only
  3,327 (28.8 %) the first of their bytes in that list; the memo makes later fills point at the first
  fill's slot, 71 % of fills collapse, submitting thread -1.2 ms, frame -0.39 ms. **This is exactly
  the slice our own cross-list table cache refused** ("a constant names this list's scratch address,
  so it can never be shared") - true across lists, false *inside* one. Our census counts **11,676
  constant records a frame**, the same order as their 11,578 fills. Porting it now behind
  `VICTORY_CONSTANTS_ONCE=1`.
- **mandy** `955e7d9c`: indirect batches stay open past heap-read-only programs, now default -
  928 clamp passes a frame to 175-186, frame median -2.11 ms. A bind-collapse mechanism, not views.
- **mandy** `51fbf718`: the 47 MB write-combined part of a 147 MB copy taken four times a frame is
  no longer copied back: card -0.99 ms, submitting thread -0.99 ms. Not our rejected copy budget -
  it removes a copy-back, not the copy.
- **xmem** `914276d6` + `dbd059f8`: copies into a title texture also land in the textures of
  views placed over it (format twins), and each list records which subresources a copy wrote so later
  uploads stop clobbering them. No numbers, off by default - but it attacks the **71 % placed views**
  at the source rather than caching its output. Being assessed.
- **mandy's architecture**, for the record: they copy the console's descriptor records verbatim and
  diff them (400k 32-byte slots scanned, 40k mirrored, AVX2 at 326 us a frame). Our rebuild is
  ~56 ms for 6.8k draws. The gap is structural, which is the argument for road 1 in
  `docs/riptide-hard-roads.md`, not for more tuning of ours.

## 2026-12-02 - the DMCA has now taken three, not two

`trustno1-coder/VIctory-NVIDIA` returned HTTP 451 at 2026-12-01T18:46:46Z, a few minutes before
`Marvisak/VIctory` and `DexNom/VIctory`. Its `docs/memory-separation.md` and `copy-bridges.md`
describe `OpenExistingHeapFromAddress1` placement of title pages - the nearest Windows analogue to
xmem's paging, unmeasured, and now legally radioactive: do not vendor it.

Our parent `readmet3xt-lab/foxhound` is still up. Complete bundles of every Riptide branch are kept
locally (`VIctory-research\backups`).

## 2026-12-02 - write-through placed views: no-go as a performance fix

Assessed lobomfz/VIctory-xmem `914276d6` + `dbd059f8` (copies land in the twins placed over the
same memory; per-subresource write tracking) against our tree, read-only.

What it would cost: ~2.5-3 weeks. Two reasons it does not pay:

1. **The 71 % are not the twins.** `placed_twins` only returns views under a *destination of a
   copy* - xmem's own log counts 128 such copies in a session. Our 41,154 placed records are the
   world's ~3,000 placed textures, which no bake copies into. Write-through changes nothing for them.
2. **It does not touch the cost.** `placed_words_into` still calls `texture_at` (global mutex) +
   `want_level` (per-resource mutex) + `host_copy` per record. That is the 8.2 us, and the
   write-through design leaves it exactly where it is.

It is still a real *correctness* fix (baked decorations that never reach the twin), and it is recorded
as such, behind its own switch, outside the 85 ms argument. The hard part if anyone does it: our
`Staging` tracks a whole-buffer `dirty` flag and knows nothing about levels, so `dbd059f8`
requires adding per-level change tracking to the hottest path *before* the copy work can be trusted -
and on this tree the twin is tiled, so "make it whole first" fights the subsystem that got our texture
footprint down.

### The lead that came out of it

`texture_at` takes **one global `std::sync::Mutex<BTreeMap<..>>`** (`resource.rs:3608`, locked at
3732) for every placed lookup: 41,154 times a frame, replayed across eight `VICTORY_THIN` threads.
`want_level` then takes each resource's own `made` mutex. That is a serialization point on the
hottest path and the most likely home of the 8.2 us, given `readable` is only 0.6.

Being built now: instrumentation (acquisitions, contentions, time held) plus a sharded map behind
`VICTORY_PLACED_SHARDS` (default 0 = today). Falsifiable: if contentions are near zero, the lock is
not the cost and the shard is not credited.

## 2026-12-02 - inside the 8.2 us: make, not the cache hit

Split run (`victory-viewsplit`, diag, 1440p RT, 5,659 draws, 9,202 table misses, 58,582 records):

```
draws a frame: 5659 in 121.1 ms (prep 118.3, tables 100.7: slot 0.53,
  views 11.37: resolve 0.67, hit 1.60, make 4.10, rest 5.00; words 1.30, hash 0.50, other 4.10)
table misses a frame: 9202 tables, 58582 records: constants 11857, buffers 2217,
  textures 2934 (static 2414), placed 41359, other 215;
  of the records, 29458 found their view already made by this list, 16713 made it
```

Read per event, not per draw: 29,458 hits at 1.60 us a draw is **0.28 us a hit**; 16,713 makes at
4.10 is **1.32 us a make**. So the cost is not the hit rate (64 % hit), it is **the make** - 36 % of
the record volume but three quarters of the per-record cost.

`resolve` is 0.67 us, so the `VIEWS` read lock is not the problem on this path. `rest` (5.00) is
inflated by the census forcing a `View` clone for every record, so it is not read as a real cost;
the three named parts are.

This agrees with the lock lead from the write-through assessment: `make` is where `texture_at`
(the one global placed map), `want_level` (each resource's `made` mutex) and the driver's
`CreateShaderResourceView` all run. A make that costs 1.3 us is a driver call with two locks in
front of it.

Also worth noting for the record: baseline `views` is 8.2 us and this build reads 11.4 with the
timers on - the split inflates the bucket by about 40 %, as its builder warned. Shares are what is
read from it, not absolutes.

Next: the shard build (`VICTORY_PLACED_SHARDS`) and the constants-once memo. If sharding moves
`make`, the lock was the cost; if it does not, the driver call is, and the answer is a global
(texture, desc) -> descriptor cache rather than more per-list work.

## 2026-12-02 - constants-once: the counter fires, the frame does not move

Ported ProjectLeonida/mandy's per-list, content-keyed constant memo (PR #2850) behind
`VICTORY_CONSTANTS_ONCE=1`. A/B on the same binary, same save, standing.

```
const1: draws a frame: 5686 in 100.9 ms (prep 98.5, tables 83.6: views 8.72, words 1.39)
       constants: 16523 fills, 13392 skipped
const1: draws a frame: 5729 in 102.2 ms (prep 99.6, tables 84.8)  constants: 16802 fills, 13602 skipped
const1: draws a frame: 5756 in 107.0 ms (prep 104.3, tables 88.9) constants: 16969 fills, 13750 skipped
const0: draws a frame: 5958 in 103.6 ms (prep 100.7, tables 84.0: views 8.08, words 1.88)
const0: draws a frame: 5960 in 108.6 ms (prep 105.8, tables 89.1)  words 1.80
const0: draws a frame: 5832 in 101.3 ms (prep 98.8, tables 83.3)   words 1.75
```

**81 % of fills collapse** (13,392 of 16,523) - more than mandy's 71 %. That is ~3.4 MB a frame of
256-byte copies and 13k scratch slices not taken. And the frame does not move: 100.9-107.0 ms with
the memo against 101.3-108.6 without, 	ables and prep overlapping, words maybe 0.2 us a draw
lower - under the noise.

Which is what mandy's own number predicted: -0.39 ms on their frame. Ours is 100 ms; a 0.4 % change
is not measurable in a standing run.

Verdict: mechanism verified, **not adopted as a performance change**. Branch kept, switch off. The
constant fills were never the wall - the census agreed (11,857 of 58,582 records) and the split
agreed (the cost is make, not the fill).

Process note: both A/B runs needed the maintainer to focus the window and press Enter - the
automation's focus step failed twice ("no visible window"), and its key presses went nowhere. A run
that a human had to start is still a valid measurement, but the harness must not report it as
unattended. To fix: wait for the window to exist before pressing, and press again on a timeout
instead of giving up.

## 2026-12-02 - constants-once, second attempt: still not scene-matched

Re-ran the A/B with the fixed focus script (same binary, same save, standing), because the first
pair had an unfocused window and its fps half was never valid.

```
const0: draws a frame: 7222 in 141.6 ms (prep 138.5, tables 115.8: views 8.82, words 1.97)
const0: draws a frame: 9352 in 165.3 ms (prep 161.6, tables 136.0: views 8.13, words 1.12)
const0: draws a frame: 8943 in 149.2 ms (prep 145.6, tables 124.0: views 7.94, words 0.96)
const1: draws a frame: 5505 in 116.4 ms (prep 113.3, tables 91.4: views 10.07, words 1.63)
       constants: 16494 fills, 13316 skipped
const1: draws a frame: 5530 in 113.1 ms (prep 110.3, tables 90.8: views 9.84, words 1.52)
       constants: 16516 fills, 13316 skipped
const1: draws a frame: 5684 in 128.5 ms (prep 125.2, tables 106.0: views 10.18, words 3.23)
       constants: 17115 fills, 13908 skipped
```

The switch fires exactly as designed - **81 % of fills collapse** - and the two runs sat at
different loads: 7,200-9,350 draws in the first, 5,500-5,680 in the second. That is not one
variable changing, so the fps half is not quoted. Per draw it cannot be rescued either: fixed cost
spread over half the draws makes per-draw numbers look worse at lower draw counts by construction.

Verdict unchanged and now on two attempts: **mechanism verified, no gain claimed, switch off**. The
fills were never the wall - the census (11,857 of 58,582 records) and the split (make is where the
time is) both said so before the port.

### The harness problem this exposes

Our A/B protocol names a draw band and both runs failed it. What is missing is not a counter but a
*scene lock*: start from the same save, sample a fixed window (say the first 30 s after the world is
drawn), and **refuse the comparison** when the two draw bands differ by more than 10 %. That is now
the first item on the harness work list, ahead of any new metric.

## 2026-12-02 - shards: contention gone, time barely moved, so the driver call is the cost

A/B on the same binary (ictory-shards.exe), one variable (VICTORY_PLACED_SHARDS). Read per
lookup, not per frame, because the two runs sat at different loads (5,483 vs 11,366-12,051 draws).

```
shard0  (1 map):  27,507 lookups, 1,991 contended (7.2 %), 4.68 ms in texture_at  -> 170 ns/lookup
                  29,124 want_level asks, 49 contended (0.17 %), 1.45 ms        ->  50 ns/lookup
shard16 (16 maps): 38,607 lookups,   282 contended (0.7 %), 4.23 ms in texture_at -> 110 ns/lookup
                  40,225 want_level asks, 108 contended (0.27 %), 2.16 ms       ->  54 ns/lookup
```

**Contention fell nine-fold (7.2 % -> 0.7 %) and 35 % of the per-lookup cost went with it** - and the
16-shard run had *more* lookups (38.6k against 27.5k), so it did more work with less waiting. That is
the lock being real, and it is now measured rather than argued.

But look at the absolute numbers: 	exture_at went from 4.68 ms to 4.23 ms a frame while handling
40 % more lookups. Against a 100 ms frame that is a rounding error. So:

- the placed map was a genuine serialization point **and it was never the wall**;
- want_level is in play (level N calls, 0 left at the first check - so held_only() is true and
  the second lock is taken every time) and costs 50 ns; contention there is negligible;
- together they are ~220 ns of the **1.32 us a make costs**. The other ~1.1 us is
  CreateShaderResourceView and the twin heap.

Pre-registered decision, now taken: contention is ~0 and make has not moved, so **the driver call is
the cost**. The next build is a global (texture, serial, base, first_shown, desc) -> descriptor cache
that skips the call on a repeat, with a bounded size and the reference question answered explicitly
(a cached descriptor must keep its copy alive, and that pins memory - the exact trade we measured as
costing the render-target pool).

Shards stay off by default: verified, not credited (under 15 % is noise by our own contract). They are
kept because the cache work above sits on top of them.

## 2026-12-02 - #8 closed on a ten-minute session, and the switch named right

Acceptance was never code: the skip shipped with the refresh sift. It was the ten minutes.

Session: daily, 1440p internal, RT on, 16 frames captured 30 s apart with the new
`tools/capture-window.ps1`.

```
the write watch, a frame: 1,335-1,398 kernel askings over ~6.2M 4 KiB parts walked (24.0 GB),
  3,869-4,395 found written, 24.7 ms in all (18.5 us an asking)
```

Mean brightness 86-110 over the whole session, no tile went dark, askings and time flat. The maintainer
looked at the frames and confirmed no surface showing an old mip. Closed.

**Correction that matters more than the closure**: the switch that restores the old behaviour is
`VICTORY_LIGHT_REFRESH=0`, not `VICTORY_REFRESH_SIFT`. The sift only selects the 1 MiB ask-join
(`watch.rs:518`); the skip is unconditional while `watch::light()` is on (`watch.rs:1257`).
A wrong off-switch is worse than no switch: it makes a change look revertible when it is not.

**Also settled**: fusion *within* a flush already exists (`ask_ahead` sorts and groups the pieces,
one `kernel_written` per run, 4 KiB parts kept), so that row of #8 was already done. Only
cross-submission fusion is unbuilt, and it would skip writes landing between submissions - needs a
write barrier and a proof.

Tooling lesson, again from a silent failure: `capture-window.ps1` returned its `Write-Output`
lines as part of its return value, so a failed `BitBlt` read as success and four of twenty captures
vanished without a word. It now writes progress with `Write-Host`, returns one boolean, and verifies
the file exists after saving.

## 2026-12-02 - tearing: the proof counter says the hazard never fired

Seven minutes at the chair/Y-SIT spot, `windowproof` (`VICTORY_DOUBLE_WINDOW=0`), 62 frames
captured. All 196 frame lines:

```
title buffers 0.0 refreshes 0.00 MB written under a flight that reads them, whose shaders may see
them half written (the stretch); windows 21.0 refreshes 1.29 MB
```

No stretch on screen and the hazard the issue was opened on never occurred. That is the third
independent negative (low VRAM alone; page path alone; this). #4 stays parked, not closed: the
original sighting was real, but nobody has reproduced it and a fix we cannot name is a guess.

Lesson for the record: the sighting never recorded **which profile** it happened on, which is why
two of the three negatives are only negatives for a configuration.

## 2026-12-02 - both picture items answered, and neither leaves a switch behind

**Tearing (#4)**: seven minutes at the chair/Y-SIT spot with the proof counter on; 62 frames; all 196
frame lines 	itle buffers 0.0 refreshes 0.00 MB written under a flight that reads them. No stretch
on screen and the hazard never fired. Third negative. Parked, not closed.

**Depth twin barrier (VICTORY_DEPTH_TWIN_BARRIER)**: the maintainer looked at walls with it on and
with it off (same exe, env only) - **no dark blocky patches either way**. So the switch has nothing to
prove and it is out of the profile table, archived in
`VIctory-research\launcher-archive\removed-profiles.2026-12-02-0055.ps1` with the reason in the file.

That is the pattern we want for a switch: it enters with a counter and a picture, and it leaves when
neither can show a difference. Four of the last five picture items ended this way, which is the
honest outcome - the picture was already right, and the measurement said so.

### Two process failures worth recording

1. A subagent launched its own game while the maintainer was driving one. Two instances competed for
   the card; one showed 5 fps, the other sat at a menu. Nothing measured in that window is usable.
   Rule now written into every subagent brief: never launch the game; take `tools\game.lock` first.
2. The focus script's presses landed but the title did not leave the menu on three separate occasions
   tonight, while a human pressing Enter did. An unattended run that reports exit 4 is not a run.

## 2026-12-02 - CORRECTION: the depth twin barrier is NOT closed

The entry above says "no dark blocky patches either way" and archives the switch. That is wrong, and
the error is mine: I read "Id say it closed" as "close the issue" when it meant **the game was
closed**. The barrier-off comparison was never run.

What is actually known: with `VICTORY_DEPTH_TWIN_BARRIER=1` the maintainer looked at walls and saw
**no dark blocky patches**. That is one arm of an A/B, not a result. The switch is restored to the
profile table and the question stays open until the same wall is looked at with it off.

Appending rather than editing the paragraph above, because the record is append-only - but anyone
reading it should take this entry as the truth and the one above as a mistake.

## 2026-12-02 - depth twin barrier, settled for real

Barrier **on**: no dark blocky patches. Barrier **off** (lamps, same exe): no dark blocky patches
either. The maintainer looked at the same walls both ways. So the switch has nothing to prove and it
is out of the profile table, archived with that sentence in the file.

This corrects the earlier entry that said the same thing on half the evidence. Both arms were run.

## 2026-12-02 - the ray-tracing programme, and what the research changed

Read the DXR situation at the source before planning (Microsoft's 2026-10-28 post, verified verbatim):

- **CLAS and PTLAS are preview** and need **Windows Developer Mode**. Nothing people launch from Steam
  can require that. The hardware is fine - NVIDIA lists "All RTX GPUs" - it is the API state.
- **OMM and SER are retail** since Agility 1.619/1.620, driver 595+.
- A CLAS is built from **indexed triangles** (<=256 triangles, <=256 vertices), there is no refit, and
  **no D3D12 API reads triangles back out of a built BLAS**.

Then read our own tree, which changed the shape of the plan twice:

- **The triangles are inside the BVH**: a triangle node carries **five vertices inline** (3 x f32 at
  bytes 0-59) plus a barycentric map (`bvh.rs:39-56`). There is no vertex or index buffer to find.
- **But statics ship packed** (0x100) and are unpacked by the title's own rehydration programs; only
  the header is understood in our code. That is the gate, not a detail.
- **Replay with the builder on hangs** because the host-side ready-before/land-after contract
  (`memory.rs:29-63`) is not replayed, and replay's restore set is every arena plus every raw-view
  copy. "Cause unknown" in the doc is now a hypothesis with a place to start.

So the programme (`docs/riptide-rt-programme.md`) is **retail first**: our own BLAS from extracted
triangles, node test lowered to `RayQuery`, clustered geometry later if Microsoft ships it. Milestones
M-1 (replay), M0 (the gate: rehydrate + extract + validate against `bvh.rs`), M1 (one static BLAS),
M2 (one trace program on hardware), then M3-M5. Issues #25, #26, #27 carry them; #24 is the five
untranslated trace programs; #5 closed as superseded.

The honest summary: two weeks of the 8-12 week plan were going to be spent on a preview API, and the
real question was never CLAS - it is whether a packed structure can be unpacked on a capture.

## 2026-12-02 - someone already shipped hardware RT, and it was slower

Checked the field properly rather than the headlines. Two families have built real host DXR for this
title (BLAS/TLAS from the title's builder calls, RayQuery per loop, software fallback for loops they
could not lift):

| attempt | numbers |
|---|---|
| VIctory-NVIDIA `v2026.11.30.01` (`VICTORY_HW_RT=1`) | **9-10 fps on, 17-18 off**, RTX 5070, 1440p |
| Leslie-d-a `VIctory-NVIDIA-HWRT` | ~25 light / 22-23 mid / 19 heavy fps, RTX 5080 |
| Kemerd `Broadside-RT` | hardware finds the hit, title still tests the leaf; trace 11-20 ms |

**On a 5070, hardware traversal was about half the speed of the emulated path.** That is the single
most important fact for the programme: it means the naive version does not pay, and the likely reason
is per-frame AS build/refit cost. Our milestones are ordered to separate that from traversal:

- M1 builds **one static BLAS at load, no refit**, and reports build time and bytes;
- M2 compares one trace program against the emulated path on the same frame.

If hardware traversal cannot beat the emulation even with a structure built once, the road is closed
and we know it in weeks. If it can, the question is how much of the world is static - which is where
clusters would later earn their preview status.

Also corrected: the "Vice-Tay 63/64 strict DXR proofs, 21 fps on a 4090" line that floated around the
field is **not supported by any source** - Vice-Tay's own document says the opposite (emulated node
test, 59/64 trace programs, ~21 fps with RT **off**). It never entered our docs, and it is now
recorded here so it does not.

Nobody has shipped hardware RT on by default, nobody has published a parity comparison against the
software path, and no third party has shown the RT cores did the work. Those are the three gaps.

## 2026-12-02 - M0 gate: YES. The triangles were there all along.

Offline analysis of the 2026-12-02 dump (docs/rt-m0-gate.md), no game, no GPU.

- `pages.txt` is a real page directory (`title_page arena offset`), proved with three addresses
  that land on valid version-6 headers.
- **2,682 structures** found: 1,395 rehydrated static BLAS (`0x8002`), 762 compacted dynamic
  (`0x8004`), 251 plain BLAS, 270 still packed (`0x8102`), 4 top-level.
- **2,327,588 usable triangles** extracted (79.91 MiB of 3 x f32 vertices) from the element arrays -
  1,234,578 degenerate and 23,513 non-finite skipped.
- **Validation: 15,000 rays across three structures, 0 mismatches, 0 misses, worst relative t error
  0** against `bvh.rs`.

The one limitation: the 270 structures that were still packed at capture cannot be resolved offline,
because their leaves name geometry and primitive indices into buffers the dump does not contain. That
is a missing *geometry source*, not a missing packed layout - and 1,395 static structures carry their
vertices inline, which is what a BLAS needs.

Why this matters: the gate was "can we feed a BLAS at all". Answer yes, with 2.3 million triangles and
an exact proof. M1 (one static BLAS at load) is now unblocked, and the walker that produced this is
the same tool that feeds the real-data test corpus and the byte accounting in
`docs/riptide-bvh-spillovers.md`.

## 2026-12-02 - two A/Bs: the cache works but does not pay, and the indirect merge never joins

### Descriptor cache (VICTORY_DESC_CACHE)

Same binary, same save, ~5,800-6,300 draws:

```
dcache0: draws a frame: 6242 in 109.9 ms (prep 107.2, tables 91.1: views 8.70, words 0.94)
dcache1: draws a frame: 5826 in 105.5 ms (prep 102.9, tables 87.4: views 8.83, words 1.17)
dcache1: descriptor cache: 1641 hits, 0 misses (100 % had the bytes), 0 evicted a frame;
         0.18 us a hit; 262144 KB held in 351 records, 0 KB of it only here (peak 268224 KB)
```

The mechanism works perfectly: 100 % hits, 0.18 us a hit against a 1.32 us make. That removes 1,641
makes a frame, about 1.8 ms of a ~90 ms frame - 2 %. Per draw: dcache0 14.7-15.2 us, dcache1
14.8-15.0 us. No change, because 2 % is under our own noise floor.

The memory is better than feared: the 262 MB it names is **0 KB held only by the cache** - every copy
it points at was already alive. A free 2 % we cannot measure, not a trade.

Verdict: works as designed, **not credited, switch off**. It stays as a component: if a future change
raises the make count or lowers the frame, 2 % stops being noise.

### Indirect merge (VICTORY_INDIRECT_MERGE)

```
imerge0: indirect executions per frame: 11090, 0 could join (now off), 0 joined
imerge1: indirect executions per frame: 11598, 0 could join (now on), 0 joined
```

**With the switch on, zero pairs satisfy its preconditions.** The title issues ~11k indirect executions
a frame and not one of them is followed by another that shares its pipeline, its kind, and has no
intervening call. Batching the draws into one ExecuteIndirect is not available at this layer - not
because the code is wrong, but because the stream is not shaped that way.

That matters beyond the switch: it is direct evidence that the native path's advantage is not
"batching" as a bolt-on. Zettrox's M4 works because the renderer owns the stream; at the translator's
layer the stream arrives already separated. You cannot join what the title did not put next to each
other.

Independently re-run by the maintainer on the same dump, after the report:
`arena_scan --validate 0xcc7b80100 5000` -> 36,025 mapped pages, 37 arenas, 2.31 GiB; 360 triangles;
**5,000 rays, 0 mismatches, 0 both-miss, worst relative t error 0**. The gate reproduces.

## 2026-12-02 - M1: a static BLAS, and the whole world fits in 65 MiB

Retail DXR on the actual card (no preview, no Developer Mode), standalone example, dumped triangles.

Device: **RTX 5070, 11.66 GiB**, D3D12_OPTIONS5.RaytracingTier = **1.2** (raw 12 - the windows
crate only declares up to 1.1, so the match is on the raw value). DXR present.

Per structure, compacted, with 1,000 RayQuery rays checked against the CPU oracle:

| structure | triangles | build median | compacted | rays | mismatch |
|---|---:|---:|---:|---:|---:|
| `0xc89000100` | 12,949 | 0.352 ms | 330,368 B | 1,000 | **0** |
| `0xcc7b80100` | 360 | 0.182 ms | 9,088 B | 1,000 | **0** |
| `0xcfedd4100` | 477 | 0.217 ms | 16,000 B | 1,000 | **0** |

**The whole captured static world**, every non-packed bottom-level structure built once:

```
2,196 built (211 empty), 2,319,810 triangles (79.64 MiB of vertices)
prebuild 143.22 MiB -> compacted 65.47 MiB (45.7 %)
largest scratch 0.56 MiB; 1,482.6 ms total, 0.627 ms median, 14.176 ms max; 29.59 B/triangle
```

That is **two 1440p RGBA16F render targets** for the entire static world. The memory objection to
hardware ray tracing is gone, measured rather than argued.

### The trap worth recording
An acceleration structure must be **created** in
`D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE` with `ALLOW_UNORDERED_ACCESS` and never
transitioned into it; scratch is created in `UNORDERED_ACCESS`; reads are synchronized with a **UAV
barrier**, not a transition. Creating them in `COMMON` and transitioning returns `E_INVALIDARG`
from `Close()` with nothing in the log - the kind of failure that costs a day if it is not written
down. `ALLOW_COMPACTION` also changes the prebuild numbers (result and scratch both grow slightly).

### Not verified
The 270 still-packed structures (no geometry in the dump), a world TLAS or district grouping, any
traversal *performance* (the rays are a correctness check), refit, and any integration with the layer.

Next is M2: one translated trace program on `RayQuery` against this BLAS, compared with the emulated
path on the same captured frame **with GPU milliseconds on both sides**. M1 says the structure is
cheap; M2 says whether the traversal is.
## 2026-12-02 - M2a: hardware traversal is ~93x cheaper per ray than the emulated test

Same 1,000,000 rays, same 12,949 triangles, RTX 5070, retail DXR.

| side | median | per ray |
|---|---:|---:|
| hardware `RayQuery`, full closest-hit pass | 0.1236 ms | **0.124 ns** |
| hardware control (same threads, same memory, no RayQuery) | 0.0110 ms | 0.011 ns |
| hardware traversal marginal | 0.1127 ms | 0.113 ns |
| emulated emitted DXIL (20,000-ray sample, 1,065,424 node tests) | 0.2308 ms | **11.54 ns** |

The emulated side performs **53.3 node tests a ray** (44.4 box, 8.9 triangle) at 0.217 ns each. That is
**93x the full hardware pass** and **102x** against the traversal-only marginal - and the emulated
number is the *optimistic* one, because it counts node tests only: no stack, no loop, no closest-hit
bookkeeping.

Validation: **1,065,424 node tests matched the Rust reference dword for dword**; hardware and emulated
closest hits agree on **99.9984 %** of the million rays (16 disagreements, all at `t ~ 1.0`, the
documented shared-edge class).

### What this settles, and what it does not
It settles the question M2 asked: **the RT cores are not the problem.** The traversal is essentially
free relative to what we pay now.

It does **not** explain the shipped prior attempt's 9-10 fps against 17-18. Given M1 (a whole static
world builds in 1.48 s once), the suspect is now per-frame rebuild/refit and integration overhead, not
traversal - which makes the next design question precise: **when is a structure rebuilt, and can the
layer reuse it?**

Caveat kept in the record: the emulated tree here is one we rebuilt (the dump's structure is not a
single traversable tree), so a better title tree might need fewer node tests. The per-node-test cost,
0.217 ns, is independent of tree shape.
## 2026-12-02 - M2b refuted its own premise: the structures are not where we read them

Five sources fed the cache; every one failed, and the analysis found why. This is the most useful
result of the RT work so far because it removes a wrong assumption rather than adding a mechanism.

**The evidence:**
- 237 counter lines in a world session: parsed 0 on all of them; copy 0 on all of them; the packed
  population rose 1,039 -> 1,805 and never flipped.
- Memory::land re-reads the title header at every builder submission and deletes the key when it
  changes (memory.rs:599-622, :464), so a rehydration flip would vanish from packed - it does not.
- Sampled addresses: 35 of 36 packed addresses end  x100 (the structure-base signature in every
  dump); constants/written/ead are spread over  x000- xf00 - node and buffer pointers,
  classified correctly for what they are.
- None of the dump's known addresses appears live - expected, the live run allocates its own.

**The cause:** the builder's stores stay on the card. land() copies title memory *into* the arena
before the dispatch; nothing copies a structure back (memory.rs:45-55). So title memory still holds
the packed source, while the rehydrated structure exists only in the card's arena copy - which is
exactly why the dump, taken from the arenas (memory.rs:1324-1336), contained 1,395 rehydrated
structures with vertices inline. t.rs was reading the wrong address space.

**Proof from the dump:** of 1,772 recorded packed addresses, **1,433 are  x8002 in the arena at the
same page offset**, 339 have no version-6 header any more (reused), **0 are still packed**.

**Consequence for the design:** the BLAS source must be a **readback of the arenas**, once, after the
static pass settles - the same path that produced the 2.3M triangles in M0 - not a per-frame poll of
title memory. That makes this M1-shaped: readback once, walk, build, drop the staging. The per-frame
rebuild question only applies to whatever is genuinely dynamic.

A confirmation probe (copy one packed structure's arena page to a shared buffer, expect dword 0
80020006) is running before any readback code, so the next step is evidence too.
## 2026-12-02 - M2c: the readback design, with the probe behind it

The probe copied one packed structure's arena page and read the same address in both spaces, live:

```
rt cache probe: one packed structure, title memory against the arena page on the card
  address="0x75d5c0100"  title="0x81020006"  arena="0x80020006"
```

Title memory holds the packed source; the card's arena holds the rehydrated structure. It fired 106 s
after launch, during world load (frame 2,697), and the same run's counters still read `parsed 0,
built 0` - the probe changed nothing.

Design note written before any readback code (`docs/rt-m2c-readback.md`):

- **When**: there is no single placement event - `packed` rises 1,039 -> 1,805 -> 1,791 over 455 s
  while the builder keeps dispatching. So drive a dirty queue from `land()` and read an arena when its
  newest entry is 120 frames old; "settled" becomes a counter, not a guess.
- **What**: `CopyBufferRegion` a dirty 64 MiB arena into a shared CPU buffer, walk it with the M0 code
  (`header_kind`, TRI0/TRI1, zero-area filter), build with the existing `Builder`, drop the staging.
- **Cost, from the dump**: the full directory is 2.20 GiB; only the pages holding the 1,772 recorded
  structures are **208.3 MiB (9.5 %, a 10.6x saving)**, their own extents 157.6 MiB, against M1's 65 MiB
  of BLAS. ~180 ms full and ~17 ms partial at 12 GB/s; the CPU walk is the larger term, so the counters
  print it rather than estimating.
- **Lifetime / invalidation**: arenas live for the process and `land()` early-returns on an unchanged
  title header, so the rehydrated bytes persist; the write-watch catches title writes and re-landing;
  a structure re-created at the same address is caught by a new title header; a later rehydration pass
  keeps a retry list.
- **Rebuild trigger**: treat the set as readback-once. If a five-minute standing session reports zero
  header changes and zero new landings, **delete** the rebuild path rather than keeping it "just in case".

One implementation note worth keeping: the first probe attempt logged nothing because it picked the
oldest packed entry, and a packed entry can outlive its arena page. It now requires a held page.
## 2026-12-02 - M2c works: 1,147 structures held and reused, 76 MiB, no rebuilds

The sample counters settled the churn, and the cache converged:

```
1156 held, 1147 named; built 0, reused 1147, rebuilt 0 this frame; 76.02 MiB held
since start built 1231, reused 1265320, rebuilt 334, dropped 75, stale 75
readback 101.97 ms, 409.6 MB, 3336 landings / 1941 addresses, 1565 headers, 6 regrown,
          1231 built, 76.02 MiB, 0 deferred
failed: no page 67, wide 0, header 1319, builder 0, leak 0
witness 0x704800100: 3 pages, 0 written this frame, 3 refused
sample hit 1265320, miss 73, none 2, state-changed 0
```

- **1,147 structures reused a frame**, 76.02 MiB of compacted BLAS - between M1's 65 MiB (the dump's
  set) and the live set, and in the right order of magnitude.
- **ebuilt 0 and stale 75** standing still: the set is stable, which is what the design needed.
- **The churn was ours**: the sample reads *title* memory, and the title decommits the packed source
  after handing it to the builder, so the old bare-watch verdict called nearly everything stale.
  With the 72-byte content proof, 1,265,320 of 1,265,395 lookups hit.
- **The remaining ailed: header 1319 are eason=version** - the page holds  xffff... or zero at
  read time. That is address reuse between landing and harvest (the title reclaimed it), not a parse
  bug; the regrow path already handles the cases where the header is merely bigger.
- **Cost**: look 3.76-4.08 ms a frame for 1,147 entries (the per-entry sample), eadback 101.97 ms
  cumulative, ring 192 MiB. The look cost is the number to watch next; the readback is amortised.

This is the first time the layer holds a live BLAS set built from the title's own structures. It is not
yet *used* by anything - lowering one trace program is still M2 proper - but the infrastructure that
was the risk is now measured and stable.
## 2026-12-02 - M2: per-ray selection works, and a sentinel bug invalidates two published numbers

**Mechanism, measured.** Two structures, each BLAS wrapped in a one-instance TLAS, the TLAS SRVs in a
heap, indexed per ray with SM 6.6 \ResourceDescriptorHeap[i]\, handed to \TraceRayInline\:

- exact: 65,536 of 65,536 hits, 0 oracle misses;
- **0.271 ns/ray** on the filtered structure set, against **7.91 ns/ray** for the emulated shadow shape -
  **~29x**, and only ~2x the one-BLAS dispatch (0.124 ns/ray);
- two AS objects per structure: a one-instance TLAS is 2,048 B, so 2.24 MiB at 1,147 on top of the
  BLAS set, ~0.9 s to build at load. The container question is closed.

Two traps recorded: a BLAS SRV passed directly returns 0 hits (inline wants a top level, so wrap it),
and the root signature needs \CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED\ or pipeline creation returns
\E_INVALIDARG\.

**The bug, and it is ours.** A sweep over 2/8/64/512/2,196 structures showed the *same* indices failing
at every count, and index 2 failing through the ordinary path too. Cause: **the element array's unused
vertex slots hold \FLT_MAX\**, our extractor accepted those leaves, and the resulting AABB poisoned the
BLAS so nothing could hit it. A triangle outside the header's own bounds (5 % slack) is not geometry;
with that filter:

| structures kept | hit rate | zero-hit indices |
|---:|---:|---:|
| 8 | 100.0 % | none |
| 512 | 97.2 % | 14 |
| 988 | 97.3 % | 26 |

**Corrections to what we published earlier:**
- **2,327,588 triangles is inflated.** 2,196 "static structures" contain only **988** with any valid
  in-bounds triangle; 1,208 had none. The real triangle count is lower and must be re-measured.
- **65.47 MiB of BLAS is inflated** the same way, and the live 76.02 MiB set carries the same poisoned
  entries until the filter is applied there too.

The filter has to go into the M0 extractor **and** the live readback path before the shader lift, or
every picture comparison after it is made against a set with ~20 % un-hittable members.

A residue remains: 26 zero-hit indices at 988, down from 428. That is the next, much smaller question.
## 2026-12-02 - M2 closed: traversal 0.0 ms, builder 2.1 ms, and 43 ms of the RT penalty is not compute

The timing run, per command, with the builder and trace tagged:

```
rt cost (timing run): the structure builder 2.1 ms a frame in 359 commands,
  the node-test programs 0.0 ms in 1, the title's other compute 7.6 ms in 1637
```

- **Traversal: 0.0 ms.** 81 lanes a frame, at 0.27-0.41 ns/ray, is 21-33 ns.
- **Builder: 2.1 ms in 359 real GPU commands** - about 2 % of the frame. A rebuild policy aimed at
  it would chase 2 %, so spillover #1 stops being a priority and the builder question closes.
- **Other compute: 7.6 ms**, which runs with RT off too - the frame's baseline, not RT.

So the RT-specific compute is ~2.1 ms, and **~43 ms of the 45 ms penalty is outside compute**. The
evidence (RT adds arenas and copies; 12 GB card) says memory, so that question is filed under **W1**:
RT-on versus RT-off at the same spot, read the memory lines - room in use/free, evictions, copies MB
and ms, pages that had no copy, and the GPU wait - with ~43 ms as the acceptance scale.

What M2 keeps: the node test translates and emulates; one structure traverses at 0.092 ns/ray on
shadow-shaped rays; per-ray AS selection is 0.27-0.41 ns/ray, exact on two structures and 99.7 % over
2,193; the readback cache holds 1,147 structures at 61.25 MiB, built once and reused with no rebuilds;
two AS objects per structure cost 2.24 MiB.

The thread reopens only if the rank line shows a real workload - millions of lanes in a sun-shadow
scene - and that is now a five-minute check, not a project.