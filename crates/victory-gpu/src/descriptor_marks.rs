//! Renderer port: the title's writes of descriptor records into its
//! shader-visible view heap say which slots they wrote, and the per-frame look
//! at every changed heap page goes (`VICTORY_SLOT_MARKS=1`, off by default;
//! read in [`on`]).
//!
//! After ProjectLeonida/mandy 2aea01bc and fa97822a (`crates/leonida-gpu/src/port_descriptors.rs`,
//! GPL-3.0) / Belobug/VIctory-Belobug-AMD d3cf70dc (introduced in 9997d25): the
//! six stores that fill the title's descriptor tables are patched by
//! `victory-loader`'s `descriptor_sites` to set a byte per slot and per 128
//! slots in [`MARKS`], and [`crate::descriptor::sync_heaps`] takes the marked
//! slots in place of the changed pages, comparing and making only those.
//!
//! The marks are **approximate**: the six stores, our own descriptor calls
//! and the title's imported `memcpy`/`memmove` are told, but a copy the
//! compiler inlined, another copy API, `memset`, or a loop of the title's own
//! is not. So the switch is off by default,
//! and while it is on a safety net asks the write watch for one page slice of
//! the heap at an asking (every [`every`] frames) and compares those pages
//! whole, as before; a view record found there that no mark told of is made
//! and counted ([`missed`]). A missed mark can therefore show a stale
//! descriptor until its slice comes round — the whole heap every [`slices`] ×
//! [`every`] frames — but it cannot stay stale for good. With the switch off nothing is patched, adopted or counted, and
//! `sync_heaps` takes the page route exactly as before.
//!
//! Our own writes are marked too ([`mark`], from `descriptor::mirror`), and
//! the title's `memcpy`/`memmove` destinations ([`mark_copied`], from
//! `victory-hle`'s `copymarks`; whole 32-byte records whose first word is a
//! view's only), so the fallback does not report them as missed.
//!
//! The fallback's slice turns with the **rendered** frame (`queue::presents_so_far`),
//! not the title's origin tokens, and each written range it takes from the
//! watch is compared as that range, not as the 64 KiB page around it.

use std::sync::atomic::{
    AtomicPtr, AtomicU8, AtomicU64, AtomicUsize,
    Ordering::{AcqRel, Acquire, Relaxed, Release},
};

/// Whether the marks are on: `VICTORY_SLOT_MARKS=1` (off without it).
pub fn on() -> bool {
    crate::asked_for!("VICTORY_SLOT_MARKS")
}

/// What the patched stores read (`victory-loader`'s `descriptor_sites`,
/// [`MARKS_LEN`](../../victory_loader/descriptor_sites/constant.MARKS_LEN.html)
/// bytes): the heap's first byte, its length (0: none), the map of slots, the
/// map of chunks of [`CHUNK`] slots.
#[repr(C)]
pub struct Marks {
    start: AtomicU64,
    len: AtomicU64,
    slots: AtomicPtr<AtomicU8>,
    chunks: AtomicPtr<AtomicU8>,
}

const _: () = assert!(size_of::<Marks>() == 32);

pub static MARKS: Marks = Marks {
    start: AtomicU64::new(0),
    len: AtomicU64::new(0),
    slots: AtomicPtr::new(std::ptr::null_mut()),
    chunks: AtomicPtr::new(std::ptr::null_mut()),
};

/// Slots a byte of the map of chunks stands for (4 KiB of records).
const CHUNK: usize = 128;

/// Where the stores' cells are, for `descriptor_sites::apply`.
pub fn marks_address() -> usize {
    std::ptr::from_ref(&MARKS) as usize
}

/// The title's image (base, size), how many of its stores were patched, and
/// how many there are.
static IMAGE: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

/// Told by the launcher: `patched` of the title's `wanted` record stores in
/// the image at `base` (`size` bytes) mark their slots.
pub fn hooked(base: usize, size: usize, patched: usize, wanted: usize) {
    IMAGE[0].store(base, Relaxed);
    IMAGE[1].store(size, Relaxed);
    IMAGE[2].store(patched, Relaxed);
    IMAGE[3].store(wanted, Relaxed);
}

/// The heap whose slots are marked.
struct Adopted {
    start: u64,
    count: usize,
    slots: &'static [AtomicU8],
    chunks: &'static [AtomicU8],
    /// Slots whose mark was laid by a title `memcpy`/`memmove` ([`mark_copied`]).
    copies: &'static [AtomicU8],
}

