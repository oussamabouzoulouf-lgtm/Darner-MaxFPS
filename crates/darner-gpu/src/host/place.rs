//! The title's buffer copies, done on the card at their place in the list
//! (`DARNER_COPIES_IN_PLACE`, on by default; `0`: all at submission, on the
//! CPU, as before).
//!
//! A buffer copy was done in title memory when its list was submitted, before
//! any draw of the submission ran, and the host copies refreshed after it.
//! That is another order than the list's: draws ahead of the copy read what
//! it put; of two copies to the same bytes with a draw behind each, both
//! draws read the second; a source that a dispatch of the same submission
//! writes first was read as it was before it; and a destination the
//! submissions in the air still read changed under them (where its host copy
//! has one side only, `crate::shadow::card_all`).
//!
//! Now the list copies, in the destination's host copy: out of the source's
//! host copy where shaders write that one, else out of upload memory of the
//! list that takes the source's bytes when the list is submitted (a source
//! shaders never wrote is the title's CPU's, or a copy's put there earlier in
//! the submission). What is written there is a shader's write from then on:
//! the bytes are declared, and what the card made of them is put into title
//! memory before the title is told of the submission.
//!
//! Title memory takes the copy at submission as well, as it did: fills of
//! upload memory, textures and host copies that lie over the same bytes read
//! it there. The reference of the destination's host copy takes the same
//! bytes ([`Shadow::placed_copy`]), so what the landing finds is what the card
//! made of them afterwards (a counter copied to zero and counted up; a source
//! that a shader wrote in between), and nothing is sent up over it. Where
//! flights in the air may write the source or the destination this is left to
//! the landing: what they wrote is not in title memory yet, and what they
//! will put there must not stand over this copy's bytes. If a step of the
//! submission reads the destination on the CPU, it waits for them instead
//! ([`Placed::waits`]).
//!
//! Copies to memory that has no host copy yet are done as before: nothing on
//! the card has read or written it. So are those of more than 8 MiB out of
//! memory shaders do not write (streaming). With `DARNER_BVH_SIZE_COPY=1`,
//! a small one out of the ray-tracing builder's compacted sizes is done when
//! its list has run instead ([`late_size_copy`]).

use super::*;
use crate::shadow::Shadow;

pub(super) fn on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DARNER_COPIES_IN_PLACE").is_none_or(|v| v != "0"))
}

/// The most bytes copied out of memory shaders do not write.
const MOST: usize = 8 << 20;

/// Since the last frame-rate line: copies at their place, their bytes, those
/// out of a host copy, texture copies out of one, and fills that took a
/// copy's bytes ([`forwards`]).
pub(super) static STATS: [std::sync::atomic::AtomicU64; 5] = [const { std::sync::atomic::AtomicU64::new(0) }; 5];

/// Constants read on the card directly from a placed copy's host copy.
pub(super) static CONSTANTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The buffers of placed constants ([`HostList::place_constant`]) that went
/// back to the card's scratch pool once their list had run, and those still
/// shown by a descriptor slot then, which were let go as before, and of those
/// the ones that went back to the pool later, once no slot showed them
/// (`DARNER_PLACED_REUSE=1`).
pub(super) static PLACED_POOL: [std::sync::atomic::AtomicU64; 3] = [const { std::sync::atomic::AtomicU64::new(0) }; 3];

/// `DARNER_PLACED_REUSE=1` (off, under test): a placed constants' buffer a
/// descriptor slot still shows when its list is reset is kept aside, and goes
/// back to the card's scratch pool once the slot is written again and holds it
/// no more, instead of being let go then. Without it nearly every placed
/// constant took a new buffer: a 10-minute RX 6700 XT run made 34,454 buffers
/// for lists (126 s of making, 37 s waiting for them to be resident) with 640
/// taken from the pool and 32,196 let go as held by a slot; RDNA 2 cards lost
/// the device in such runs (a lead, after a player's report).
fn placed_reuse() -> bool {
    crate::asked_for!("DARNER_PLACED_REUSE")
}

/// The buffers [`placed_back`] keeps aside under [`placed_reuse`], until no slot
/// shows them. At most [`HELD_MOST`]: past it the oldest are let go as before.
static HELD: Mutex<Vec<(ID3D12Resource, u64)>> = Mutex::new(Vec::new());
const HELD_MOST: usize = 8192;

/// Whether constant buffers reading bytes written earlier in the same list by
/// [`HostList::place_copy`] are snapshotted on the GPU (`DARNER_PLACED_CONSTANTS=0`: off).
fn placed_constants() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| on() && std::env::var_os("DARNER_PLACED_CONSTANTS").is_none_or(|v| v != "0"))
}

/// Sub-mode bitflags for `DARNER_NARROW_BARRIERS` (off by default).
///
/// Accepts `1`/`all`/`on`/`true` to enable all paths, `0`/`off`/`false`/`none`
/// (or empty/unset) to disable, or a comma-separated combination of
/// `place`, `groups`, `legacy`, and `sync` to isolate individual paths.
const NARROW_PLACE: u8 = 1 << 0;
const NARROW_GROUPS: u8 = 1 << 1;
const NARROW_LEGACY: u8 = 1 << 2;
const NARROW_SYNC: u8 = 1 << 3;
const NARROW_ALL: u8 = NARROW_PLACE | NARROW_GROUPS | NARROW_LEGACY | NARROW_SYNC;

fn parse_narrow_barriers(raw: Option<&str>) -> u8 {
    let Some(raw) = raw else {
        return 0;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("0")
        || trimmed.eq_ignore_ascii_case("off")
        || trimmed.eq_ignore_ascii_case("false")
        || trimmed.eq_ignore_ascii_case("none")
    {
        return 0;
    }
    if trimmed == "1"
        || trimmed.eq_ignore_ascii_case("all")
        || trimmed.eq_ignore_ascii_case("on")
        || trimmed.eq_ignore_ascii_case("true")
    {
        return NARROW_ALL;
    }
    let mut mask = 0u8;
    for token in trimmed.split([',', '+']) {
        match token.trim().to_ascii_lowercase().as_str() {
            "place" => mask |= NARROW_PLACE,
            "groups" => mask |= NARROW_GROUPS,
            "legacy" => mask |= NARROW_LEGACY,
            "sync" => mask |= NARROW_SYNC,
            "all" | "1" => mask |= NARROW_ALL,
            _ => {}
        }
    }
    mask
}

/// Active sub-mode bitmask for `DARNER_NARROW_BARRIERS`.
pub(crate) fn narrow_mask() -> u8 {
    static MASK: OnceLock<u8> = OnceLock::new();
    *MASK.get_or_init(|| {
        let raw = std::env::var("DARNER_NARROW_BARRIERS").ok();
        parse_narrow_barriers(raw.as_deref())
    })
}

/// Whether placed-copy barriers in `place.rs` are narrowed (`place` sub-mode).
pub(crate) fn narrow_place() -> bool {
    narrow_mask() & NARROW_PLACE != 0
}

/// Whether enhanced `Barrier()` groups in `list.rs`/`list/thin.rs` are narrowed (`groups` sub-mode).
pub(crate) fn narrow_groups() -> bool {
    narrow_mask() & NARROW_GROUPS != 0
}

/// Whether legacy buffer `ResourceBarrier` calls in `list.rs` are narrowed (`legacy` sub-mode).
pub(crate) fn narrow_legacy() -> bool {
    narrow_mask() & NARROW_LEGACY != 0
}

/// Whether console pipeline `sync()` calls in `list.rs` are narrowed (`sync` sub-mode).
pub(crate) fn narrow_sync() -> bool {
    narrow_mask() & NARROW_SYNC != 0
}

/// Since the last frame-rate line (when `DARNER_NARROW_BARRIERS` is enabled):
/// `[0]` place buffer barriers narrowed,
/// `[1..4]` enhanced barrier groups (skipped, narrowed, global fallback),
/// `[4..7]` legacy buffer barriers (skipped, narrowed, global fallback),
/// `[7..9]` pipeline syncs (skipped, global).
pub(crate) static NARROW_STATS: [std::sync::atomic::AtomicU64; 9] = [const { std::sync::atomic::AtomicU64::new(0) }; 9];

pub(super) fn log_narrow(frames: f64) {
    let mask = narrow_mask();
    if mask == 0 {
        return;
    }
    let s: Vec<f64> = NARROW_STATS.iter().map(|c| c.swap(0, Ordering::Relaxed) as f64 / frames).collect();
    tracing::info!(
        "narrow barriers per frame (DARNER_NARROW_BARRIERS mask={mask:#x}): place {:.1} narrowed; groups {:.1} skipped, {:.1} narrowed, {:.1} global; \
         legacy_buf {:.1} skipped, {:.1} narrowed, {:.1} global; sync {:.1} skipped, {:.1} global",
        s[0],
        s[1],
        s[2],
        s[3],
        s[4],
        s[5],
        s[6],
        s[7],
        s[8],
    );
}

/// Whether the host D3D12 device supports Enhanced Barriers (`Options12`).
pub(crate) fn enhanced_barriers(host: &Host) -> bool {
    static ENHANCED: OnceLock<bool> = OnceLock::new();
    *ENHANCED.get_or_init(|| {
        let mut o = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        // SAFETY: a feature structure of its size.
        let known = unsafe {
            host.device.CheckFeatureSupport(
                D3D12_FEATURE_D3D12_OPTIONS12,
                (&raw mut o).cast(),
                size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>() as u32,
            )
        };
        known.is_ok() && o.EnhancedBarriersSupported.as_bool()
    })
}

/// Emits enhanced buffer barriers scoped to `barriers`, optionally combined
/// with an enhanced global barrier (`global == true`, replacing a separate
/// [`wait_for_all`] call when `narrow` mode is off). Unlike legacy
/// `ResourceBarrier` transitions on shared `Shadow::buffer` arenas, enhanced
/// `D3D12_BUFFER_BARRIER` never mismatches implicit read-state promotions
/// (`0x1 | 0x800`, `0x40 | 0x800` -> `id=527`) while still clearing `COPY_DEST`
/// tracking so subsequent copies and same-batch compute SRVs emit no `id=538`.
///
/// # Safety
/// `list` is open; every resource inside `barriers` is live for the list's run.
unsafe fn sync_buffers(
    host: &Host,
    list: &HostList,
    barriers: &[D3D12_BUFFER_BARRIER],
    global: bool,
    narrow_stat: bool,
) -> bool {
    if !enhanced_barriers(host) {
        return false;
    }
    let Some(list7) = list.list7() else {
        return false;
    };
    let buf_group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_BUFFER,
        NumBarriers: barriers.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 {
            pBufferBarriers: barriers.as_ptr(),
        },
    };
    if global {
        let all = [D3D12_GLOBAL_BARRIER {
            SyncBefore: D3D12_BARRIER_SYNC_ALL,
            SyncAfter: D3D12_BARRIER_SYNC_ALL,
            AccessBefore: D3D12_BARRIER_ACCESS_COMMON,
            AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
        }];
        let groups = [
            D3D12_BARRIER_GROUP {
                Type: D3D12_BARRIER_TYPE_GLOBAL,
                NumBarriers: 1,
                Anonymous: D3D12_BARRIER_GROUP_0 {
                    pGlobalBarriers: all.as_ptr(),
                },
            },
            buf_group,
        ];
        crate::barstat::enhanced(1, barriers.len(), 0);
        // SAFETY: caller guarantees open list and live buffer resources.
        unsafe { list7.Barrier(&groups) };
    } else {
        // SAFETY: caller guarantees open list and live buffer resources.
        unsafe { list7.Barrier(&[buf_group]) };
        if narrow_stat {
            NARROW_STATS[0].fetch_add(barriers.len() as u64, Ordering::Relaxed);
        }
    }
    true
}

fn buf_barrier(
    resource: &ID3D12Resource,
    sync_before: D3D12_BARRIER_SYNC,
    sync_after: D3D12_BARRIER_SYNC,
    access_before: D3D12_BARRIER_ACCESS,
    access_after: D3D12_BARRIER_ACCESS,
) -> D3D12_BUFFER_BARRIER {
    D3D12_BUFFER_BARRIER {
        SyncBefore: sync_before,
        SyncAfter: sync_after,
        AccessBefore: access_before,
        AccessAfter: access_after,
        pResource: std::mem::ManuallyDrop::new(Some(resource.clone())),
        Offset: 0,
        Size: u64::MAX,
    }
}

/// Releases the cloned COM pointers held inside `ManuallyDrop` entries of `barriers`.
fn drop_buf_barriers(barriers: &mut [D3D12_BUFFER_BARRIER]) {
    for b in barriers {
        // SAFETY: each entry was created with `ManuallyDrop::new(Some(resource.clone()))` once.
        unsafe { std::mem::ManuallyDrop::drop(&mut b.pResource) };
    }
}

