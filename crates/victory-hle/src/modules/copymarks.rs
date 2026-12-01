//! The title's `memcpy`/`memmove` imports, bound to our wrappers while the
//! descriptor marks want them (`VICTORY_SLOT_MARKS=1`): after the copy, the
//! slots it wrote in the title's marked view heap are marked, so the heap
//! sync compares them without the fallback's page slice.
//!
//! After ProjectLeonida/mandy 2aea01bc and fa97822a (`crates/leonida-gpu/src/port_descriptors.rs`,
//! GPL-3.0) / Belobug/VIctory-Belobug-AMD d3cf70dc: the six record stores of
//! the table fillers do not see records the title copies as bytes. The title
//! imports both from `VCRUNTIME140.dll` (one address each), so the binder's
//! [`ImportResolver`] is the hook: this wrapper keeps the real function and
//! returns ours, as `fidelityfx::Interpose` does for its API.

use std::sync::atomic::{
    AtomicUsize,
    Ordering::{AcqRel, Acquire},
};

use victory_loader::{ImportResolver, Provenance, Resolution};
use victory_pe::ImportSymbol;

/// The two imports wrapped, in [`REAL`]'s order.
const NAMES: [&str; 2] = ["memcpy", "memmove"];

/// What the title's import was bound to before, per [`NAMES`].
static REAL: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];

/// Binds the title's `memcpy`/`memmove` to the wrappers here while the marks
/// are on, keeping what `inner` bound them to for them to call; otherwise
/// binds as `inner` does.
pub struct Interpose<'a> {
    pub inner: &'a dyn ImportResolver,
}

impl ImportResolver for Interpose<'_> {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        let found = self.inner.resolve(dll, symbol);
        if !victory_gpu::descriptor_marks::on() {
            return found;
        }
        match (&found, symbol) {
            (&Resolution::Found { address, .. }, ImportSymbol::Name { name, .. }) => match interpose(name, address) {
                Some(ours) => Resolution::Found { address: ours, provenance: Provenance::Hle },
                None => found,
            },
            _ => found,
        }
    }
}

/// Keeps `original` as the real `name` and gives ours, if it is one of the
/// two copies. A second, different address for the same name is said and the
/// first kept (the wrapper has one real address).
fn interpose(name: &str, original: usize) -> Option<usize> {
    let i = NAMES.iter().position(|n| n.eq_ignore_ascii_case(name))?;
    match REAL[i].compare_exchange(0, original, AcqRel, Acquire) {
        Ok(_) => tracing::info!(name, original = format_args!("{original:#x}"), "copy marks: the title's copy goes through ours (VICTORY_SLOT_MARKS=1)"),
        Err(seen) if seen != original => tracing::warn!(
            name,
            original = format_args!("{original:#x}"),
            kept = format_args!("{seen:#x}"),
            "copy marks: another address for the same copy; the first is kept"
        ),
        Err(_) => {}
    }
    Some([copy as *const () as usize, shift as *const () as usize][i])
}

type Copy = unsafe extern "system-unwind" fn(*mut u8, *const u8, usize) -> *mut u8;

unsafe extern "system-unwind" fn copy(to: *mut u8, from: *const u8, n: usize) -> *mut u8 {
    // SAFETY: the title's copy, by the function it asked for.
    unsafe { copied(0, to, from, n) }
}

unsafe extern "system-unwind" fn shift(to: *mut u8, from: *const u8, n: usize) -> *mut u8 {
    // SAFETY: as above.
    unsafe { copied(1, to, from, n) }
}

/// # Safety
/// `which`'s real function copies as `memcpy`/`memmove` does; the rest are
/// the title's.
#[inline]
unsafe fn copied(which: usize, to: *mut u8, from: *const u8, n: usize) -> *mut u8 {
    let real = REAL[which].load(Acquire);
    if real == 0 {
        return to;
    }
    // SAFETY: the function noted by `interpose` before the title ran.
    let real: Copy = unsafe { std::mem::transmute(real) };
    // SAFETY: by the caller.
    let out = unsafe { real(to, from, n) };
    victory_gpu::descriptor_marks::mark_copied(to as u64, n);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_copies_are_taken() {
        use std::sync::atomic::Ordering::Relaxed;
        assert!(interpose("memcpy", 0x1234).is_some());
        assert!(interpose("MEMMOVE", 0x5678).is_some());
        assert!(interpose("memset", 0x9abc).is_none());
        assert!(interpose("memcmp", 0xdef0).is_none());
        assert_eq!(REAL[0].load(Relaxed), 0x1234);
        assert_eq!(REAL[1].load(Relaxed), 0x5678);
        REAL[0].store(0, Relaxed);
        REAL[1].store(0, Relaxed);
    }
}