static ADOPTED: std::sync::RwLock<Option<Adopted>> = std::sync::RwLock::new(None);

/// A placed shader-visible view heap of `count` records at `start`: the first
/// such is the one whose slots are marked. Whether it is.
pub(crate) fn adopt(start: u64, count: u32) -> bool {
    // A heap small enough to be a table of one draw's is cheap by its pages;
    // the title's main view heap (hundreds of thousands of slots) is the one
    // worth marks, wherever it comes in the order.
    const ADOPT_AT_LEAST: usize = 100_000;
    // All of them, or the page route: a store left unpatched would need the
    // fallback for a whole class of records, and the fallback is a slice.
    if !on() || IMAGE[3].load(Relaxed) == 0 || IMAGE[2].load(Relaxed) != IMAGE[3].load(Relaxed) || (count as usize) < ADOPT_AT_LEAST {
        return false;
    }
    adopt_now(start, count)
}

/// [`adopt`] without the switches, for the test below.
fn adopt_now(start: u64, count: u32) -> bool {
    let mut adopted = ADOPTED.write().unwrap_or_else(|e| e.into_inner());
    if adopted.is_some() {
        tracing::info!(start = format_args!("{start:#x}"), count, "slot marks: another placed view heap, looked at by its pages as before");
        return false;
    }
    let count = count as usize;
    let leak = |n: usize| -> &'static [AtomicU8] { Box::leak((0..n).map(|_| AtomicU8::new(0)).collect()) };
    // (Never freed: a store of the title's may be marking while the heap
    // goes; a few MB at most.)
    let slots = leak(count);
    let chunks = leak(count.div_ceil(CHUNK));
    let copies = leak(count);
    COPIES_PTR.store(copies.as_ptr().cast_mut(), Release);
    MARKS.slots.store(slots.as_ptr().cast_mut(), Release);
    MARKS.chunks.store(chunks.as_ptr().cast_mut(), Release);
    MARKS.start.store(start, Release);
    // Last: a store that sees a length sees the rest.
    MARKS.len.store(count as u64 * 32, Release);
    *adopted = Some(Adopted { start, count, slots, chunks, copies });
    tracing::info!(
        start = format_args!("{start:#x}"),
        count,
        stores = IMAGE[2].load(Relaxed),
        "slot marks: the title's view heap's slots are told by its record stores and our calls (VICTORY_SLOT_MARKS)"
    );
    true
}

/// The heap at `start` goes: nothing more is marked for it.
pub(crate) fn let_go(start: u64) {
    let mut adopted = ADOPTED.write().unwrap_or_else(|e| e.into_inner());
    if adopted.as_ref().is_some_and(|a| a.start == start) {
        MARKS.len.store(0, Release);
        *adopted = None;
        tracing::info!(start = format_args!("{start:#x}"), "slot marks: the marked view heap went");
    }
}

/// Whether the heap at `start` is the one whose slots are marked and the
/// switch is on (the page route is taken otherwise).
pub(crate) fn adopted(start: u64) -> bool {
    on() && ADOPTED.read().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|a| a.start == start)
}

/// Marks the slot at `handle` (a record our own calls wrote), if it is in the
/// marked heap.
#[inline]
pub(crate) fn mark(handle: u64) {
    let len = MARKS.len.load(Acquire);
    if len == 0 {
        return;
    }
    let at = handle.wrapping_sub(MARKS.start.load(Relaxed));
    if at >= len {
        return;
    }
    mark_slot((at / 32) as usize);
    MARKED_BY_US.fetch_add(1, Relaxed);
}

/// Marks slot `slot` of the marked heap (in it: checked by the caller).
#[inline]
fn mark_slot(slot: usize) {
    // SAFETY: the maps are leaked, as long as the length says.
    unsafe {
        (*MARKS.slots.load(Relaxed).add(slot)).store(1, Release);
        (*MARKS.chunks.load(Relaxed).add(slot / CHUNK)).store(1, Release);
    }
}

/// The map of the slots a title copy marked ([`mark_copied`]).
static COPIES_PTR: AtomicPtr<AtomicU8> = AtomicPtr::new(std::ptr::null_mut());

