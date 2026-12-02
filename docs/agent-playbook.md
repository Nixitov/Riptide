# Agent playbook

How to work in this repository without losing the thread. Written for an agent that may be compacted
at any turn, and for a contributor who wants to know how decisions get made here.

Read in this order, and stop as soon as you have what you need:

1. `NEXT.md` — the one next action, and the last results with their numbers.
2. `docs/riptide-journal.md` — the append-only record. Search it before you plan anything; most ideas
   here have already been tried and the number that killed them is in there.
3. `docs/riptide-rt-programme.md` — if your work touches ray tracing, the gate and the milestones.
4. `docs/riptide-hard-roads.md` — if you are choosing what to do at all.
5. The code. `docs/findings.md` and `docs/fork-ray-tracing.md` are the map of it.

## The three files that survive a compaction

| file | what it is | when you write it |
|---|---|---|
| `NEXT.md` | the next action and the last three results | **every** work session, at the end |
| `docs/riptide-journal.md` | append-only: what was tried, measured, rejected, with numbers | after each meaningful step |
| `docs/status.md` | done / in progress / blocked, each line with a commit or a log path | when a state changes |

A fresh session must be able to resume from those three plus the repo, with no chat history. If it
cannot, the files are wrong — fix them before doing more work.

## Evidence, or it did not happen

- **A performance number** needs the log path and the command that produced it. `tools/measure.ps1`
  applies the contract (compile hitches and menu frames out, median and p10 in, draw band beside them,
  a delta under 15 % printed as noise).
- **An API fact** needs a primary source with a URL and a date, or the label **UNVERIFIED**.
- **A fix** needs a counter that proves the mechanism fired, plus a same-spot A/B. A counter that fires
  and a frame that does not move means "works, no gain" — that is a result, not a failure.
- **A picture claim** needs `tools/capture-window.ps1` and `tools/picture-proof.ps1`, with the tolerance
  stated. A live scene's idle-camera noise is around 70 on our grid, so a comparison at tolerance 2
  requires a frozen camera.
- **A "not reproducible"** is written as "not reproduced", never as "fixed". Issue #4 is the example.

## One variable, behind a switch, default off

Every change lands as a switch that is off until a measured run says it is worth turning on, and it is
removed from the profile table when neither a counter nor a picture can show a difference. Four of the
last five picture items ended that way, and that is the point.

## Subagents

Use them for independent investigations, one per question, each with a self-contained brief. Require
each to write its findings to a file (a doc, a log, an ADR) and return a short summary. Tell it:

- what it may not do (run the game without `tools/game.lock`; push; touch the tree it does not own),
- when to stop (a stop condition that ends the work honestly),
- what counts as proof.

Keep the main context clean: the subagent's file is the deliverable, not its prose.

## Skills worth loading, by task

- before touching the exe or a binary: `reverse-engineering`, `ida-reverse` / `ghidra-reverse` / `radare2`
- before a format or command stream: `protocol-reverse`
- before a multi-step plan: `writing-plans`, then `executing-plans`
- parallel work: `subagent-driven-development`, `dispatching-parallel-agents`
- before saying done: `verification-before-completion`
- when something fails and the cause is not obvious: `systematic-debugging`, `investigate-first`
- for anything a human will read: `docs-generator`

## The two ways a run lies

1. **An unfocused window** reports a pinned number (30.0 fps in the menu, 14.0 in the world) and a frame
   time several times the layer's own work. Check the focus before quoting fps; the layer's own
   `draws a frame:` line keeps telling the truth.
2. **Entering the world** is a minutes-long tail of 300–500 ms frames that look like gameplay. Use
   `tools/measure.ps1 -WarmupSeconds`, and refuse a pair whose draw bands are apart
   (`-BandTolerance`, `docs/measurements.md`).

## Launching the game unattended

`tools/focus-and-enter.ps1` does it, and the recipe is not optional: attach input to the **foreground**
thread, then send each key three ways (`keybd_event`, `SendInput` with a scan code, `PostMessage`). A
single path fails; four runs proved it. The title reads raw input, so a window that is foreground
without keyboard focus swallows everything and it looks exactly like a game that ignores input.

## Licence and assets

GPL-3.0. Nothing from the title, no assets, no binaries derived from it, no vendored code from the
repositories blocked in the 2026-12-01 DMCA. Local copies may be read and cited; they may not be copied
into the tree.
