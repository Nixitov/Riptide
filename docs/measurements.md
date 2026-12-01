# Measuring a change

This document exists because we got it wrong. A quoted "13.2 fps at 6k draws" was
a median over frame lines that included standing still; the same build moving did
**7–9 fps**. Half the difference between two builds can be the difference between
two poses. Everything below is written to stop that.

## The four lines to collect

For the median frame, and for the worst frame that is not a compile hitch:

1. **The frame line** — `N fps, X ms/frame (… preparing: copies …; … on the GPU; …
   copying back …), D draws/frame, dropped … (M being made)`.
2. **The preparing split** — `preparing per frame, the submitting thread: …` — which
   line grew or shrank.
3. **The card's clock** — `nothing of ours queued X ms (the card about N % busy …)`.
   This is the honest GPU number; the "on the GPU" field in the frame line is wall
   time and can read 90 ms while the card is 9 % busy.
4. **The line specific to your change** — the counter that proves the mechanism. If
   your change has no such line, write one before you write the fix.

## The protocol

1. **Same save, same route, same time of day.** Lighting and streaming differ
   enormously between day and night, and between two areas.
2. **Click into the game window.** An unfocused title throttles itself and pins at
   an exact fps (14.0 was our repeated false result). A number that does not move
   with the scene is a throttle, not a measurement.
3. **Run 60 seconds moving.** Walking or driving through the same stretch. Then, if
   the question is about picture rather than speed, stand still and take a second
   number — and label both.
4. **Discard frames where pipelines were being made** (`dropped … (N being made)`
   with N > 0). Those are compile hitches, not rendering.
5. **Warm the cache first.** A fresh translation invalidates every comparison; a
   session after `victory warm` is the only one worth quoting.
6. **Change one thing.** If two switches moved, you learned nothing.

## Comparing two builds

- Quote the **median** and the **10th percentile** of the frame lines, not the best
  frame. Peaks are for anecdotes; medians are for decisions.
- Give the **draw count band** (3k+, 6k+, 9k+). The same build differs by 2× across
  bands.
- Give the **variance**: if the two runs differ by less than ~15 %, run each one more
  time before believing it.
- A picture claim needs a screenshot at the same spot and the same time of day, or it
  is an impression. Both are allowed; say which one you are giving.

## Reading a proof counter

A fix is not credited because the bug stopped; it is credited because the counter
says the mechanism fired and then stopped.

- `VICTORY_CROSS_SETTLE`: `crossed ranges … submissions settled`. Reading 0.0 for a
  whole session means the theory does not apply — as happened here.
- `VICTORY_STAGING_RING`: `N staging rewrites met an earlier upload still on the
  card, M waited for by the ring`.
- `VICTORY_DOUBLE_WINDOW`: `title buffers … refreshes … MB written under a flight
  that reads them … copies given a second side`.

If a counter reads zero in the configuration you claim to have fixed, the honest
conclusion is "not reproduced", not "fixed".

## Pitfalls we have already hit

- **A median over mixed poses** — the mistake above.
- **A throttled window** — exact 14.0 fps, 2 % card busy.
- **A first run after a build** — 654 draws dropped while pipelines compiled; the
  same build is fine on the second launch.
- **Two switches from the same profile inheritance** — a chained profile once lost
  the console setting and ran Series S with frame generation while we thought we
  were testing parity. Print the resolved profile before every session.
- **The GPU field taken at face value** — use the card-clock line instead.
- **Cross-machine numbers** — another card's absolute fps does not transfer; only
  the delta of a change on the same machine does.