/// A title `memcpy`/`memmove` wrote `len` bytes at `dst` (after the copy):
/// marks each **whole** 32-byte record inside the marked heap whose first
/// word is a view's. Calls that miss the heap, or copy part of a record,
/// mark nothing.
pub fn mark_copied(dst: u64, len: usize) {
    let marks_len = MARKS.len.load(Acquire);
    if marks_len == 0 || len < 32 {
        return;
    }
    let start = MARKS.start.load(Relaxed);
    let end = start.saturating_add(marks_len);
    let lo = dst.max(start);
    let hi = dst.saturating_add(len as u64).min(end);
    if hi.saturating_sub(lo) < 32 {
        return;
    }
    let first = ((lo - start).div_ceil(32)) as usize;
    let last = ((hi - start) / 32) as usize;
    let copies = COPIES_PTR.load(Relaxed);
    if first >= last || copies.is_null() {
        return;
    }
    COPIES[0].fetch_add(1, Relaxed);
    let mut marked = 0;
    for slot in first..last {
        let at = start + slot as u64 * 32;
        // SAFETY: the copy just wrote [lo, hi), and this record lies whole in it.
        if unsafe { (at as *const u32).read_unaligned() } == crate::descriptor::VIEW_TAG {
            // The copy's bit first: a taking that sees the slot sees it too.
            // SAFETY: the copies map is leaked, `count` bytes.
            unsafe { (*copies.add(slot)).store(1, Release) };
            mark_slot(slot);
            marked += 1;
        }
    }
    COPIES[1].fetch_add(marked, Relaxed);
}

/// Whether slot `index`'s mark is set (told, not yet taken).
#[allow(dead_code)]
fn marked(a: &Adopted, index: u32) -> bool {
    a.slots.get(index as usize).is_some_and(|s| s.load(Acquire) != 0)
}

/// The marked slots of the heap at `start`, each mark cleared, as runs of
/// slots `(first, count)` in order; `None` if it is not the marked heap.
pub(crate) fn take(start: u64) -> Option<Vec<(u32, u32)>> {
    let began = std::time::Instant::now();
    let adopted = ADOPTED.read().unwrap_or_else(|e| e.into_inner());
    let a = adopted.as_ref().filter(|a| a.start == start)?;
    let mut runs: Vec<(u32, u32)> = Vec::new();
    let mut n = 0u64;
    for (c, chunk) in a.chunks.iter().enumerate() {
        if chunk.load(Relaxed) == 0 {
            continue;
        }
        // Cleared before its slots are read: a mark set meanwhile sets it again.
        chunk.swap(0, AcqRel);
        let first = c * CHUNK;
        for (i, slot) in a.slots[first..(first + CHUNK).min(a.count)].iter().enumerate() {
            if slot.load(Relaxed) == 0 || slot.swap(0, AcqRel) == 0 {
                continue;
            }
            let index = (first + i) as u32;
            n += 1;
            if a.copies.get(index as usize).is_some_and(|c| c.swap(0, AcqRel) != 0) {
                TAKEN_COPY.fetch_add(1, Relaxed);
            }
            match runs.last_mut() {
                Some((at, len)) if *at + *len == index => *len += 1,
                _ => runs.push((index, 1)),
            }
        }
    }
    TAKEN[0].fetch_add(n, Relaxed);
    TAKEN[1].fetch_add(1, Relaxed);
    TAKEN[2].fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
    Some(runs)
}

/// Slots between two parts are never read with them: an unwritten slot must
/// not read as changed because its neighbour was. (Adjacent parts still
/// merge; only a real gap keeps them apart.)
const COALESCE_SLOTS: u64 = 0;

/// The parts of the heap `sync_heaps` looks at, `(from, to)` in bytes, in
/// order and apart from one another (parts that read the same slots at once
/// would race on the records last seen): the slot runs `runs` (`(first,
/// count)`, in order) and the fallback's written byte `ranges`, each only
/// its own range; only adjacent parts merge ([`COALESCE_SLOTS`]). Slots past
/// `mirrored_count` and bytes outside `[start, end)` are left out.
pub(crate) fn plan_parts(
    start: u64,
    end: u64,
    step: u64,
    mirrored_count: u32,
    runs: &[(u32, u32)],
    ranges: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let mirrored = u64::from(mirrored_count);
    // (first slot, past the last slot, a written range)
    let mut slots: Vec<(u64, u64, bool)> = Vec::with_capacity(runs.len() + ranges.len());
    for &(first, n) in runs {
        let (first, last) = (u64::from(first), (u64::from(first) + u64::from(n)).min(mirrored));
        if first < last {
            slots.push((first, last, false));
        }
    }
    for &(from, to) in ranges {
        let (from, to) = ((from as u64).max(start), (to as u64).min(end));
        if from >= to {
            continue;
        }
        // The slots that begin in the written range: one that straddles its
        // start is left to the range that holds its first byte (as before).
        let (first, last) = ((from - start).div_ceil(step), ((to - start).div_ceil(step)).min(mirrored));
        if first < last {
            slots.push((first, last, true));
        }
    }
    slots.sort_unstable_by_key(|&(first, last, _)| (first, last));
    let mut merged: Vec<(u64, u64, bool)> = Vec::with_capacity(slots.len());
    for (first, last, check) in slots {
        match merged.last_mut() {
            Some((_, to, was)) if first <= *to + if *was || check { 0 } else { COALESCE_SLOTS } => {
                *to = (*to).max(last);
                *was |= check;
            }
            _ => merged.push((first, last, check)),
        }
    }
    merged
        .into_iter()
        .map(|(first, last, _)| (start as usize + (first * step) as usize, start as usize + (last * step) as usize))
        .collect()
}