/// What the CPU does at submission for a copy at its place in a list.
pub(super) struct Placed {
    pub(super) dst: usize,
    pub(super) src: usize,
    pub(super) len: usize,
    /// The destination's host copy.
    pub(super) shadow: std::sync::Arc<Shadow>,
    /// Upload memory the list copies from, to be given the source's bytes.
    from: Option<usize>,
}

impl Placed {
    /// Whether flights that write `written` are waited for.
    pub(super) fn waits(&self, written: &[(usize, usize)]) -> Waits {
        let source = touches(written, self.src, self.src + self.len);
        if source && self.from.is_some() {
            return Waits::Yes;
        }
        match source || touches(written, self.dst, self.dst + self.len) {
            true => Waits::ForReaders,
            false => Waits::No,
        }
    }

    /// At submission, in the order of the steps: the list's upload memory
    /// takes the source's bytes and, if `free` (no flight in the air may write
    /// source or destination), title memory at the destination does. Gives
    /// the bytes if it took them (always if `keep`), and whether title memory
    /// holds them.
    pub(super) fn prepare(&self, free: bool, keep: bool) -> Option<(Vec<u8>, bool)> {
        if !free && self.from.is_none() && !keep {
            return None;
        }
        let mut bytes = vec![0u8; self.len];
        // (What is not there reads as zeros, as any copy's source.)
        copy_mapped(bytes.as_mut_ptr(), self.src as *const u8, self.len, false);
        if let Some(to) = self.from {
            // SAFETY: the list's own upload memory of that many bytes.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), to as *mut u8, self.len) };
        }
        if !free {
            return Some((bytes, false));
        }
        copy_mapped(self.dst as *mut u8, bytes.as_ptr(), self.len, true);
        crate::watch::wrote(self.dst, self.len);
        // Title memory that is not all there was left alone.
        let mut there = vec![0u8; self.len];
        let held = read_into(self.dst as *const u8, &mut there) && there == bytes;
        Some((bytes, held))
    }
}

/// Whether a copy waits for flights before its submission is prepared: not;
/// yes, as it takes a source on the CPU that they may write; or only if
/// another step of the submission reads its destination on the CPU.
pub(super) enum Waits {
    No,
    ForReaders,
    Yes,
}

/// Whether a step of `runs` reads one of `ranges` on the CPU (fills of
/// `forwards` read a copy's bytes instead).
pub(super) fn read_by(runs: &[&HostList], mut ranges: Vec<(usize, usize)>, forwards: &[Forward]) -> bool {
    join_ranges(&mut ranges, []);
    runs.iter().enumerate().any(|(n, list)| {
        list.deferred().copies.iter().enumerate().any(|(i, step)| match step {
            &Step::Copy(_, src, len) => touches(&ranges, src, src + len),
            &Step::Fill(_, src, len, _) => !forwarded(forwards, n, i) && touches(&ranges, src, src + len),
            Step::Texture(staging) => {
                let (at, len) = staging.memory();
                touches(&ranges, at, at + len)
            }
            &Step::Plane((at, len), _) => touches(&ranges, at, at.saturating_add(len)),
            Step::Host(_, (from, to)) => touches(&ranges, *from, *to),
            Step::Placed(p) => p.from.is_some() && touches(&ranges, p.src, p.src + p.len),
            _ => false,
        })
    })
}

/// Fills of upload memory that read only bytes an earlier copy at its place
/// in the submission put take the bytes the copy took at submission
/// (`DARNER_FORWARD_PLACED=1`; off by default: from title memory, as
/// before). From title memory such a fill waited for flights that may write
/// the copy's destination, although the copy stands over what they write
/// (two of the three longest waits in one run). A copy out of a host copy
/// counts where no flight may write its source: title memory there is what
/// the wait would have found.
pub(super) fn forward_on() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DARNER_FORWARD_PLACED").is_some_and(|v| v == "1"))
}

/// A fill that takes its bytes from a copy at its place: each by its list's
/// place in the submission and its own in the list; `at`, where in the copy
/// the fill's bytes begin.
pub(super) struct Forward {
    pub(super) fill: (usize, usize),
    pub(super) copy: (usize, usize),
    pub(super) at: usize,
}

/// The fills of `runs` that read only what a copy at its place put in front
/// of them, with no step between that writes there. `written`: what flights
/// may write.
pub(super) fn forwards(written: &[(usize, usize)], runs: &[&HostList]) -> Vec<Forward> {
    let mut found = Vec::new();
    if !on() || !forward_on() {
        return found;
    }
    let mut standing = Standing::default();
    for (n, list) in runs.iter().enumerate() {
        for (i, step) in list.deferred().copies.iter().enumerate() {
            match step {
                &Step::Fill(_, src, len, _) => found.extend(standing.fill((n, i), src, len)),
                &Step::Copy(dst, _, len) => standing.written(dst, len),
                Step::Placed(p) => {
                    let known = p.from.is_some() || !touches(written, p.src, p.src + p.len);
                    standing.copy((n, i), p.dst, p.len, known);
                }
                Step::Run(_) => standing.0.clear(),
                _ => {}
            }
        }
    }
    found
}

/// Copies at their place whose bytes stand, in the order of the steps:
/// destination, its end, the copy.
#[derive(Default)]
struct Standing(Vec<(usize, usize, (usize, usize))>);

impl Standing {
    fn written(&mut self, dst: usize, len: usize) {
        self.0.retain(|s| !(s.0 < dst + len && dst < s.1));
    }

    /// `known`: its bytes are known at submission.
    fn copy(&mut self, copy: (usize, usize), dst: usize, len: usize, known: bool) {
        self.written(dst, len);
        if known && len > 0 {
            self.0.push((dst, dst + len, copy));
        }
    }

    fn fill(&self, fill: (usize, usize), src: usize, len: usize) -> Option<Forward> {
        let &(dst, _, copy) = self.0.iter().find(|s| len > 0 && s.0 <= src && src + len <= s.1)?;
        Some(Forward { fill, copy, at: src - dst })
    }
}

/// Whether step `i` of the `n`th list is a fill of `forwards`.
pub(super) fn forwarded(forwards: &[Forward], n: usize, i: usize) -> bool {
    forwards.iter().any(|f| f.fill == (n, i))
}

/// Everything recorded so far is done, and seen, before what follows.
///
/// # Safety
/// An open list.
unsafe fn wait_for_all(host: &Host, list: &HostList) {
    let enhanced = enhanced_barriers(host);
    // SAFETY: the caller's.
    unsafe {
        if enhanced && let Some(list7) = list.list7() {
            let all = [D3D12_GLOBAL_BARRIER {
                SyncBefore: D3D12_BARRIER_SYNC_ALL,
                SyncAfter: D3D12_BARRIER_SYNC_ALL,
                AccessBefore: D3D12_BARRIER_ACCESS_COMMON,
                AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
            }];
            crate::barstat::enhanced(1, 0, 0);
            list7.Barrier(&[D3D12_BARRIER_GROUP {
                Type: D3D12_BARRIER_TYPE_GLOBAL,
                NumBarriers: 1,
                Anonymous: D3D12_BARRIER_GROUP_0 {
                    pGlobalBarriers: all.as_ptr(),
                },
            }]);
            return;
        }
        let alias = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_ALIASING,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Aliasing: std::mem::ManuallyDrop::new(D3D12_RESOURCE_ALIASING_BARRIER {
                    pResourceBefore: std::mem::ManuallyDrop::new(None),
                    pResourceAfter: std::mem::ManuallyDrop::new(None),
                }),
            },
        };
        let uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: std::mem::ManuallyDrop::new(None),
                }),
            },
        };
        crate::barstat::rb(&list.list, &[alias, uav]);
    }
}

/// The host copy of `[src, src + len)` if shaders write it: what it holds at
/// a place in a list is not what title memory holds at submission.
fn shaders_own(src: usize, len: usize) -> Option<std::sync::Arc<Shadow>> {
    crate::shadow::peek(src as u64, len as u64).filter(|s| owned(s.written(), s.in_place(), s.stores_kept(), by_address_sources()))
}

/// `DARNER_BVH_SIZE_COPY=1` (off unless asked for): a source that shaders
/// store in by address without declaring it (the ray-tracing structure
/// builder's compacted sizes, which the title copies from where the builder
/// put them to its own structures in the same list) is copied out of its host
/// copy on the card at the copy's place, as a declared one is. Off, such a
/// source counts as the title's CPU's, and the copy takes the bytes title
/// memory has at submission: the sizes from before the builder stored them.
pub(crate) fn by_address_sources() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("DARNER_BVH_SIZE_COPY").is_some_and(|v| v == "1"))
}

/// Whether a source's host copy is the shaders' ([`shaders_own`]): written by
/// declared shader writes, or (`by_address`, [`by_address_sources`]) stored in
/// by address; never one that is title memory itself. Pure, for testing.
fn owned(written: bool, in_place: bool, stores_kept: bool, by_address: bool) -> bool {
    !in_place && (written || (by_address && stores_kept))
}

/// With [`by_address_sources`]: a copy of at most this many bytes out of a
/// buffer the builder stores in by address, into memory without a host copy,
/// goes behind the list ([`late_size_copy`]).
const LATE_MOST: usize = 64;

/// `DARNER_BVH_SIZE_COPY=1`: whether a copy that cannot be placed is one of
/// the builder's sizes into memory the card does not hold (the title's own
/// objects, which its CPU reads): then it is done when the list has run, as a
/// bottom-of-pipe write, from title memory, which by then has what the card
/// stored. Otherwise it stays at submission.
pub(crate) fn late_size_copy(dst: usize, src: usize, len: usize) -> bool {
    if !by_address_sources() || len > LATE_MOST {
        return false;
    }
    let dst_copy = crate::shadow::peek(dst as u64, len as u64).is_some_and(|s| !s.in_place());
    let source = crate::shadow::peek(src as u64, len as u64).map(|s| (s.written(), s.in_place(), s.stores_kept()));
    late(true, len, dst_copy, source, || crate::memory::in_size_pages(src as u64, len as u64))
}

/// [`late_size_copy`] of what was found: the switch, the length, whether the
/// destination has a host copy (not in place), the source's host copy
/// (written, in place, stores kept) if it has one, and whether its range lies
/// in the builder's size pages. Pure, for testing.
fn late(on: bool, len: usize, dst_copy: bool, source: Option<(bool, bool, bool)>, in_size_pages: impl FnOnce() -> bool) -> bool {
    if !on || len > LATE_MOST || dst_copy {
        return false;
    }
    match source {
        // (A size the builder stored there comes back with the landing of its
        // list: `crate::memory::small` declares it.)
        None => in_size_pages(),
        Some((written, in_place, kept)) => owned(written, in_place, kept, true),
    }
}