/// Whether slot `index` is in one of `taken` (runs of slots, in order, apart).
pub(crate) fn was_taken(taken: &[(u32, u32)], index: u32) -> bool {
    let at = taken.partition_point(|&(first, _)| first <= index);
    at > 0 && {
        let (first, n) = taken[at - 1];
        index - first < n
    }
}

/// The page slices one full pass over the heap is cut into
/// (`VICTORY_SLOT_MARKS_SLICES=<n>`, 8 if not given; at least 1: the whole
/// heap at an asking, the old ask).
fn slices() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::var("VICTORY_SLOT_MARKS_SLICES").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(8usize).max(1))
}

/// Rendered frames between askings of the write watch for a fallback slice
/// (`VICTORY_SLOT_MARKS_EVERY=<frames>`, 1 if not given: every rendered
/// frame). The whole heap comes round every [`slices`] × this frames.
fn every() -> u64 {
    static N: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *N.get_or_init(|| std::env::var("VICTORY_SLOT_MARKS_EVERY").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(1u64).max(1))
}

/// The rendered frame whose fallback slice was last asked for (one asking a
/// frame, however many rounds of the heaps' records the frame has).
static LAST_SLICE_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);
/// The slice index of the last asking.
static USED_SLICE: AtomicUsize = AtomicUsize::new(usize::MAX);

/// The fallback's written byte ranges to compare this rendered frame: one
/// page slice of `[start, end)`, asked of the write watch, each range only
/// its own bytes (a 4 KiB part, as the watch reports it, not its 64 KiB
/// page); no ranges if another round of this frame already asked. The whole
/// heap comes round every [`slices`] × [`every`] rendered frames.
pub(crate) fn fallback_ranges(written: &crate::watch::Tracked, start: u64, end: u64, rendered: u64) -> Vec<(usize, usize)> {
    let rendered = rendered.max(1);
    if rendered % every() != 0 || LAST_SLICE_FRAME.swap(rendered, Relaxed) == rendered {
        return Vec::new();
    }
    let page = crate::watch::PAGE as u64;
    let first_page = start / page;
    let last_page = end.div_ceil(page);
    let total = last_page.saturating_sub(first_page) as usize;
    if total == 0 {
        return Vec::new();
    }
    let used = total.min(slices());
    let per = total.div_ceil(used).max(1);
    let index = ((rendered / every()) as usize) % used;
    USED_SLICE.store(index, Relaxed);
    let from_page = first_page + (index * per) as u64;
    let to_page = (from_page + per as u64).min(last_page);
    if index + 1 >= used {
        FULL.fetch_add(1, Relaxed);
    }
    let (from, to) = (((from_page * page).max(start)) as usize, ((to_page * page).min(end)) as usize);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    if from < to {
        let began = std::time::Instant::now();
        for (a, b) in written.take(from, to) {
            let (a, b) = (a.max(from), b.min(to));
            if a < b {
                ranges.push((a, b));
            }
        }
        ASKED_NS.fetch_add(began.elapsed().as_nanos() as u64, Relaxed);
    }
    ranges.sort_unstable();
    ranges.dedup();
    CHECKED[0].fetch_add(ranges.len() as u64, Relaxed);
    ranges
}

/// The slice index the fallback last asked for (`usize::MAX`: none yet).
pub(crate) fn slice_used() -> usize {
    USED_SLICE.load(Relaxed)
}

/// The fallback found a changed record at `index` that no mark told of: a
/// view record is counted apart from the allocator's other data.
pub(crate) fn missed(view: bool) {
    CHECKED[if view { 1 } else { 2 }].fetch_add(1, Relaxed);
}

/// Slots `sync_heaps` compared of the marked heap this frame.
pub(crate) fn compared(n: u64) {
    COMPARED.fetch_add(n, Relaxed);
}

/// Slots marked by our own calls since the last line.
static MARKED_BY_US: AtomicU64 = AtomicU64::new(0);
/// Since the last line: slots taken, takings, nanoseconds taking.
static TAKEN: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Since the last line: taken slots whose mark was laid by a title copy.
static TAKEN_COPY: AtomicU64 = AtomicU64::new(0);
/// Since the last line: title copies into the heap, records they marked.
static COPIES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Since the last line: slots compared of the marked heap.
static COMPARED: AtomicU64 = AtomicU64::new(0);
/// Since the last line: fallback written ranges compared, view records no
/// mark told of, other records changed (not views).
static CHECKED: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
/// Since the last line: full passes over the heap completed.
static FULL: AtomicU64 = AtomicU64::new(0);
/// Since the last line: nanoseconds asking the write watch for a slice.
static ASKED_NS: AtomicU64 = AtomicU64::new(0);
/// Since the start: slots taken, compared, full passes.
static ALL: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// With the frame line: what the marks did per frame over `frames`.
pub(crate) fn line(frames: f64) {
    if !on() {
        return;
    }
    let [taken, takings, ns] = [0, 1, 2].map(|i| TAKEN[i].swap(0, Relaxed));
    let taken_copy = TAKEN_COPY.swap(0, Relaxed);
    let [copy_calls, copy_marked] = [0, 1].map(|i| COPIES[i].swap(0, Relaxed));
    let ours = MARKED_BY_US.swap(0, Relaxed);
    let compared = COMPARED.swap(0, Relaxed);
    let [pages, missed_views, missed_other] = [0, 1, 2].map(|i| CHECKED[i].swap(0, Relaxed));
    let asked_ns = ASKED_NS.swap(0, Relaxed);
    let full = FULL.swap(0, Relaxed);
    let slices = slices();
    let slice = slice_used();
    let slice = (slice != usize::MAX).then_some(slice);
    ALL[0].fetch_add(taken, Relaxed);
    ALL[1].fetch_add(compared, Relaxed);
    ALL[2].fetch_add(full, Relaxed);
    if IMAGE[2].load(Relaxed) != IMAGE[3].load(Relaxed) || IMAGE[3].load(Relaxed) == 0 {
        tracing::info!(
            "slot marks (VICTORY_SLOT_MARKS=1): not working, {} of the title's {} record stores patched",
            IMAGE[2].load(Relaxed),
            IMAGE[3].load(Relaxed)
        );
        return;
    }
    if ADOPTED.read().unwrap_or_else(|e| e.into_inner()).is_none() {
        tracing::info!("slot marks (VICTORY_SLOT_MARKS=1): the title's stores are patched, no placed view heap of 100,000 slots adopted yet");
        return;
    }
    tracing::info!(
        "slot marks (VICTORY_SLOT_MARKS=1, {slices} page slices) per frame: {:.0} slots marked by the title's {} stores, our calls \
         and its copies ({:.0} by ours, {} of the taken from copies); {:.1} title copy calls into the heap, {:.0} records they marked; \
         {:.1} takings in {:.3} ms taking; {:.0} slots compared of the marked heap; fallback (slice {:?}): {:.1} written ranges \
         compared, {:.2} view records no mark told of (made now), {:.0} other records changed, {:.2} ms asking the watch; {:.2} full \
         passes over the heap a frame; since the start: {} slots marked, {} compared, {} full passes",
        taken as f64 / frames,
        IMAGE[2].load(Relaxed),
        ours as f64 / frames,
        taken_copy as f64 / frames,
        copy_calls as f64 / frames,
        copy_marked as f64 / frames,
        takings as f64 / frames,
        ns as f64 / 1e6 / frames,
        compared as f64 / frames,
        slice,
        pages as f64 / frames,
        missed_views as f64 / frames,
        missed_other as f64 / frames,
        asked_ns as f64 / 1e6 / frames,
        full as f64 / frames,
        ALL[0].load(Relaxed),
        ALL[1].load(Relaxed),
        ALL[2].load(Relaxed),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_layout_is_what_the_stores_read() {
        assert_eq!(size_of::<Marks>(), 32);
        assert_eq!(std::mem::offset_of!(Marks, start), 0);
        assert_eq!(std::mem::offset_of!(Marks, len), 8);
        assert_eq!(std::mem::offset_of!(Marks, slots), 16);
        assert_eq!(std::mem::offset_of!(Marks, chunks), 24);
    }

    #[test]
    fn parts_are_apart_and_the_gaps_closed() {
        // Ten thousand slots: five of the watch's 64 KiB pages.
        let (start, end, step) = (0x10_0000u64, 0x10_0000 + 10_000 * 32, 32u64);
        let at = |slot: u64| (start + slot * step) as usize;
        // Runs 5-6, 20, 300-301: each is its own part; an unwritten slot
        // between them is not read.
        let runs = [(5, 2), (20, 1), (300, 2)];
        let parts = plan_parts(start, end, step, 10_000, &runs, &[]);
        assert_eq!(parts, [(at(5), at(7)), (at(20), at(21)), (at(300), at(302))]);
        // A run past the mirrored count is cut, a run wholly past is gone.
        let parts = plan_parts(start, end, step, 302, &[(300, 5), (400, 1)], &[]);
        assert_eq!(parts, [(at(300), at(302))]);
        // A written 64 KiB page (2,048 slots, from slot 6,144) holds the runs
        // inside it, and is one part.
        let page = start as usize + 3 * crate::watch::PAGE;
        let parts = plan_parts(start, end, step, 10_000, &[(6145, 2), (6200, 10)], &[(page, page + crate::watch::PAGE)]);
        assert_eq!(parts, [(page, page + crate::watch::PAGE)]);
        // A written range of one slot compares that slot only: its neighbours
        // on the page are not made parts.
        let parts = plan_parts(start, end, step, 10_000, &[], &[(at(100), at(101))]);
        assert_eq!(parts, [(at(100), at(101))]);
        // Disjoint, ascending, in any case.
        let ranges = [(at(128), at(128) + crate::watch::PAGE), (at(4096), at(4096) + crate::watch::PAGE)];
        let parts = plan_parts(start, end, step, 10_000, &[(0, 3), (2000, 100), (9000, 50)], &ranges);
        assert!(parts.windows(2).all(|w| w[0].1 <= w[1].0), "{parts:?}");
        assert!(parts.iter().all(|&(from, to)| from >= at(0) && to <= end as usize && from < to));
        // A range past the heap's end is cut to it.
        let parts = plan_parts(start, end, step, 10_000, &[], &[(end as usize - 64, end as usize)]);
        assert_eq!(parts, [(at(9998), at(10_000))]);
        assert!(plan_parts(start, end, step, 0, &runs, &[(at(0), at(0) + 64)]).is_empty());
    }

    /// A title copy marks only whole view records in the heap, and the taken
    /// marks say they came from copies. (The maps are statics: one test.)
    #[test]
    fn copies_mark_only_whole_view_records() {
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc};
        // SAFETY: fresh memory of our own; the maps outlive it (leaked).
        unsafe {
            let mem = VirtualAlloc(std::ptr::null(), 0x10000, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) as *mut u8;
            assert!(!mem.is_null());
            let start = mem as u64 + 0x1000;
            assert!(adopt_now(start, 1000));
            let put = |slot: usize, view: bool| {
                let at = mem.add(0x1000 + slot * 32);
                std::ptr::write_bytes(at, 0x5a, 32);
                if view {
                    (at as *mut u32).write_unaligned(crate::descriptor::VIEW_TAG);
                }
            };
            for slot in 40..=44 {
                put(slot, slot != 44);
            }
            mark_copied(start + 40 * 32, 32); // one whole view record
            mark_copied(start + 41 * 32, 24); // part of a record: nothing
            mark_copied(start + 42 * 32, 40); // 42 whole, 43 part
            mark_copied(start + 44 * 32 + 8, 32); // no record boundary: nothing
            mark_copied(start + 44 * 32, 32); // whole, but not a view
            assert_eq!(take(start).unwrap(), [(40, 1), (42, 1)]);
            assert_eq!(TAKEN_COPY.load(Relaxed), 2);
            let_go(start);
        }
    }

    #[test]
    fn a_taken_slot_is_found_in_its_run() {
        let taken = [(5, 2), (300, 1), (999, 1)];
        for (index, yes) in [(4, false), (5, true), (6, true), (7, false), (300, true), (301, false), (998, false), (999, true), (1000, false)] {
            assert_eq!(was_taken(&taken, index), yes, "{index}");
        }
        assert!(!was_taken(&[], 0));
    }
}