impl HostList {
    /// Copies `len` bytes of title memory at `src` to `dst`, at this place of
    /// the list (see the file). `false` if it is to be done at submission.
    pub(crate) fn place_copy(&self, dst: usize, src: usize, len: usize) -> bool {
        if !on() || len == 0 {
            return false;
        }
        let Some(host) = host() else {
            return false;
        };
        let Some(to) = crate::shadow::peek(dst as u64, len as u64).filter(|s| !s.in_place()) else {
            return false;
        };
        let own = shaders_own(src, len);
        let scratch = match &own {
            Some(_) => None,
            None if len <= MOST => match self.scratch_at(len as u64) {
                Some(scratch) => Some(scratch),
                None => return false,
            },
            None => return false,
        };
        let self_copy = own.as_ref().is_some_and(|from| from.buffer.as_raw() == to.buffer.as_raw());
        // Allocate the self-copy bounce buffer BEFORE emitting any barrier or
        // deferring refreshes, so an allocation failure cannot leave `to.buffer`
        // stranded in a non-COMMON enhanced barrier access state.
        let between = if self_copy {
            match self.between(host, len as u64) {
                Some(between) => Some(between),
                None => return false,
            }
        } else {
            None
        };
        let at = to.offset(dst as u64);
        // What the title's CPU wrote around and under it so far goes first.
        to.refresh(self, dst as u64, len as u64);
        let enhanced = enhanced_barriers(host);
        let narrow = narrow_place() && enhanced;
        // SAFETY: an open list; live buffers (the list holds the copies, its
        // scratch memory, and `between`), ranges inside them.
        if self_copy {
            let from = own.as_ref().expect("self_copy requires own");
            let between = between.as_ref().expect("self_copy pre-allocated between");
            from.refresh(self, src as u64, len as u64);
            let offset = from.offset(src as u64);
            if enhanced {
                let mut pre = [buf_barrier(
                    &to.buffer,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_ACCESS_COMMON,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                )];
                let ok = unsafe { sync_buffers(host, self, &pre, !narrow, narrow) };
                drop_buf_barriers(&mut pre);
                if !ok {
                    unsafe { wait_for_all(host, self) };
                }
            } else {
                unsafe { wait_for_all(host, self) };
            }
            unsafe {
                { let _m = crate::marks::copy(&*self.list, "title: buffer copy, into between"); self.list.CopyBufferRegion(between, 0, &from.buffer, offset, len as u64); }
                // Keep `between` on pure legacy barriers (matching
                // `HostList::between_common` at close).
                crate::barstat::rb(&self.list, &[transition(
                    between,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                if enhanced {
                    let mut mid = [buf_barrier(
                        &to.buffer,
                        D3D12_BARRIER_SYNC_COPY,
                        D3D12_BARRIER_SYNC_COPY,
                        D3D12_BARRIER_ACCESS_COPY_SOURCE,
                        D3D12_BARRIER_ACCESS_COPY_DEST,
                    )];
                    let ok = sync_buffers(host, self, &mid, !narrow, narrow);
                    drop_buf_barriers(&mut mid);
                    if !ok {
                        crate::barstat::rb(&self.list, &[transition(
                            &to.buffer,
                            D3D12_RESOURCE_STATE_COPY_SOURCE,
                            D3D12_RESOURCE_STATE_COPY_DEST,
                        )]);
                        wait_for_all(host, self);
                    }
                } else {
                    crate::barstat::rb(&self.list, &[transition(
                        &to.buffer,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                    wait_for_all(host, self);
                }
                { let _m = crate::marks::copy(&*self.list, "title: buffer copy, from between"); self.list.CopyBufferRegion(&to.buffer, at, between, 0, len as u64); }
            }
            STATS[2].fetch_add(1, Ordering::Relaxed);
        } else {
            if enhanced {
                let mut pre = Vec::with_capacity(2);
                if let Some(from) = &own {
                    pre.push(buf_barrier(
                        &from.buffer,
                        D3D12_BARRIER_SYNC_ALL,
                        D3D12_BARRIER_SYNC_COPY,
                        D3D12_BARRIER_ACCESS_COMMON,
                        D3D12_BARRIER_ACCESS_COPY_SOURCE,
                    ));
                }
                pre.push(buf_barrier(
                    &to.buffer,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_ACCESS_COMMON,
                    D3D12_BARRIER_ACCESS_COPY_DEST,
                ));
                let ok = unsafe { sync_buffers(host, self, &pre, !narrow, narrow) };
                drop_buf_barriers(&mut pre);
                if !ok {
                    unsafe { wait_for_all(host, self) };
                }
            } else {
                unsafe { wait_for_all(host, self) };
            }
            match (&own, &scratch) {
                (Some(from), _) => {
                    from.refresh(self, src as u64, len as u64);
                    let offset = from.offset(src as u64);
                    { let _m = crate::marks::copy(&*self.list, "title: buffer copy"); unsafe { self.list.CopyBufferRegion(&to.buffer, at, &from.buffer, offset, len as u64) }; }
                    STATS[2].fetch_add(1, Ordering::Relaxed);
                }
                (None, Some((from, offset, _))) => unsafe {
                    { let _m = crate::marks::copy(&*self.list, "title: buffer copy, from upload"); self.list.CopyBufferRegion(&to.buffer, at, from, *offset, len as u64); }
                },
                (None, None) => unreachable!("scratch is validated before recording"),
            }
        }
        let legacy_post = || {
            // Only transition `to.buffer` (`COPY_DEST -> COMMON`) on legacy
            // non-enhanced GPUs; read-only `from.buffer` may hold combined read
            // states (`0x1 | 0x800`, `0x40 | 0x800`) where a hardcoded
            // `COPY_SOURCE -> COMMON` barrier would fire `id=527`.
            // SAFETY: an open list; live destination buffer in `COPY_DEST`.
            unsafe {
                crate::barstat::rb(
                    &self.list,
                    &[transition(&to.buffer, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COMMON)],
                );
                wait_for_all(host, self);
            }
        };
        if enhanced {
            let mut post = Vec::with_capacity(2);
            post.push(buf_barrier(
                &to.buffer,
                D3D12_BARRIER_SYNC_COPY,
                D3D12_BARRIER_SYNC_ALL,
                D3D12_BARRIER_ACCESS_COPY_DEST,
                D3D12_BARRIER_ACCESS_COMMON,
            ));
            // Return `from.buffer` to `COMMON` so subsequent writes to it in
            // the same command list (copy or enhanced barrier) see `COMMON`
            // rather than implicitly promoted `COPY_SOURCE` (`id=538`/`id=1351`).
            if let Some(from) = &own
                && !self_copy
            {
                post.push(buf_barrier(
                    &from.buffer,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                    D3D12_BARRIER_ACCESS_COMMON,
                ));
            }
            // SAFETY: an open list; live destination (and source) buffers.
            let ok = unsafe { sync_buffers(host, self, &post, !narrow, narrow) };
            drop_buf_barriers(&mut post);
            if !ok {
                legacy_post();
            }
        } else {
            legacy_post();
        }
        STATS[0].fetch_add(1, Ordering::Relaxed);
        STATS[1].fetch_add(len as u64, Ordering::Relaxed);
        to.gpu_writes(self, dst as u64, len as u64);
        let mut deferred = self.deferred();
        deferred.placed_written.push((dst, dst + len, to.clone()));
        deferred.copies.push(Step::Placed(Placed {
            dst,
            src,
            len,
            shadow: to,
            from: scratch.map(|s| s.2 as usize),
        }));
        deferred.title_written();
        self.has_placed.store(true, Ordering::Relaxed);
        self.changed_something();
        true
    }

    /// Snapshots `[src, src + len)` on the card when the most recent write to
    /// those bytes in this recording is a [`HostList::place_copy`] that
    /// covers the whole range, returning `(buffer, gpu_address)` in
    /// `D3D12_RESOURCE_STATE_GENERIC_READ`.
    pub(crate) fn place_constant(&self, src: usize, len: usize) -> Option<(ID3D12Resource, u64)> {
        if !placed_constants() || len == 0 || !self.has_placed.load(Ordering::Relaxed) {
            return None;
        }
        let end = src.checked_add(len)?;
        let host = host()?;
        let alloc = (len as u64).next_multiple_of(256);
        let (from, mut cbv_slot) = {
            let mut deferred = self.deferred();
            let mut matched = None;
            for (p_dst, p_end, shadow) in deferred.placed_written.iter().rev() {
                if *p_end <= src || *p_dst >= end {
                    continue;
                }
                if *p_dst <= src && end <= *p_end {
                    let (start, shadow_len) = shadow.span();
                    if !shadow.in_place() && (src as u64) >= start && (end as u64) <= start + shadow_len {
                        matched = Some(shadow.clone());
                    }
                }
                break;
            }
            let from = matched?;
            let slot = match deferred.placed_cbv.as_mut() {
                Some((buf, cap, used)) if *used + alloc <= *cap => {
                    let at = *used;
                    *used += alloc;
                    Some((buf.clone(), at, true))
                }
                _ => None,
            };
            (from, slot)
        };
        if cbv_slot.is_none() {
            // From the card's scratch pool (it writes what it reads, before
            // it reads it); the list gives it back once it has run
            // ([`HostList::placed_common`]). Each list made one of its own
            // before, and waited for it to be resident and mapped.
            let cap = uav_pool::uav_bucket_size(alloc.max(64 << 10));
            let buf = uav_pool::take_uav(host, cap)?;
            name(&buf, || "placed constants on the card".into());
            let unused = {
                let mut deferred = self.deferred();
                match deferred.placed_cbv.as_mut() {
                    Some((existing, existing_cap, used)) if *used + alloc <= *existing_cap => {
                        let at = *used;
                        *used += alloc;
                        cbv_slot = Some((existing.clone(), at, true));
                        Some(buf)
                    }
                    _ => {
                        cbv_slot = Some((buf.clone(), 0, false));
                        // (The one before stays the list's until it is reset.)
                        deferred.placed_uavs.push((buf.clone(), cap));
                        deferred.placed_cbv = Some((buf, cap, alloc));
                        None
                    }
                }
            };
            // Another thread of the list's filled one meanwhile: this one is
            // as it came, in the common state, and no list has named it.
            if let Some(buf) = unused {
                uav_pool::give_uavs(vec![(buf, cap)]);
            }
        }
        let (cbv_buf, at, was_used) = cbv_slot?;
        let enhanced = enhanced_barriers(host);
        // SAFETY: `self.list` is open; `cbv_buf` is kept alive in `Deferred`
        // until reset, `from` is a live host copy covering `[src, end)`, and
        // `at..at + len` fits in `cbv_buf`.
        unsafe {
            if was_used {
                crate::barstat::rb(&self.list, &[transition(
                    &cbv_buf,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                )]);
            }
            if enhanced {
                let mut pre = [buf_barrier(
                    &from.buffer,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_ACCESS_COMMON,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                )];
                let ok = sync_buffers(host, self, &pre, true, false);
                drop_buf_barriers(&mut pre);
                if !ok {
                    wait_for_all(host, self);
                }
            } else {
                wait_for_all(host, self);
            }
            { let _m = crate::marks::copy(&*self.list, "ours: constants snapshot"); self.list.CopyBufferRegion(&cbv_buf, at, &from.buffer, from.offset(src as u64), len as u64); }
            crate::barstat::rb(&self.list, &[transition(
                &cbv_buf,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            )]);
            // Return `from.buffer` to `COMMON` so later writes to it in the
            // same command list do not see promoted `COPY_SOURCE` (`id=538`/`id=1351`).
            if enhanced {
                let mut post = [buf_barrier(
                    &from.buffer,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                    D3D12_BARRIER_ACCESS_COMMON,
                )];
                let ok = sync_buffers(host, self, &post, true, false);
                drop_buf_barriers(&mut post);
                if !ok {
                    wait_for_all(host, self);
                }
            } else {
                wait_for_all(host, self);
            }
            let gpu = cbv_buf.GetGPUVirtualAddress() + at;
            CONSTANTS.fetch_add(1, Ordering::Relaxed);
            Some((cbv_buf, gpu))
        }
    }

    /// For a copy of `[src, src + len)` into a texture: a buffer (readable by
    /// copies) that holds what shaders wrote there, at this place of the list.
    /// `None` where shaders do not write it.
    pub(crate) fn place_source(&self, src: usize, len: usize) -> Option<ID3D12Resource> {
        if !on() || len == 0 {
            return None;
        }
        let host = host()?;
        let from = shaders_own(src, len)?;
        let between = self.between(host, len as u64)?;
        from.refresh(self, src as u64, len as u64);
        STATS[3].fetch_add(1, Ordering::Relaxed);
        let enhanced = enhanced_barriers(host);
        let narrow = narrow_place() && enhanced;
        // SAFETY: an open list; live buffers, ranges inside them.
        unsafe {
            if enhanced {
                let mut pre = [buf_barrier(
                    &from.buffer,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_ACCESS_COMMON,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                )];
                let ok = sync_buffers(host, self, &pre, !narrow, narrow);
                drop_buf_barriers(&mut pre);
                if !ok {
                    wait_for_all(host, self);
                }
            } else {
                wait_for_all(host, self);
            }
            { let _m = crate::marks::copy(&*self.list, "ours: copy source snapshot"); self.list.CopyBufferRegion(&between, 0, &from.buffer, from.offset(src as u64), len as u64); }
            // Keep `between` on pure legacy barriers (matching
            // `HostList::between_common` at close).
            crate::barstat::rb(&self.list, &[transition(&between, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            if enhanced {
                let mut post = [buf_barrier(
                    &from.buffer,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                    D3D12_BARRIER_ACCESS_COMMON,
                )];
                let ok = sync_buffers(host, self, &post, !narrow, narrow);
                drop_buf_barriers(&mut post);
                if !ok {
                    wait_for_all(host, self);
                }
            } else {
                wait_for_all(host, self);
            }
        }
        Some(between)
    }

    /// A buffer on the card for this recording alone.
    pub(super) fn between(&self, host: &Host, len: u64) -> Option<ID3D12Resource> {
        let size = uav_pool::uav_bucket_size(len);
        let buffer = uav_pool::take_uav(host, size)?;
        name(&buffer, || "bytes between copies".into());
        self.deferred().between_uavs.push((buffer.clone(), size));
        Some(buffer)
    }

    /// Before the list closes: the buffers of [`HostList::place_constant`]
    /// go back to the common state, as those of [`HostList::between`] do,
    /// and to the card's scratch pool once the list has run
    /// ([`placed_back`]). With `DARNER_CLOSE_LEAN=2` the move is left out:
    /// a buffer decays to common when its submission finishes.
    pub(super) fn placed_common(&self) {
        let placed = {
            let mut deferred = self.deferred();
            deferred.placed_cbv = None;
            std::mem::take(&mut deferred.placed_uavs)
        };
        if placed.is_empty() {
            return;
        }
        if close_lean() < 2 {
            let barriers: Vec<D3D12_RESOURCE_BARRIER> = placed
                .iter()
                .map(|(b, _)| transition(b, D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_COMMON))
                .collect();
            // SAFETY: an open list and live buffers this recording left in
            // `GENERIC_READ` (every placed constant ends with that move).
            unsafe { crate::barstat::rb(&self.list, &barriers) };
        }
        self.deferred().placed_done.extend(placed);
    }
}

/// The buffers of placed constants of a list that was reset (its submissions
/// have run, or [`uav_pool::retire_uavs`] waits for them): back to the card's
/// scratch pool if nothing else holds them, else let go as before. A
/// descriptor slot that showed the constants holds its buffer until the slot
/// is written again (`HostHeap::keep_ref`): such a one is not given to
/// another list while the slot may still be read.
pub(super) fn placed_back(done: Vec<(ID3D12Resource, u64)>) {
    placed_back_with(done, placed_reuse(), uav_pool::retire_uavs);
}

/// [`placed_back`], with [`placed_reuse`] given.
fn placed_back_with(done: Vec<(ID3D12Resource, u64)>, reuse: bool, retire: impl FnOnce(Vec<(ID3D12Resource, u64)>)) {
    if done.is_empty() {
        return;
    }
    let (free, held): (Vec<_>, Vec<_>) = done.into_iter().partition(|(b, _)| references(b) == 1);
    PLACED_POOL[0].fetch_add(free.len() as u64, Ordering::Relaxed);
    PLACED_POOL[1].fetch_add(held.len() as u64, Ordering::Relaxed);
    if !reuse {
        retire(free);
        drop(held);
        return;
    }
    // A slot written again let its buffer go: only this list holds it now, and the
    // title does not write a slot a running list still reads. `retire_uavs` still
    // waits for the submissions started so far before the pool gives it out.
    let (later, overflow) = {
        let mut kept = HELD.lock().unwrap_or_else(|e| e.into_inner());
        kept.extend(held);
        let (later, still): (Vec<_>, Vec<_>) = std::mem::take(&mut *kept).into_iter().partition(|(b, _)| references(b) == 1);
        *kept = still;
        let over = kept.len().saturating_sub(HELD_MOST);
        (later, kept.drain(..over).collect::<Vec<_>>())
    };
    PLACED_POOL[2].fetch_add(later.len() as u64, Ordering::Relaxed);
    let mut back = free;
    back.extend(later);
    retire(back);
    drop(overflow);
}

#[cfg(test)]
mod tests {
    use super::{Forward, Standing};

    #[test]
    fn a_size_copy_goes_behind_its_list_only_when_each_condition_holds() {
        use super::late;
        let yes = || true;
        let no = || false;
        // Switch off.
        assert!(!late(false, 8, false, None, yes));
        // Longer than a size.
        assert!(!late(true, 65, false, None, yes));
        assert!(late(true, 64, false, None, yes));
        // The destination has a host copy (not in place).
        assert!(!late(true, 8, true, None, yes));
        // No source copy: only out of the builder's size pages.
        assert!(!late(true, 8, false, None, no));
        assert!(late(true, 8, false, None, yes));
        // A source copy: the shaders' (written or stores kept), never in place;
        // the size pages are not asked.
        assert!(late(true, 8, false, Some((false, false, true)), no));
        assert!(late(true, 8, false, Some((true, false, false)), no));
        assert!(!late(true, 8, false, Some((false, false, false)), yes));
        assert!(!late(true, 8, false, Some((true, true, true)), yes));
    }

    #[test]
    fn by_address_sources_are_the_shaders_only_when_asked() {
        // (written, in place, stores kept, switch)
        assert!(super::owned(true, false, false, false));
        assert!(!super::owned(true, true, false, false));
        assert!(!super::owned(false, false, true, false));
        assert!(super::owned(false, false, true, true));
        assert!(!super::owned(false, true, true, true));
        assert!(!super::owned(false, false, false, true));
    }

    #[test]
    fn narrow_barriers_submode_parsing() {
        use super::{NARROW_ALL, NARROW_GROUPS, NARROW_LEGACY, NARROW_PLACE, NARROW_SYNC, parse_narrow_barriers};
        assert_eq!(parse_narrow_barriers(None), 0);
        assert_eq!(parse_narrow_barriers(Some("")), 0);
        assert_eq!(parse_narrow_barriers(Some("0")), 0);
        assert_eq!(parse_narrow_barriers(Some("off")), 0);
        assert_eq!(parse_narrow_barriers(Some("none")), 0);
        assert_eq!(parse_narrow_barriers(Some("1")), NARROW_ALL);
        assert_eq!(parse_narrow_barriers(Some("all")), NARROW_ALL);
        assert_eq!(parse_narrow_barriers(Some("place")), NARROW_PLACE);
        assert_eq!(parse_narrow_barriers(Some("groups")), NARROW_GROUPS);
        assert_eq!(parse_narrow_barriers(Some("legacy")), NARROW_LEGACY);
        assert_eq!(parse_narrow_barriers(Some("sync")), NARROW_SYNC);
        assert_eq!(parse_narrow_barriers(Some("place, sync")), NARROW_PLACE | NARROW_SYNC);
        assert_eq!(parse_narrow_barriers(Some("GROUPS+legacy")), NARROW_GROUPS | NARROW_LEGACY);
    }

    /// A fill takes a copy's bytes only if all it reads is that copy's, and
    /// nothing wrote over them in between.
    #[test]
    fn fills_take_the_bytes_of_the_copy_in_front() {
        let found = |s: &Standing, src, len| s.fill((9, 9), src, len).map(|f: Forward| (f.copy, f.at));
        let mut s = Standing::default();
        assert_eq!(found(&s, 2000, 8), None);
        s.copy((0, 1), 2000, 64, true);
        assert_eq!(found(&s, 2000, 64), Some(((0, 1), 0)));
        assert_eq!(found(&s, 2032, 16), Some(((0, 1), 32)));
        assert_eq!(found(&s, 2032, 64), None);
        assert_eq!(found(&s, 1990, 16), None);
        // A later copy over part of it: the bytes there are its.
        s.copy((1, 0), 2040, 8, true);
        assert_eq!(found(&s, 2000, 8), None);
        assert_eq!(found(&s, 2040, 8), Some(((1, 0), 0)));
        // One whose source flights may write.
        s.copy((1, 1), 2040, 8, false);
        assert_eq!(found(&s, 2040, 8), None);
        s.copy((1, 2), 3000, 16, true);
        s.written(3008, 1);
        assert_eq!(found(&s, 3000, 4), None);
    }

    /// What copies with two sides cost to make (ignored: a measurement for
    /// `DARNER_CARD_ALL`): buffers of 64 KiB on the card and in the PC's
    /// memory.
    #[test]
    #[ignore]
    fn small_buffers_cost() {
        let Some(host) = super::host() else {
            return;
        };
        const N: usize = 1000;
        let used = || host.video_memory().map_or(0, |m| m[1] >> 20);
        let before = used();
        let t = std::time::Instant::now();
        let card: Vec<_> = (0..N).map(|_| host.uav_buffer(1 << 16)).collect();
        let card_us = t.elapsed().as_micros() as f64 / N as f64;
        let after = used();
        let t = std::time::Instant::now();
        let pc: Vec<_> = (0..N).map(|_| host.shared_buffer(1 << 16)).collect();
        let pc_us = t.elapsed().as_micros() as f64 / N as f64;
        println!(
            "{N} buffers of 64 KiB: on the card {card_us:.0} us each, {} MB of its memory; in the PC's memory {pc_us:.0} us each",
            after.saturating_sub(before)
        );
        drop((card, pc));
    }

    /// Under `DARNER_PLACED_REUSE`, a buffer a slot still shows waits aside and goes
    /// to the pool once the slot lets it go; one no slot shows goes at once.
    #[test]
    fn a_placed_buffer_a_slot_showed_goes_back_once_the_slot_lets_go() {
        use windows::core::Interface;
        let Some(host) = super::host() else {
            return;
        };
        // What goes back is collected here, not looked for in the shared pool:
        // other tests take from that pool meanwhile.
        const SIZE: u64 = 64 << 10;
        let shown = host.uav_buffer(SIZE).expect("a buffer");
        let slot = shown.clone();
        let raw = shown.as_raw() as usize;
        let mut first = Vec::new();
        super::placed_back_with(vec![(shown, SIZE)], true, |out| first.extend(out.iter().map(|(b, _)| b.as_raw() as usize)));
        assert!(!first.contains(&raw), "kept aside while the slot shows it");
        drop(slot);
        let other = host.uav_buffer(SIZE).expect("a buffer");
        let other_raw = other.as_raw() as usize;
        let mut second = Vec::new();
        super::placed_back_with(vec![(other, SIZE)], true, |out| second.extend(out.iter().map(|(b, _)| b.as_raw() as usize)));
        assert!(second.contains(&other_raw), "one no slot shows goes back at once");
        assert!(second.contains(&raw), "the slot let it go: back to the pool");
    }

    #[test]
    fn place_constant_reads_what_place_copy_wrote() {
        use crate::memcalls::sys::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let Some(host) = super::host() else {
            return;
        };
        const LEN: usize = 64 << 10;
        // SAFETY: fresh 64 KiB page-aligned allocation for the test.
        let base = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert!(base != 0);
        // Initialize source bytes outside the destination range.
        let src = base + 4096;
        let dst = base + 8192;
        // SAFETY: `base..base + LEN` is committed read-write memory.
        unsafe {
            for i in 0..512 {
                ((src + i) as *mut u8).write((i.wrapping_mul(37) ^ 0xa5) as u8);
            }
        }
        crate::shadow::register(0x501a_ce01, base as u64, LEN as u64);
        let _shadow = crate::shadow::find(dst as u64, 512).expect("shadow for registered range");
        let list = host.new_list().unwrap();
        assert!(list.place_copy(dst, src, 512));
        // Partial overlap or disjoint ranges must bail out cleanly.
        assert!(list.place_constant(dst - 16, 64).is_none());
        assert!(list.place_constant(dst + 480, 64).is_none());
        assert!(list.place_constant(base + 16384, 64).is_none());
        let (buf1, gpu1) = list.place_constant(dst, 256).expect("first slice inside placed copy");
        let (buf2, gpu2) = list.place_constant(dst + 256, 256).expect("second slice inside placed copy");
        assert_eq!(gpu1 % 256, 0);
        assert_eq!(gpu2 % 256, 0);
        assert!(!list.deferred().copies.iter().any(|s| matches!(s, super::Step::Fill(..))));

        let (out, out_ptr) = host.shared_buffer(512).unwrap();
        // SAFETY: `list` is open; offsets match `gpu1`/`gpu2` inside `buf1`/`buf2`.
        unsafe {
            let off1 = gpu1 - buf1.GetGPUVirtualAddress();
            let off2 = gpu2 - buf2.GetGPUVirtualAddress();
            list.list.CopyBufferRegion(&out, 0, &buf1, off1, 256);
            list.list.CopyBufferRegion(&out, 256, &buf2, off2, 256);
        }
        let _ = host.log_messages();
        let _ = crate::host::take_d3d12_errors();
        list.close();
        host.execute(&[&list]);
        assert_eq!(host.log_messages(), None);
        assert!(crate::host::take_d3d12_errors().is_empty(), "Host::submit observed D3D12 errors");
        // SAFETY: `out_ptr` is a 512-byte shared buffer mapping, and `src` is inside `base..base + LEN`.
        let got = unsafe { std::slice::from_raw_parts(out_ptr, 512) };
        let expected = unsafe { std::slice::from_raw_parts(src as *const u8, 512) };
        assert_eq!(got, expected);
        crate::shadow::unregister(0x501a_ce01, base as u64);
        // SAFETY: `base` was allocated with `VirtualAlloc` and `list` has finished.
        unsafe {
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }

    /// The buffers placed constants are snapshotted into come from the card's scratch pool
    /// and go back to it once their list has run and was reset; one that something else
    /// still holds (a descriptor slot that shows the constants) is let go as before.
    #[test]
    fn placed_constants_buffers_go_back_to_the_card_pool_once_their_list_has_run() {
        use std::sync::atomic::Ordering;
        use windows::core::Interface;
        use crate::memcalls::sys::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        let Some(host) = super::host() else {
            return;
        };
        if !super::uav_pool::uav_pool() {
            return;
        }
        const LEN: usize = 1 << 20;
        // A size no other test asks the pool for: its bucket is 256 KiB.
        const N: usize = 160 << 10;
        const BUCKET: u64 = 256 << 10;
        assert_eq!(super::uav_pool::uav_bucket_size(N as u64), BUCKET);
        // SAFETY: a fresh page-aligned allocation for the test.
        let base = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert!(base != 0);
        let (src, dst) = (base + 4096, base + (512 << 10));
        // SAFETY: `src..src + N` is committed read-write memory.
        unsafe { std::ptr::write_bytes(src as *mut u8, 0x5a, N) };
        crate::shadow::register(0x501a_ce02, base as u64, LEN as u64);
        let _shadow = crate::shadow::find(dst as u64, N as u64).expect("a host copy of the registered buffer");
        let list = host.new_list().unwrap();
        assert!(list.place_copy(dst, src, N));
        let (held, _) = list.place_constant(dst, N).expect("the first snapshot");
        // Past what is left of the first buffer: a second one.
        let (freed, _) = list.place_constant(dst, N).expect("the second snapshot");
        let (held_raw, freed_raw) = (held.as_raw() as usize, freed.as_raw() as usize);
        assert_ne!(held_raw, freed_raw);
        // SAFETY: live buffers.
        assert_eq!(unsafe { (held.GetDesc().Width, freed.GetDesc().Width) }, (BUCKET, BUCKET));
        // `held` stands for a descriptor slot that still shows its constants.
        drop(freed);
        list.close();
        host.execute(&[&list]);
        assert_eq!(host.log_messages(), None, "both moved back to common at the close");
        list.reset();
        // (Back once every submission started before has finished.)
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !super::uav_pool::spare_holds(freed_raw, BUCKET) && std::time::Instant::now() < deadline {
            super::uav_pool::drain_retired_uavs(super::FINISHED.load(Ordering::Acquire));
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(super::uav_pool::spare_holds(freed_raw, BUCKET), "the one nothing holds is back in the pool");
        assert!(!super::uav_pool::spare_holds(held_raw, BUCKET), "the one a slot holds is not");
        drop(held);
        crate::shadow::unregister(0x501a_ce02, base as u64);
        // SAFETY: `base` was allocated with `VirtualAlloc` and `list` has finished.
        unsafe {
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }

    /// Reproduces the exact `id=538` sequence from live captures: `place_copy`
    /// -> `place_constant` -> second `place_copy` -> self-shadow `place_copy`
    /// -> `place_source`, followed by a second command list binding the same
    /// shadow buffer as a compute root SRV in the SAME `ExecuteCommandLists`
    /// batch (as `host::upcheck` does).
    #[test]
    fn place_copy_and_same_batch_compute_srv_emit_no_d3d12_errors() {
        use crate::memcalls::sys::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::core::{Interface, s};
        let Some(host) = super::host() else {
            return;
        };
        if cfg!(feature = "diagnostics") && crate::switch::on("DARNER_D3D12_DEBUG") {
            assert!(host.device.cast::<ID3D12InfoQueue>().is_ok(), "D3D12 debug info queue must be active");
        }
        let _ = host.log_messages();
        let _ = crate::host::take_d3d12_errors();

        const LEN: usize = 64 << 10;
        // SAFETY: fresh 64 KiB page-aligned allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert!(base != 0);
        let src = base + 4096;
        let dst = base + 8192;
        // SAFETY: `base..base + LEN` is committed memory.
        unsafe {
            for i in 0..512 {
                ((src + i) as *mut u8).write((i.wrapping_mul(17) ^ 0x5c) as u8);
            }
        }
        crate::shadow::register(0x501a_ce12, base as u64, LEN as u64);
        let shadow = crate::shadow::find(dst as u64, 512).expect("shadow for registered range");

        let list1 = host.new_list().unwrap();
        assert!(list1.place_copy(dst, src, 512));
        assert!(list1.place_constant(dst, 256).is_some());
        // Overwrite `dst` again in the same list, then self-copy within the same shadow buffer.
        assert!(list1.place_copy(dst, src, 512));
        assert!(list1.place_copy(dst + 512, dst, 256));
        assert!(list1.place_source(dst, 256).is_some());
        list1.close();

        // Build a minimal compute pass that reads `shadow.buffer` via `SetComputeRootShaderResourceView`
        // in a second command list executed in the SAME `ExecuteCommandLists` batch as `list1`.
        const CS: &str = r#"
#define RS "SRV(t0, flags=DATA_VOLATILE), UAV(u0, flags=DATA_VOLATILE)"
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer dst : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { dst.Store(0, src.Load(0)); }
"#;
        let blob = crate::host::compile(CS, s!("main"), s!("cs_5_1")).unwrap();
        let out_uav = host.uav_buffer(256).unwrap();
        let list2 = host.new_list().unwrap();
        // SAFETY: valid root signature, compute PSO, live buffers, open command list.
        unsafe {
            let root: ID3D12RootSignature = host.device.CreateRootSignature(0, &blob).unwrap();
            let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: blob.as_ptr().cast(), BytecodeLength: blob.len() },
                ..Default::default()
            };
            let pso: ID3D12PipelineState = host.device.CreateComputePipelineState(&desc).unwrap();
            list2.keep(&root);
            list2.keep(&pso);
            list2.keep(&out_uav);
            list2.list.SetComputeRootSignature(&root);
            list2.list.SetPipelineState(&pso);
            list2.list.SetComputeRootShaderResourceView(0, shadow.buffer.GetGPUVirtualAddress());
            list2.list.SetComputeRootUnorderedAccessView(1, out_uav.GetGPUVirtualAddress());
            list2.list.Dispatch(1, 1, 1);
            list2.list.Close().unwrap();
        }
        assert_eq!(host.log_messages(), None, "D3D12 errors during recording/close");
        assert!(crate::host::take_d3d12_errors().is_empty(), "D3D12 errors during recording/close");
        host.execute(&[&list1, &list2]);
        assert_eq!(host.log_messages(), None, "D3D12 errors during same-batch ExecuteCommandLists");
        assert!(
            crate::host::take_d3d12_errors().is_empty(),
            "Host::submit observed D3D12 errors during same-batch ExecuteCommandLists"
        );

        drop((list1, list2, shadow, out_uav));
        crate::shadow::unregister(0x501a_ce12, base as u64);
        // SAFETY: `base` came from `VirtualAlloc` and GPU work completed.
        unsafe {
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }

    /// Reproduces the `id=527` (`BEFORE_AFTER_MISMATCH`) scenarios where a
    /// shared `Shadow::buffer` arena was implicitly promoted by a Vertex Buffer
    /// draw (`0x1`) or compute Root SRV (`0x40`) earlier in the SAME command
    /// list before `place_copy`, `place_constant`, or `place_source`.
    #[test]
    fn place_ops_after_same_list_vb_srv_and_uav_emit_no_id527_or_id538() {
        use crate::memcalls::sys::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        use windows::Win32::Foundation::RECT;
        use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
        use windows::core::{Interface, s};
        let Some(host) = super::host() else {
            return;
        };
        if cfg!(feature = "diagnostics") && crate::switch::on("DARNER_D3D12_DEBUG") {
            assert!(host.device.cast::<ID3D12InfoQueue>().is_ok(), "D3D12 debug info queue must be active");
        }
        let _ = host.log_messages();

        const LEN: usize = 64 << 10;
        // SAFETY: fresh 64 KiB page-aligned allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert!(base != 0);
        let src = base + 4096;
        let dst = base + 8192;
        crate::shadow::register(0x501a_ce13, base as u64, LEN as u64);
        let shadow = crate::shadow::find(dst as u64, 512).expect("shadow for registered range");
        let prep = host.new_list().unwrap();
        shadow.shader_writes(&prep, src as u64, 512, 0);
        prep.close();
        drop(prep);
        let _ = host.log_messages();
        let _ = crate::host::take_d3d12_errors();

        const CS_SRV: &str = r#"
#define RS "SRV(t0, flags=DATA_VOLATILE), UAV(u0, flags=DATA_VOLATILE)"
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer dst : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { dst.Store(0, src.Load(0)); }
"#;
        const VS_VB: &str = r#"
#define RS "RootFlags(ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT)"
[RootSignature(RS)]
float4 vs(float4 p : POSITION) : SV_Position { return p; }
[RootSignature(RS)]
float4 ps() : SV_Target { return 1; }
"#;
        let cs_blob = crate::host::compile(CS_SRV, s!("main"), s!("cs_5_1")).unwrap();
        let vs_blob = crate::host::compile(VS_VB, s!("vs"), s!("vs_5_1")).unwrap();
        let ps_blob = crate::host::compile(VS_VB, s!("ps"), s!("ps_5_1")).unwrap();
        let out_uav = host.uav_buffer(256).unwrap();

        // SAFETY: valid root signatures, PSOs, render target, and live buffers.
        let (cs_root, cs_pso, gfx_root, gfx_pso, rt) = unsafe {
            let cs_root: ID3D12RootSignature = host.device.CreateRootSignature(0, &cs_blob).unwrap();
            let cs_desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&cs_root),
                CS: D3D12_SHADER_BYTECODE { pShaderBytecode: cs_blob.as_ptr().cast(), BytecodeLength: cs_blob.len() },
                ..Default::default()
            };
            let cs_pso: ID3D12PipelineState = host.device.CreateComputePipelineState(&cs_desc).unwrap();

            let gfx_root: ID3D12RootSignature = host.device.CreateRootSignature(0, &vs_blob).unwrap();
            let elem = D3D12_INPUT_ELEMENT_DESC {
                SemanticName: s!("POSITION"),
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
                ..Default::default()
            };
            let mut gfx_desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&gfx_root),
                VS: D3D12_SHADER_BYTECODE { pShaderBytecode: vs_blob.as_ptr().cast(), BytecodeLength: vs_blob.len() },
                PS: D3D12_SHADER_BYTECODE { pShaderBytecode: ps_blob.as_ptr().cast(), BytecodeLength: ps_blob.len() },
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    ..Default::default()
                },
                InputLayout: D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: &elem, NumElements: 1 },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            gfx_desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
            gfx_desc.BlendState.RenderTarget[0].RenderTargetWriteMask = 0xF;
            let gfx_pso: ID3D12PipelineState = host.device.CreateGraphicsPipelineState(&gfx_desc).unwrap();

            let rt_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 8,
                Height: 8,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
            let mut rt: Option<ID3D12Resource> = None;
            host.device
                .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &rt_desc, D3D12_RESOURCE_STATE_RENDER_TARGET, None, &mut rt)
                .unwrap();
            (cs_root, cs_pso, gfx_root, gfx_pso, rt.unwrap())
        };
        let rtv = host.rtv(Some(&rt), None);

        // 1) Root SRV -> place_source -> place_copy -> Root SRV -> place_constant -> VB Draw -> place_copy -> VB Draw -> place_constant
        let list1 = host.new_list().unwrap();
        // SAFETY: open list, live resources, valid root signatures and PSOs.
        unsafe {
            let l = &list1.list;
            l.SetComputeRootSignature(&cs_root);
            l.SetPipelineState(&cs_pso);
            l.SetComputeRootShaderResourceView(0, shadow.buffer.GetGPUVirtualAddress());
            l.SetComputeRootUnorderedAccessView(1, out_uav.GetGPUVirtualAddress());
            l.Dispatch(1, 1, 1);
            assert!(list1.place_source(src, 256).is_some());
            assert!(list1.place_copy(dst, src, 512));
            l.SetComputeRootSignature(&cs_root);
            l.SetPipelineState(&cs_pso);
            l.SetComputeRootShaderResourceView(0, shadow.buffer.GetGPUVirtualAddress());
            l.SetComputeRootUnorderedAccessView(1, out_uav.GetGPUVirtualAddress());
            l.Dispatch(1, 1, 1);
            assert!(list1.place_constant(dst, 256).is_some());

            let vbv = D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: shadow.buffer.GetGPUVirtualAddress(),
                SizeInBytes: 64,
                StrideInBytes: 16,
            };
            l.SetGraphicsRootSignature(&gfx_root);
            l.SetPipelineState(&gfx_pso);
            l.IASetVertexBuffers(0, Some(&[vbv]));
            l.OMSetRenderTargets(1, Some(&rtv), false, None);
            l.RSSetViewports(&[D3D12_VIEWPORT { Width: 8.0, Height: 8.0, MaxDepth: 1.0, ..Default::default() }]);
            l.RSSetScissorRects(&[RECT { left: 0, top: 0, right: 8, bottom: 8 }]);
            l.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(4));
            l.DrawInstanced(3, 1, 0, 0);
            assert!(list1.place_copy(dst, src, 512));
            l.DrawInstanced(3, 1, 0, 0);
            assert!(list1.place_constant(dst, 256).is_some());
        }
        list1.close();

        // 2) Same-batch second list reading `shadow.buffer` as compute Root SRV.
        let list2 = host.new_list().unwrap();
        // SAFETY: open list, live resources.
        unsafe {
            list2.list.SetComputeRootSignature(&cs_root);
            list2.list.SetPipelineState(&cs_pso);
            list2.list.SetComputeRootShaderResourceView(0, shadow.buffer.GetGPUVirtualAddress());
            list2.list.SetComputeRootUnorderedAccessView(1, out_uav.GetGPUVirtualAddress());
            list2.list.Dispatch(1, 1, 1);
            list2.list.Close().unwrap();
        }

        assert_eq!(host.log_messages(), None, "D3D12 errors during recording/close");
        assert!(crate::host::take_d3d12_errors().is_empty(), "D3D12 errors during recording/close");
        host.execute(&[&list1, &list2]);
        assert_eq!(host.log_messages(), None, "D3D12 errors during ExecuteCommandLists");
        assert!(
            crate::host::take_d3d12_errors().is_empty(),
            "Host::submit observed D3D12 errors during ExecuteCommandLists"
        );

        drop((list1, list2, shadow, out_uav, cs_root, cs_pso, gfx_root, gfx_pso, rt));
        crate::shadow::unregister(0x501a_ce13, base as u64);
        // SAFETY: `base` came from `VirtualAlloc` and GPU work completed.
        unsafe {
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }

    #[test]
    fn place_copy_and_source_zero_length_bail_out() {
        use crate::memcalls::sys::{
            MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
        };
        let Some(host) = super::host() else {
            return;
        };
        const LEN: usize = 64 << 10;
        // SAFETY: fresh 64 KiB page-aligned allocation.
        let base = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
        assert!(base != 0);
        let src = base + 4096;
        let dst = base + 8192;
        crate::shadow::register(0x501a_ce14, base as u64, LEN as u64);
        let list = host.new_list().unwrap();
        assert!(!list.place_copy(dst, src, 0));
        assert!(list.place_source(src, 0).is_none());
        assert!(list.deferred().copies.is_empty());
        assert!(list.deferred().between_uavs.is_empty());
        list.close();
        drop(list);
        crate::shadow::unregister(0x501a_ce14, base as u64);
        // SAFETY: `base` came from `VirtualAlloc`.
        unsafe {
            VirtualFree(base as *mut _, 0, MEM_RELEASE);
        }
    }

    /// Creates a standalone debug-enabled D3D12 device (preferring Agility SDK
    /// 1.620.2 from `target/diag/D3D12` when present so tests match live `diag`
    /// captures) together with its `ID3D12InfoQueue` so tests inspect messages
    /// directly without `Host::submit` draining them.
    fn standalone_debug_device() -> Option<(
        windows::Win32::Graphics::Direct3D12::ID3D12Device,
        windows::Win32::Graphics::Direct3D12::ID3D12InfoQueue,
        bool,
    )> {
        use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::core::{Interface, PCSTR};

        let require_debug = cfg!(feature = "diagnostics") && crate::switch::on("DARNER_D3D12_DEBUG");
        let sdk_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("diag")
            .join("D3D12");
        if sdk_dir.join("D3D12Core.dll").exists()
            && let Ok(path) = std::ffi::CString::new(sdk_dir.to_string_lossy().as_bytes())
        {
            // SAFETY: `path` stays alive through `CreateDeviceFactory`; COM
            // pointers follow standard out-param rules.
            unsafe {
                let mut cfg: Option<ID3D12SDKConfiguration1> = None;
                if D3D12GetInterface(&CLSID_D3D12SDKConfiguration, &mut cfg).is_ok()
                    && let Some(cfg) = cfg
                    && let Ok(factory) = cfg.CreateDeviceFactory::<_, ID3D12DeviceFactory>(620, PCSTR(path.as_ptr().cast()))
                    && let Ok(dbg) = factory.GetConfigurationInterface::<ID3D12Debug>(&CLSID_D3D12Debug)
                {
                    dbg.EnableDebugLayer();
                    let mut dev: Option<ID3D12Device> = None;
                    if factory.CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut dev).is_ok()
                        && let Some(dev) = dev
                        && let Ok(iq) = dev.cast::<ID3D12InfoQueue>()
                    {
                        return Some((dev, iq, true));
                    }
                }
            }
        }
        // Fallback to inbox D3D12 debug layer if Agility SDK 1.620.2 is not staged.
        // SAFETY: standard D3D12 debug layer and device creation.
        unsafe {
            let mut dbg: Option<ID3D12Debug> = None;
            if D3D12GetDebugInterface(&mut dbg).is_ok()
                && let Some(dbg) = dbg
            {
                dbg.EnableDebugLayer();
                let mut dev: Option<ID3D12Device> = None;
                if D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut dev).is_ok()
                    && let Some(dev) = dev
                    && let Ok(iq) = dev.cast::<ID3D12InfoQueue>()
                {
                    return Some((dev, iq, false));
                }
            }
        }
        assert!(
            !require_debug,
            "DARNER_D3D12_DEBUG=1 requires an active D3D12 debug layer and ID3D12InfoQueue"
        );
        None
    }

    fn drain_debug_errors(iq: &windows::Win32::Graphics::Direct3D12::ID3D12InfoQueue) -> Vec<(i32, i32, String)> {
        use windows::Win32::Graphics::Direct3D12::{D3D12_MESSAGE, D3D12_MESSAGE_SEVERITY_ERROR};
        let mut out = Vec::new();
        // SAFETY: reads each queued message into an aligned buffer and clears the queue.
        unsafe {
            for i in 0..iq.GetNumStoredMessages() {
                let mut size = 0usize;
                if iq.GetMessage(i, None, &mut size).is_err() || size == 0 {
                    continue;
                }
                let mut buf = vec![0u64; size.div_ceil(8)];
                let msg = buf.as_mut_ptr().cast::<D3D12_MESSAGE>();
                if iq.GetMessage(i, Some(msg), &mut size).is_ok() {
                    let m = &*msg;
                    if m.Severity.0 <= D3D12_MESSAGE_SEVERITY_ERROR.0 {
                        let text = String::from_utf8_lossy(std::slice::from_raw_parts(
                            m.pDescription,
                            m.DescriptionByteLength,
                        ))
                        .trim_end_matches('\0')
                        .to_owned();
                        out.push((m.Severity.0, m.ID.0, text));
                    }
                }
            }
            iq.ClearStoredMessages();
        }
        out
    }

    /// Directly verifies on Agility SDK 1.620.2 (without `Host::submit`
    /// masking `ID3D12InfoQueue`) that:
    /// 1. Our default `!narrow` `place_copy` (2-buf and self-copy), `place_constant`,
    ///    `place_source`, and `sync -> COMMON` barrier sequences emit 0 `id=527`
    ///    and 0 `id=538` errors across same-list and cross-list VB/SRV/UAV mixes.
    /// 2. Positive control: leaving an Enhanced `D3D12_BUFFER_BARRIER` in
    ///    `COPY_SOURCE` without returning to `COMMON` (the pre-fix early-return bug
    ///    in `place_copy` self-copy) DOES fire `id=538` (`0x40 <-> 0x1`), proving
    ///    the debug layer is live and actively validating transitions.
    #[test]
    fn agility_1620_place_barriers_and_sync_emit_zero_id527_id538() {
        use super::{buf_barrier, drop_buf_barriers, transition};
        use windows::Win32::Foundation::{CloseHandle, RECT};
        use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{
            DXGI_FORMAT_R32G32B32A32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
        };
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        use windows::core::{Interface, s};

        let Some((device, iq, agility)) = standalone_debug_device() else {
            return;
        };
        let sdk_present = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("diag")
            .join("D3D12")
            .join("D3D12Core.dll")
            .exists();
        if sdk_present {
            assert!(agility, "target/diag/D3D12/D3D12Core.dll is present; must load Agility SDK 1.620.2");
        }
        let mut opts12 = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
        let has_enhanced = unsafe {
            device
                .CheckFeatureSupport(
                    D3D12_FEATURE_D3D12_OPTIONS12,
                    (&raw mut opts12).cast(),
                    std::mem::size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS12>() as u32,
                )
                .is_ok()
                && opts12.EnhancedBarriersSupported.as_bool()
        };
        if !has_enhanced {
            return;
        }

        // SAFETY: valid D3D12 object creation, recording, and fence wait.
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let ev = CreateEventW(None, false, false, None).unwrap();
            let mut fence_val = 0u64;

            let make_buf = |heap_type: D3D12_HEAP_TYPE, flags: D3D12_RESOURCE_FLAGS, init: D3D12_RESOURCE_STATES| {
                let mut res: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: heap_type, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: 4096,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            Flags: flags,
                            ..Default::default()
                        },
                        init,
                        None,
                        &mut res,
                    )
                    .unwrap();
                res.unwrap()
            };
            let fresh_uav = || make_buf(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
            let upload = make_buf(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
            let out_uav = fresh_uav();

            const CS: &str = r#"
#define RS "SRV(t0, flags=DATA_VOLATILE), UAV(u0, flags=DATA_VOLATILE)"
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer dst : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { dst.Store(0, src.Load(0)); }
"#;
            const VS_PS: &str = r#"
#define RS "RootFlags(ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT)"
[RootSignature(RS)]
float4 vs(float4 p : POSITION) : SV_Position { return p; }
[RootSignature(RS)]
float4 ps() : SV_Target { return 1; }
"#;
            let cs_b = crate::host::compile(CS, s!("main"), s!("cs_5_1")).unwrap();
            let vs_b = crate::host::compile(VS_PS, s!("vs"), s!("vs_5_1")).unwrap();
            let ps_b = crate::host::compile(VS_PS, s!("ps"), s!("ps_5_1")).unwrap();
            let cs_root: ID3D12RootSignature = device.CreateRootSignature(0, &cs_b).unwrap();
            let cs_pso: ID3D12PipelineState = device
                .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&cs_root),
                    CS: D3D12_SHADER_BYTECODE { pShaderBytecode: cs_b.as_ptr().cast(), BytecodeLength: cs_b.len() },
                    ..Default::default()
                })
                .unwrap();
            let gfx_root: ID3D12RootSignature = device.CreateRootSignature(0, &vs_b).unwrap();
            let elem = D3D12_INPUT_ELEMENT_DESC {
                SemanticName: s!("POSITION"),
                Format: DXGI_FORMAT_R32G32B32A32_FLOAT,
                InputSlotClass: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
                ..Default::default()
            };
            let mut gfx_desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&gfx_root),
                VS: D3D12_SHADER_BYTECODE { pShaderBytecode: vs_b.as_ptr().cast(), BytecodeLength: vs_b.len() },
                PS: D3D12_SHADER_BYTECODE { pShaderBytecode: ps_b.as_ptr().cast(), BytecodeLength: ps_b.len() },
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    ..Default::default()
                },
                InputLayout: D3D12_INPUT_LAYOUT_DESC { pInputElementDescs: &elem, NumElements: 1 },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            gfx_desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
            gfx_desc.BlendState.RenderTarget[0].RenderTargetWriteMask = 0xF;
            let gfx_pso: ID3D12PipelineState = device.CreateGraphicsPipelineState(&gfx_desc).unwrap();

            let mut rt: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &D3D12_RESOURCE_DESC {
                        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                        Width: 8,
                        Height: 8,
                        DepthOrArraySize: 1,
                        MipLevels: 1,
                        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                        ..Default::default()
                    },
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    None,
                    &mut rt,
                )
                .unwrap();
            let rt = rt.unwrap();
            let rtv_heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 1,
                    ..Default::default()
                })
                .unwrap();
            let rtv = rtv_heap.GetCPUDescriptorHandleForHeapStart();
            device.CreateRenderTargetView(&rt, None, rtv);

            let make_cl = || -> (ID3D12CommandAllocator, ID3D12GraphicsCommandList7) {
                let a: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                let l: ID3D12GraphicsCommandList7 = device
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &a, None)
                    .unwrap();
                (a, l)
            };
            let mut run_batch = |lists: &[&ID3D12GraphicsCommandList7]| {
                let cmd: Vec<Option<ID3D12CommandList>> = lists.iter().map(|l| Some((*l).cast().unwrap())).collect();
                queue.ExecuteCommandLists(&cmd);
                fence_val += 1;
                queue.Signal(&fence, fence_val).unwrap();
                fence.SetEventOnCompletion(fence_val, ev).unwrap();
                WaitForSingleObject(ev, INFINITE);
            };
            let rec_srv = |l: &ID3D12GraphicsCommandList7, b: &ID3D12Resource| {
                l.SetComputeRootSignature(&cs_root);
                l.SetPipelineState(&cs_pso);
                l.SetComputeRootShaderResourceView(0, b.GetGPUVirtualAddress());
                l.SetComputeRootUnorderedAccessView(1, out_uav.GetGPUVirtualAddress());
                l.Dispatch(1, 1, 1);
            };
            let rec_uav = |l: &ID3D12GraphicsCommandList7, b: &ID3D12Resource| {
                l.SetComputeRootSignature(&cs_root);
                l.SetPipelineState(&cs_pso);
                l.SetComputeRootShaderResourceView(0, out_uav.GetGPUVirtualAddress());
                l.SetComputeRootUnorderedAccessView(1, b.GetGPUVirtualAddress());
                l.Dispatch(1, 1, 1);
            };
            let rec_vb = |l: &ID3D12GraphicsCommandList7, b: &ID3D12Resource| {
                let vbv = D3D12_VERTEX_BUFFER_VIEW {
                    BufferLocation: b.GetGPUVirtualAddress(),
                    SizeInBytes: 64,
                    StrideInBytes: 16,
                };
                l.SetGraphicsRootSignature(&gfx_root);
                l.SetPipelineState(&gfx_pso);
                l.IASetVertexBuffers(0, Some(&[vbv]));
                l.OMSetRenderTargets(1, Some(&rtv), false, None);
                l.RSSetViewports(&[D3D12_VIEWPORT { Width: 8.0, Height: 8.0, MaxDepth: 1.0, ..Default::default() }]);
                l.RSSetScissorRects(&[RECT { left: 0, top: 0, right: 8, bottom: 8 }]);
                l.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(4));
                l.DrawInstanced(3, 1, 0, 0);
            };
            let emit_global_and_bufs = |l: &ID3D12GraphicsCommandList7, bb: &mut [D3D12_BUFFER_BARRIER]| {
                let g = D3D12_GLOBAL_BARRIER {
                    SyncBefore: D3D12_BARRIER_SYNC_ALL,
                    SyncAfter: D3D12_BARRIER_SYNC_ALL,
                    AccessBefore: D3D12_BARRIER_ACCESS_COMMON,
                    AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
                };
                let groups = [
                    D3D12_BARRIER_GROUP {
                        Type: D3D12_BARRIER_TYPE_GLOBAL,
                        NumBarriers: 1,
                        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: &g },
                    },
                    D3D12_BARRIER_GROUP {
                        Type: D3D12_BARRIER_TYPE_BUFFER,
                        NumBarriers: bb.len() as u32,
                        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: bb.as_ptr() },
                    },
                ];
                l.Barrier(&groups);
                drop_buf_barriers(bb);
            };
            let emit_global_and_buf = |l: &ID3D12GraphicsCommandList7,
                                       b: &ID3D12Resource,
                                       sb: D3D12_BARRIER_SYNC,
                                       sa: D3D12_BARRIER_SYNC,
                                       ab: D3D12_BARRIER_ACCESS,
                                       aa: D3D12_BARRIER_ACCESS| {
                let mut bb = [buf_barrier(b, sb, sa, ab, aa)];
                emit_global_and_bufs(l, &mut bb);
            };

            let _ = drain_debug_errors(&iq);

            // 1) Fixed 2-buf `place_copy`, same-CL write to `from`, `place_constant`,
            //    and self-copy `place_copy` (keeping `between` on pure legacy barriers
            //    matching `between_common`), after UAV/VB/SRV mixes and followed by
            //    same-batch VB + SRV on both buffers.
            let from = fresh_uav();
            let to = fresh_uav();
            let cbv = fresh_uav();
            let between = fresh_uav();
            {
                let (_a0, l0) = make_cl();
                rec_uav(&l0, &from);
                rec_vb(&l0, &to);
                l0.Close().unwrap();

                let (_a1, l1) = make_cl();
                rec_srv(&l1, &to);
                // 2-buf place_copy (to <- from): both `from` and `to` return to COMMON.
                emit_global_and_bufs(&l1, &mut [
                    buf_barrier(
                        &from,
                        D3D12_BARRIER_SYNC_ALL,
                        D3D12_BARRIER_SYNC_COPY,
                        D3D12_BARRIER_ACCESS_COMMON,
                        D3D12_BARRIER_ACCESS_COPY_SOURCE,
                    ),
                    buf_barrier(
                        &to,
                        D3D12_BARRIER_SYNC_ALL,
                        D3D12_BARRIER_SYNC_COPY,
                        D3D12_BARRIER_ACCESS_COMMON,
                        D3D12_BARRIER_ACCESS_COPY_DEST,
                    ),
                ]);
                l1.CopyBufferRegion(&to, 0, &from, 0, 256);
                emit_global_and_bufs(&l1, &mut [
                    buf_barrier(
                        &to,
                        D3D12_BARRIER_SYNC_COPY,
                        D3D12_BARRIER_SYNC_ALL,
                        D3D12_BARRIER_ACCESS_COPY_DEST,
                        D3D12_BARRIER_ACCESS_COMMON,
                    ),
                    buf_barrier(
                        &from,
                        D3D12_BARRIER_SYNC_COPY,
                        D3D12_BARRIER_SYNC_ALL,
                        D3D12_BARRIER_ACCESS_COPY_SOURCE,
                        D3D12_BARRIER_ACCESS_COMMON,
                    ),
                ]);
                // Same-CL write to `from` after it was read by `place_copy` must
                // see `COMMON` (not promoted `COPY_SOURCE` -> id=538/id=1351).
                emit_global_and_buf(
                    &l1,
                    &from,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_ACCESS_COMMON,
                    D3D12_BARRIER_ACCESS_COPY_DEST,
                );
                l1.CopyBufferRegion(&from, 0, &upload, 0, 256);
                emit_global_and_buf(
                    &l1,
                    &from,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_ACCESS_COPY_DEST,
                    D3D12_BARRIER_ACCESS_COMMON,
                );
                // place_constant (cbv <- to)
                emit_global_and_buf(
                    &l1,
                    &to,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_ACCESS_COMMON,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                );
                l1.CopyBufferRegion(&cbv, 0, &to, 0, 256);
                l1.ResourceBarrier(&[transition(&cbv, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_GENERIC_READ)]);
                emit_global_and_buf(
                    &l1,
                    &to,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                    D3D12_BARRIER_ACCESS_COMMON,
                );
                // self-copy place_copy (to <- to via legacy `between`) after VB
                rec_vb(&l1, &to);
                emit_global_and_buf(
                    &l1,
                    &to,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_ACCESS_COMMON,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                );
                l1.CopyBufferRegion(&between, 0, &to, 0, 256);
                l1.ResourceBarrier(&[transition(&between, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
                emit_global_and_buf(
                    &l1,
                    &to,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_ACCESS_COPY_SOURCE,
                    D3D12_BARRIER_ACCESS_COPY_DEST,
                );
                l1.CopyBufferRegion(&to, 256, &between, 0, 256);
                emit_global_and_buf(
                    &l1,
                    &to,
                    D3D12_BARRIER_SYNC_COPY,
                    D3D12_BARRIER_SYNC_ALL,
                    D3D12_BARRIER_ACCESS_COPY_DEST,
                    D3D12_BARRIER_ACCESS_COMMON,
                );
                // between_common at list close
                l1.ResourceBarrier(&[transition(&between, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_COMMON)]);
                l1.Close().unwrap();

                let (_a2, l2) = make_cl();
                rec_vb(&l2, &from);
                rec_vb(&l2, &to);
                l2.Close().unwrap();

                let (_a3, l3) = make_cl();
                rec_srv(&l3, &from);
                rec_srv(&l3, &to);
                l3.Close().unwrap();

                run_batch(&[&l0, &l1, &l2, &l3]);
                let errs = drain_debug_errors(&iq);
                assert!(errs.is_empty(), "fixed place_copy/constant/self-copy emitted D3D12 errors: {errs:?}");
            }

            // 2) Fixed `sync` returning touched `Shadow::buffer` to `COMMON`
            //    (`Copy -> 0x40 -> SRV -> COMMON` and `Copy -> UAV -> 0x40 -> SRV -> COMMON`),
            //    followed by same-batch VB + SRV + VB.
            {
                let b1 = fresh_uav();
                let b2 = fresh_uav();
                let (_a0, l0) = make_cl();
                l0.CopyBufferRegion(&b1, 0, &upload, 0, 256);
                l0.CopyBufferRegion(&b2, 0, &upload, 0, 256);
                l0.ResourceBarrier(&[transition(&b2, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
                rec_uav(&l0, &b2);
                l0.ResourceBarrier(&[
                    transition(&b1, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                    transition(&b2, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE),
                ]);
                rec_srv(&l0, &b1);
                rec_srv(&l0, &b2);
                l0.ResourceBarrier(&[
                    transition(&b1, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COMMON),
                    transition(&b2, D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_COMMON),
                ]);
                l0.Close().unwrap();

                let (_a1, l1) = make_cl();
                rec_vb(&l1, &b1);
                rec_vb(&l1, &b2);
                l1.Close().unwrap();

                let (_a2, l2) = make_cl();
                rec_srv(&l2, &b1);
                rec_srv(&l2, &b2);
                l2.Close().unwrap();

                let (_a3, l3) = make_cl();
                rec_vb(&l3, &b1);
                l3.Close().unwrap();

                run_batch(&[&l0, &l1, &l2, &l3]);
                let errs = drain_debug_errors(&iq);
                assert!(errs.is_empty(), "fixed sync->COMMON emitted D3D12 errors: {errs:?}");
            }

            // 3) Positive controls proving the Agility SDK 1.620.2 debug layer is
            //    actively catching `id=538` regressions:
            //    (a) Omitting `restore -> COMMON` after `sync` leaves `b` in `0x40`
            //        (`NON_PIXEL_SHADER_RESOURCE`), firing `id=538` on `IASetVertexBuffers`.
            //    (b) Leaving an Enhanced `D3D12_BUFFER_BARRIER` stranded in `COPY_DEST`
            //        without returning to `COMMON` fires `id=538` on the next batch's `VB`.
            {
                let un_restored = fresh_uav();
                let (_a0, l0) = make_cl();
                l0.CopyBufferRegion(&un_restored, 0, &upload, 0, 256);
                l0.ResourceBarrier(&[transition(
                    &un_restored,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                )]);
                rec_srv(&l0, &un_restored);
                l0.Close().unwrap();

                let (_a1, l1) = make_cl();
                rec_vb(&l1, &un_restored);
                l1.Close().unwrap();

                run_batch(&[&l0, &l1]);
                let errs = drain_debug_errors(&iq);
                assert!(
                    errs.iter().any(|(_, id, _)| *id == 538),
                    "positive control (a) expected id=538 on un-restored 0x40 -> VB, got: {errs:?}"
                );
            }
            {
                const CS_STATIC: &str = r#"
#define RS "SRV(t0), UAV(u0)"
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer dst : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { dst.Store(0, src.Load(0)); }
"#;
                let s_b = crate::host::compile(CS_STATIC, s!("main"), s!("cs_5_1")).unwrap();
                let s_root: ID3D12RootSignature = device.CreateRootSignature(0, &s_b).unwrap();
                let s_pso: ID3D12PipelineState = device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&s_root),
                        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: s_b.as_ptr().cast(), BytecodeLength: s_b.len() },
                        ..Default::default()
                    })
                    .unwrap();

                let mut run_t6 = |use_static: bool, order_srv_first: bool| -> Vec<(i32, i32, String)> {
                    let stranded = fresh_uav();
                    let (_a0, l0) = make_cl();
                    let mut bb = [buf_barrier(
                        &stranded,
                        D3D12_BARRIER_SYNC_ALL,
                        D3D12_BARRIER_SYNC_COPY,
                        D3D12_BARRIER_ACCESS_COMMON,
                        D3D12_BARRIER_ACCESS_COPY_SOURCE,
                    )];
                    l0.Barrier(&[D3D12_BARRIER_GROUP {
                        Type: D3D12_BARRIER_TYPE_BUFFER,
                        NumBarriers: 1,
                        Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: bb.as_ptr() },
                    }]);
                    drop_buf_barriers(&mut bb);
                    l0.CopyBufferRegion(&out_uav, 0, &stranded, 0, 256);
                    l0.Close().unwrap();

                    let rec_s = |l: &ID3D12GraphicsCommandList7| {
                        if use_static {
                            l.SetComputeRootSignature(&s_root);
                            l.SetPipelineState(&s_pso);
                            l.SetComputeRootShaderResourceView(0, stranded.GetGPUVirtualAddress());
                            l.SetComputeRootUnorderedAccessView(1, out_uav.GetGPUVirtualAddress());
                            l.Dispatch(1, 1, 1);
                        } else {
                            rec_srv(l, &stranded);
                        }
                    };
                    let (_a1, l1) = make_cl();
                    let (_a2, l2) = make_cl();
                    if order_srv_first {
                        rec_s(&l1);
                        rec_vb(&l2, &stranded);
                    } else {
                        rec_vb(&l1, &stranded);
                        rec_s(&l2);
                    }
                    l1.Close().unwrap();
                    l2.Close().unwrap();
                    run_batch(&[&l0, &l1, &l2]);
                    drain_debug_errors(&iq)
                };
                let e_vol_vs = run_t6(false, false);
                let e_sta_vs = run_t6(true, false);
                let e_vol_sv = run_t6(false, true);
                let e_sta_sv = run_t6(true, true);
                assert!(e_vol_vs.is_empty(), "DATA_VOLATILE root SRV should avoid id=538 (VB->SRV), got: {e_vol_vs:?}");
                assert!(e_vol_sv.is_empty(), "DATA_VOLATILE root SRV should avoid id=538 (SRV->VB), got: {e_vol_sv:?}");
                assert!(
                    e_sta_vs.iter().any(|(_, id, _)| *id == 538) && e_sta_sv.iter().any(|(_, id, _)| *id == 538),
                    "positive control (b) expected id=538 in both directions on stranded enhanced buffer barrier + static RS, got vs={e_sta_vs:?} sv={e_sta_sv:?}"
                );
                // With matching `post -> COMMON` emitted, even a static root SRV emits 0 errors.
                let mut run_with_post = |use_static: bool, global: bool| -> Vec<(i32, i32, String)> {
                    let b = fresh_uav();
                    let (_a0, l0) = make_cl();
                    if global {
                        emit_global_and_buf(
                            &l0,
                            &b,
                            D3D12_BARRIER_SYNC_ALL,
                            D3D12_BARRIER_SYNC_COPY,
                            D3D12_BARRIER_ACCESS_COMMON,
                            D3D12_BARRIER_ACCESS_COPY_DEST,
                        );
                    } else {
                        let mut bb = [buf_barrier(
                            &b,
                            D3D12_BARRIER_SYNC_ALL,
                            D3D12_BARRIER_SYNC_COPY,
                            D3D12_BARRIER_ACCESS_COMMON,
                            D3D12_BARRIER_ACCESS_COPY_DEST,
                        )];
                        l0.Barrier(&[D3D12_BARRIER_GROUP {
                            Type: D3D12_BARRIER_TYPE_BUFFER,
                            NumBarriers: 1,
                            Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: bb.as_ptr() },
                        }]);
                        drop_buf_barriers(&mut bb);
                    }
                    l0.CopyBufferRegion(&b, 0, &upload, 0, 256);
                    if global {
                        emit_global_and_buf(
                            &l0,
                            &b,
                            D3D12_BARRIER_SYNC_COPY,
                            D3D12_BARRIER_SYNC_ALL,
                            D3D12_BARRIER_ACCESS_COPY_DEST,
                            D3D12_BARRIER_ACCESS_COMMON,
                        );
                    } else {
                        let mut bb = [buf_barrier(
                            &b,
                            D3D12_BARRIER_SYNC_COPY,
                            D3D12_BARRIER_SYNC_ALL,
                            D3D12_BARRIER_ACCESS_COPY_DEST,
                            D3D12_BARRIER_ACCESS_COMMON,
                        )];
                        l0.Barrier(&[D3D12_BARRIER_GROUP {
                            Type: D3D12_BARRIER_TYPE_BUFFER,
                            NumBarriers: 1,
                            Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: bb.as_ptr() },
                        }]);
                        drop_buf_barriers(&mut bb);
                    }
                    l0.Close().unwrap();
                    let (_a1, l1) = make_cl();
                    rec_vb(&l1, &b);
                    l1.Close().unwrap();
                    let (_a2, l2) = make_cl();
                    if use_static {
                        l2.SetComputeRootSignature(&s_root);
                        l2.SetPipelineState(&s_pso);
                        l2.SetComputeRootShaderResourceView(0, b.GetGPUVirtualAddress());
                        l2.SetComputeRootUnorderedAccessView(1, out_uav.GetGPUVirtualAddress());
                        l2.Dispatch(1, 1, 1);
                    } else {
                        rec_srv(&l2, &b);
                    }
                    l2.Close().unwrap();
                    let (_a3, l3) = make_cl();
                    rec_vb(&l3, &b);
                    l3.Close().unwrap();
                    run_batch(&[&l0, &l1, &l2, &l3]);
                    drain_debug_errors(&iq)
                };
                assert!(run_with_post(true, true).is_empty(), "post->COMMON (global) with static SRV should emit 0 errors");
                assert!(run_with_post(true, false).is_empty(), "post->COMMON (narrow) with static SRV should emit 0 errors");
                assert!(run_with_post(false, true).is_empty(), "post->COMMON (global) with volatile SRV should emit 0 errors");
            }

            let _ = CloseHandle(ev);
        }
    }

    /// Verifies that:
    /// 1. Our internal `#define RS` shaders with `flags=DATA_VOLATILE` (both root
    ///    descriptors like `CARD_COMPARE`/`CARD_COMPARE_BATCH` and descriptor tables
    ///    like `ambient`/`PLANE_STEPS`/`PLANE_FLOATS`) compile cleanly and produce
    ///    0 `id=1003` errors when a bound resource transitions to a writable state
    ///    between two `Dispatch` calls without rebinding.
    /// 2. Positive control: omitting `flags=DATA_VOLATILE` reproduces `id=1003` on
    ///    the exact same `Dispatch -> transition(COPY_DEST) -> Copy -> transition(SRV) -> Dispatch`
    ///    sequence.
    #[test]
    fn internal_root_signatures_set_data_volatile_and_avoid_id1003() {
        use super::transition;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_TYPELESS, DXGI_SAMPLE_DESC};
        use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
        use windows::core::{Interface, s};

        // Compile production internal shaders from `host.rs` (`PLANE_STEPS`,
        // `PLANE_FLOATS`, `CARD_COMPARE`, `CARD_COMPARE_BATCH`).
        let plane_steps = crate::host::compile(super::PLANE_STEPS, s!("plane"), s!("ps_5_1")).unwrap();
        let plane_floats = crate::host::compile(super::PLANE_FLOATS, s!("plane"), s!("ps_5_1")).unwrap();
        let card_cmp = crate::host::compile(super::CARD_COMPARE, s!("main"), s!("cs_5_1")).unwrap();
        let card_batch = crate::host::compile(super::CARD_COMPARE_BATCH, s!("main"), s!("cs_5_1")).unwrap();

        let Some((device, iq, agility)) = standalone_debug_device() else {
            return;
        };
        let sdk_present = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("target")
            .join("diag")
            .join("D3D12")
            .join("D3D12Core.dll")
            .exists();
        if sdk_present {
            assert!(agility, "target/diag/D3D12/D3D12Core.dll is present; must load Agility SDK 1.620.2");
        }

        // SAFETY: valid D3D12 root signatures, compute PSOs, buffers, and fence wait.
        unsafe {
            let _: ID3D12RootSignature = device.CreateRootSignature(0, &plane_steps).unwrap();
            let _: ID3D12RootSignature = device.CreateRootSignature(0, &plane_floats).unwrap();
            let _: ID3D12RootSignature = device.CreateRootSignature(0, &card_cmp).unwrap();
            let _: ID3D12RootSignature = device.CreateRootSignature(0, &card_batch).unwrap();

            const VOLATILE_ROOT_CS: &str = r#"
#define RS "SRV(t0, flags=DATA_VOLATILE), UAV(u0, flags=DATA_VOLATILE)"
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer dst : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { dst.Store(0, src.Load(0)); }
"#;
            const VOLATILE_TABLE_CS: &str = r#"
#define RS "DescriptorTable(SRV(t0, flags=DESCRIPTORS_VOLATILE|DATA_VOLATILE)), UAV(u0, flags=DATA_VOLATILE)"
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer dst : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { dst.Store(0, src.Load(0)); }
"#;
            const STATIC_DEFAULT_CS: &str = r#"
#define RS "SRV(t0), UAV(u0)"
ByteAddressBuffer src : register(t0);
RWByteAddressBuffer dst : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main() { dst.Store(0, src.Load(0)); }
"#;
            let build_cs = |src: &str| -> (ID3D12RootSignature, ID3D12PipelineState) {
                let b = crate::host::compile(src, s!("main"), s!("cs_5_1")).unwrap();
                let root: ID3D12RootSignature = device.CreateRootSignature(0, &b).unwrap();
                let pso: ID3D12PipelineState = device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: b.as_ptr().cast(), BytecodeLength: b.len() },
                        ..Default::default()
                    })
                    .unwrap();
                (root, pso)
            };
            let (vol_root, vol_pso) = build_cs(VOLATILE_ROOT_CS);
            let (tbl_root, tbl_pso) = build_cs(VOLATILE_TABLE_CS);
            let (sta_root, sta_pso) = build_cs(STATIC_DEFAULT_CS);

            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .unwrap();
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let ev = CreateEventW(None, false, false, None).unwrap();
            let mut fence_val = 0u64;

            let make_buf = |heap_type: D3D12_HEAP_TYPE, flags: D3D12_RESOURCE_FLAGS, init: D3D12_RESOURCE_STATES| {
                let mut res: Option<ID3D12Resource> = None;
                device
                    .CreateCommittedResource(
                        &D3D12_HEAP_PROPERTIES { Type: heap_type, ..Default::default() },
                        D3D12_HEAP_FLAG_NONE,
                        &D3D12_RESOURCE_DESC {
                            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                            Width: 256,
                            Height: 1,
                            DepthOrArraySize: 1,
                            MipLevels: 1,
                            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                            Flags: flags,
                            ..Default::default()
                        },
                        init,
                        None,
                        &mut res,
                    )
                    .unwrap();
                res.unwrap()
            };
            let src_buf = make_buf(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
            let dst_buf = make_buf(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
            let up_buf = make_buf(D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);

            let srv_heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    ..Default::default()
                })
                .unwrap();
            device.CreateShaderResourceView(
                &src_buf,
                Some(&D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV {
                            FirstElement: 0,
                            NumElements: 64,
                            StructureByteStride: 0,
                            Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                        },
                    },
                }),
                srv_heap.GetCPUDescriptorHandleForHeapStart(),
            );

            let mut run_two_dispatches = |root: &ID3D12RootSignature, pso: &ID3D12PipelineState, use_table: bool| -> Vec<(i32, i32, String)> {
                let _ = drain_debug_errors(&iq);
                let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
                let list: ID3D12GraphicsCommandList = device
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                    .unwrap();
                list.SetComputeRootSignature(root);
                list.SetPipelineState(pso);
                if use_table {
                    list.SetDescriptorHeaps(&[Some(srv_heap.clone())]);
                    list.SetComputeRootDescriptorTable(0, srv_heap.GetGPUDescriptorHandleForHeapStart());
                } else {
                    list.SetComputeRootShaderResourceView(0, src_buf.GetGPUVirtualAddress());
                }
                list.SetComputeRootUnorderedAccessView(1, dst_buf.GetGPUVirtualAddress());
                list.Dispatch(1, 1, 1);
                // Mutate `src_buf` via writable state transition without rebinding t0.
                list.ResourceBarrier(&[transition(
                    &src_buf,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                )]);
                list.CopyBufferRegion(&src_buf, 0, &up_buf, 0, 64);
                list.ResourceBarrier(&[transition(
                    &src_buf,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                )]);
                list.Dispatch(1, 1, 1);
                list.ResourceBarrier(&[transition(
                    &src_buf,
                    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
                    D3D12_RESOURCE_STATE_COMMON,
                )]);
                list.Close().unwrap();
                let cmd: ID3D12CommandList = list.cast().unwrap();
                queue.ExecuteCommandLists(&[Some(cmd)]);
                fence_val += 1;
                queue.Signal(&fence, fence_val).unwrap();
                fence.SetEventOnCompletion(fence_val, ev).unwrap();
                WaitForSingleObject(ev, INFINITE);
                drain_debug_errors(&iq)
            };

            let errs_root = run_two_dispatches(&vol_root, &vol_pso, false);
            assert!(
                errs_root.is_empty(),
                "DATA_VOLATILE root descriptor shader should emit 0 errors, got: {errs_root:?}"
            );

            let errs_table = run_two_dispatches(&tbl_root, &tbl_pso, true);
            assert!(
                errs_table.is_empty(),
                "DESCRIPTORS_VOLATILE|DATA_VOLATILE descriptor table shader should emit 0 errors, got: {errs_table:?}"
            );

            let errs_static = run_two_dispatches(&sta_root, &sta_pso, false);
            assert!(
                errs_static.iter().any(|(_, id, _)| *id == 1003),
                "positive control expected id=1003 without DATA_VOLATILE, got: {errs_static:?}"
            );

            let _ = CloseHandle(ev);
        }
    }
}
