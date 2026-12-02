//! M2 microbenchmark: what one closest-hit traversal costs on the RT cores
//! (`RayQuery` against an M1 BLAS) for the same rays and triangles that the
//! emulated node test (`crates/victory-shader/src/emit/intersect.rs`, the
//! DXIL for `image_bvh64_intersect_ray`) is timed on.
//!
//! ```text
//! cargo run --release -p victory-gpu --example rt_cost
//! cargo run --release -p victory-gpu --example rt_cost -- <dump-dir> 0xc89000100 1000000
//! ```
//!
//! This side of the experiment:
//!
//! 1. extracts structure `0xc89000100`'s triangles exactly as `blas_probe`
//!    does, builds one BLAS (`PREFER_FAST_TRACE`) and one TLAS;
//! 2. makes the ray set (origins uniform in 3x the bounds, aimed at a random
//!    point of a random triangle, extent 8x the bounds);
//! 3. traces it with an inline `RayQuery` compute shader, once to warm up,
//!    then 10 dispatches timed with D3D12 timestamp queries;
//! 4. traverses a four-wide console-format BVH over the same triangles on the
//!    CPU with `victory_shader::bvh` (the reference the emitted DXIL matches
//!    bit for bit in the crate's tests), counts node tests per ray, and writes
//!    the exact (ray, node) work items for the emulated shader to
//!    `RT_COST_WORK` (default `%TEMP%\rt_cost_work.bin`);
//! 5. compares the hardware's closest hits with that traversal's.
//!
//! No game process, no experimental features: retail DXR only.

use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Write};
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result};
use victory_shader::bvh;
use windows::Win32::Graphics::Direct3D::{D3D_FEATURE_LEVEL_12_0, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;

const PAGE: u64 = 1 << 16;
const MAX_STRUCTURE: u64 = 64 << 20;
const DEFAULT_RAYS: usize = 1_000_000;
const WARMUP: usize = 1;
const REPS: usize = 10;
/// Rays whose node tests are handed to the emulated shader.
const EMU_RAYS: usize = 20_000;

// ---- the dump, as arena_scan.rs and blas_probe.rs read it ----------------

#[derive(Clone, Copy)]
struct PageMapped {
    arena: usize,
    offset: u64,
}

struct Dump {
    pages: HashMap<u64, PageMapped>,
    reverse: HashMap<(usize, u64), u64>,
    arenas: Vec<File>,
    arena_len: Vec<u64>,
}

impl Dump {
    fn open(dir: &Path) -> io::Result<Self> {
        let text = std::fs::read_to_string(dir.join("pages.txt"))?;
        let mut pages = HashMap::new();
        let mut reverse = HashMap::new();
        for line in text.lines() {
            let mut t = line.split_whitespace();
            let (Some(page), Some(arena), Some(offset)) = (t.next(), t.next(), t.next()) else {
                continue;
            };
            if !page.starts_with("0x") {
                continue;
            }
            let (Ok(page), Ok(arena), Ok(offset)) = (
                u64::from_str_radix(&page[2..], 16),
                arena.parse::<usize>(),
                u64::from_str_radix(offset.trim_start_matches("0x"), 16),
            ) else {
                continue;
            };
            pages.insert(page, PageMapped { arena, offset });
            reverse.insert((arena, offset), page);
        }
        let mut arenas = Vec::new();
        let mut arena_len = Vec::new();
        let mut n = 0;
        loop {
            let path = dir.join(format!("arena-{n}.bin"));
            match File::open(&path) {
                Ok(file) => {
                    arena_len.push(file.metadata()?.len());
                    arenas.push(file);
                    n += 1;
                }
                Err(_) => break,
            }
        }
        Ok(Self {
            pages,
            reverse,
            arenas,
            arena_len,
        })
    }

    fn title_of(&self, arena: usize, offset: u64) -> Option<u64> {
        let page_offset = offset & !(PAGE - 1);
        self.reverse
            .get(&(arena, page_offset))
            .map(|page| page + (offset - page_offset))
    }

    fn read_at(&self, arena: usize, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let mut out = vec![0u8; len];
        let mut got = 0;
        while got < len {
            let n = self.arenas[arena].seek_read(&mut out[got..], offset + got as u64)?;
            if n == 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "arena short"));
            }
            got += n;
        }
        Ok(out)
    }

    fn read_title(&self, address: u64, len: usize) -> io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(len);
        let mut at = address;
        let mut left = len;
        while left > 0 {
            let page = at & !(PAGE - 1);
            let Some(p) = self.pages.get(&page) else {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("page {page:#x} not mapped"),
                ));
            };
            let take = left.min((PAGE - (at - page)) as usize);
            let bytes = self.read_at(p.arena, p.offset + (at - page), take)?;
            out.extend_from_slice(&bytes);
            at += take as u64;
            left -= take;
        }
        Ok(out)
    }
}

#[derive(Clone, Copy)]
struct Header {
    marks: u16,
    size: u64,
    nodes: u32,
    elements: u32,
    box_offset: u32,
    root: u32,
    element_offset: u32,
}

impl Header {
    fn parse(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < 64 {
            return None;
        }
        let w = |i: usize| u32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap());
        let version = w(0) & 0xffff;
        if version != 6 {
            return None;
        }
        let marks = (w(0) >> 16) as u16;
        let nodes = w(1).checked_add(1)?;
        let size = u64::from(nodes) * 64;
        let elements = w(3);
        let (box_offset, root, element_offset, _parent) = (w(10), w(12), w(13), w(14) as i32);
        if size > MAX_STRUCTURE
            || nodes == 0
            || elements == 0
            || box_offset % 64 != 0
            || element_offset % 64 != 0
            || element_offset < 64
            || box_offset <= element_offset
            || u64::from(box_offset) >= size
            || u64::from(element_offset) + u64::from(elements) * 64 > u64::from(box_offset)
            || (root & 7) < 4
            || (root & 7) > 5
            || (root >> 3) >= nodes
        {
            return None;
        }
        Some(Self {
            marks,
            size,
            nodes,
            elements,
            box_offset,
            root,
            element_offset,
        })
    }
}

#[derive(Clone)]
struct Triangle {
    p: [[f32; 3]; 3],
}

fn is_degenerate(p: &[[f32; 3]; 3]) -> bool {
    let e1 = [p[1][0] - p[0][0], p[1][1] - p[0][1], p[1][2] - p[0][2]];
    let e2 = [p[2][0] - p[0][0], p[2][1] - p[0][1], p[2][2] - p[0][2]];
    let c = [
        e1[1] * e2[2] - e1[2] * e2[1],
        e1[2] * e2[0] - e1[0] * e2[2],
        e1[0] * e2[1] - e1[1] * e2[0],
    ];
    c == [0.0; 3]
}

fn triangles_of_element_bytes(bytes: &[u8], elements: u32) -> Vec<Triangle> {
    let mut tris = Vec::new();
    for e in 0..elements {
        let leaf = &bytes[e as usize * 64..e as usize * 64 + 64];
        let words: [u32; 28] = std::array::from_fn(|i| {
            if i < 16 {
                u32::from_le_bytes(leaf[4 * i..4 * i + 4].try_into().unwrap())
            } else {
                0
            }
        });
        let id = words[15];
        for k in 0..2u32 {
            let b = (id >> (8 * k)) & 0xff;
            let i = b & 3;
            let j = (b >> 2) & 3;
            if i == j || i + j >= 4 {
                continue;
            }
            let p = bvh::triangle_vertices(&words, k);
            if p.iter().flatten().any(|v| !v.is_finite()) || is_degenerate(&p) {
                continue;
            }
            tris.push(Triangle { p });
        }
    }
    tris
}

fn bounds_of(tris: &[Triangle]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for t in tris {
        for p in t.p {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
    }
    (lo, hi)
}

struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 40) as f32) / (1u32 << 24) as f32
    }
}

/// The M0 ray set: origins uniform in 3x the bounds, aimed at a random point
/// of a random triangle, extent 8x the bounds.
fn make_rays(tris: &[Triangle], count: usize) -> Vec<bvh::Ray> {
    let (lo, hi) = bounds_of(tris);
    let center = [0, 1, 2].map(|a| (lo[a] + hi[a]) * 0.5);
    let size = (0..3)
        .map(|a| hi[a] - lo[a])
        .fold(0.0f32, f32::max)
        .max(1e-3);
    let mut rng = Lcg(0x9e37_79b9_7f4a_7c15);
    let mut rays = Vec::with_capacity(count);
    for _ in 0..count {
        let origin = [
            center[0] + (rng.next() - 0.5) * size * 3.0,
            center[1] + (rng.next() - 0.5) * size * 3.0,
            center[2] + (rng.next() - 0.5) * size * 3.0,
        ];
        let t = &tris[(rng.next() * tris.len() as f32) as usize % tris.len().max(1)];
        let (mut u, mut v) = (rng.next(), rng.next());
        if u + v > 1.0 {
            u = 1.0 - u;
            v = 1.0 - v;
        }
        let e1 = [
            t.p[1][0] - t.p[0][0],
            t.p[1][1] - t.p[0][1],
            t.p[1][2] - t.p[0][2],
        ];
        let e2 = [
            t.p[2][0] - t.p[0][0],
            t.p[2][1] - t.p[0][1],
            t.p[2][2] - t.p[0][2],
        ];
        let target = [
            t.p[0][0] + u * e1[0] + v * e2[0],
            t.p[0][1] + u * e1[1] + v * e2[1],
            t.p[0][2] + u * e1[2] + v * e2[2],
        ];
        let dir = [
            target[0] - origin[0],
            target[1] - origin[1],
            target[2] - origin[2],
        ];
        rays.push(bvh::Ray::new(origin, dir, size * 8.0));
    }
    rays
}

// ---- a four-wide console-format BVH over the same triangles ---------------

/// 64-byte node slot, as the instruction reads it.
type Slot = [u32; 16];

struct Tree {
    slots: Vec<Slot>,
    root: u32,
}

fn bounds_of_slice(tris: &[Triangle], ids: &[usize]) -> ([f32; 3], [f32; 3]) {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for &i in ids {
        for p in tris[i].p {
            for a in 0..3 {
                lo[a] = lo[a].min(p[a]);
                hi[a] = hi[a].max(p[a]);
            }
        }
    }
    (lo, hi)
}

/// A four-wide tree in the console format: `kind 5` box nodes with exact
/// 32-bit bounds (128 bytes), and one triangle per `kind 0` node. A node of
/// one triangle is named directly, as a leaf box with one triangle child
/// would only add a test.
fn build_tree(tris: &[Triangle]) -> Tree {
    fn triangle_node(t: &Triangle) -> Slot {
        let mut w = [0u32; 16];
        for (n, v) in t.p.iter().enumerate() {
            for (c, x) in v.iter().enumerate() {
                w[3 * n + c] = x.to_bits();
            }
        }
        w[15] = 0x09;
        w
    }
    fn build(slots: &mut Vec<Slot>, tris: &[Triangle], ids: &mut [usize], depth: usize) -> u32 {
        if ids.len() == 1 {
            let idx = slots.len();
            slots.push(triangle_node(&tris[ids[0]]));
            return (idx as u32) << 3;
        }
        if ids.len() <= 4 || depth > 48 {
            let mut children = [bvh::NONE; 4];
            let mut boxes = [[f32::NAN; 6]; 4];
            for (k, &i) in ids.iter().take(4).enumerate() {
                let mut one = [i];
                children[k] = build(slots, tris, &mut one, depth + 1);
                let (lo, hi) = bounds_of_slice(tris, &one);
                boxes[k] = [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]];
            }
            // A 128-byte node: keep it on two 64-byte slots.
            if slots.len() % 2 == 1 {
                slots.push([0u32; 16]);
            }
            let idx = slots.len() as u32;
            let mut w = [0u32; 28];
            w[..4].copy_from_slice(&children);
            for (b, bx) in boxes.iter().enumerate() {
                for (k, x) in bx.iter().enumerate() {
                    w[4 + 6 * b + k] = x.to_bits();
                }
            }
            let mut a = [0u32; 16];
            a.copy_from_slice(&w[..16]);
            let mut b = [0u32; 16];
            b[..12].copy_from_slice(&w[16..28]);
            slots.push(a);
            slots.push(b);
            return (idx << 3) | 5;
        }
        let (lo, hi) = bounds_of_slice(tris, ids);
        let axis = (0..3)
            .max_by(|a, b| (hi[*a] - lo[*a]).total_cmp(&(hi[*b] - lo[*b])))
            .unwrap();
        ids.sort_by(|&a, &b| {
            let ca = (tris[a].p[0][axis] + tris[a].p[1][axis] + tris[a].p[2][axis]) / 3.0;
            let cb = (tris[b].p[0][axis] + tris[b].p[1][axis] + tris[b].p[2][axis]) / 3.0;
            ca.total_cmp(&cb)
        });
        let quarters = ids.len().div_ceil(4);
        let mut children = [bvh::NONE; 4];
        let mut boxes = [[f32::NAN; 6]; 4];
        let mut at = 0usize;
        let mut k = 0usize;
        while at < ids.len() {
            let end = (at + quarters).min(ids.len());
            let chunk = &mut ids[at..end];
            children[k] = build(slots, tris, chunk, depth + 1);
            let (lo, hi) = bounds_of_slice(tris, &ids[at..end]);
            boxes[k] = [lo[0], lo[1], lo[2], hi[0], hi[1], hi[2]];
            at = end;
            k += 1;
        }
        if slots.len() % 2 == 1 {
            slots.push([0u32; 16]);
        }
        let idx = slots.len() as u32;
        let mut w = [0u32; 28];
        w[..4].copy_from_slice(&children);
        for (b, bx) in boxes.iter().enumerate() {
            for (j, x) in bx.iter().enumerate() {
                w[4 + 6 * b + j] = x.to_bits();
            }
        }
        let mut a = [0u32; 16];
        a.copy_from_slice(&w[..16]);
        let mut b = [0u32; 16];
        b[..12].copy_from_slice(&w[16..28]);
        slots.push(a);
        slots.push(b);
        (idx << 3) | 5
    }
    let mut slots = Vec::new();
    let mut ids: Vec<usize> = (0..tris.len()).collect();
    let root = build(&mut slots, tris, &mut ids, 0);
    Tree { slots, root }
}

fn node28(slots: &[Slot], idx: usize) -> [u32; 28] {
    let mut w = [0u32; 28];
    for k in 0..16 {
        w[k] = slots[idx][k];
    }
    if idx + 1 < slots.len() {
        for k in 0..12 {
            w[16 + k] = slots[idx + 1][k];
        }
    }
    w
}

/// One work item: the ray as the instruction takes it and the node pointer's
/// kind. The pointer is rebuilt as `base + idx * 64` by the emulated shader.
#[derive(Clone, Copy)]
struct WorkItem {
    idx: u32,
    kind: u32,
    ray: bvh::Ray,
}

/// A nearest-first traversal that tightens the extent to the closest hit, as
/// the title's programs do. Returns the closest distance, the node tests
/// spent, and (when asked) every node test.
fn traverse(
    slots: &[Slot],
    root: u32,
    ray: &bvh::Ray,
    mut work: Option<&mut Vec<WorkItem>>,
) -> (Option<f32>, usize) {
    let mut stack = vec![root];
    let mut best = f32::INFINITY;
    let mut tests = 0usize;
    while let Some(pointer) = stack.pop() {
        let idx = (pointer >> 3) as usize;
        let kind = pointer & 7;
        if idx >= slots.len() {
            continue;
        }
        let extent = best.min(ray.extent);
        let at = bvh::Ray {
            extent,
            ..*ray
        };
        tests += 1;
        if let Some(w) = work.as_deref_mut() {
            w.push(WorkItem { idx: idx as u32, kind, ray: at });
        }
        let words = node28(slots, idx);
        let hit = bvh::intersect(&words, kind, &at, true);
        if kind == 4 || kind == 5 {
            for &c in hit.iter().rev() {
                if c != bvh::NONE {
                    stack.push(c);
                }
            }
        } else {
            let t = f32::from_bits(hit[0]);
            let det = f32::from_bits(hit[1]);
            if t.is_finite() && det != 0.0 {
                let d = t / det;
                if d >= 0.0 && d <= ray.extent && d < best {
                    best = d;
                }
            }
        }
    }
    (best.is_finite().then_some(best), tests)
}

fn brute(tris: &[Triangle], ray: &bvh::Ray) -> Option<f32> {
    let mut best = f32::INFINITY;
    for t in tris {
        let hit = bvh::triangle(&t.p, ray);
        let (d, det) = (hit[0], hit[1]);
        if d.is_finite() && det != 0.0 {
            let d = d / det;
            if d >= 0.0 && d <= ray.extent && d < best {
                best = d;
            }
        }
    }
    best.is_finite().then_some(best)
}

// ---- D3D12 plumbing ------------------------------------------------------

fn buffer_desc(size: u64, uav: bool) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if uav {
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        } else {
            D3D12_RESOURCE_FLAG_NONE
        },
    }
}

fn heap_props(kind: D3D12_HEAP_TYPE) -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES {
        Type: kind,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
        MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
    }
}

fn make_buffer(
    device: &ID3D12Device,
    size: u64,
    kind: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
    uav: bool,
) -> Result<ID3D12Resource> {
    let size = size.max(256).next_multiple_of(256);
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &heap_props(kind),
            D3D12_HEAP_FLAG_NONE,
            &buffer_desc(size, uav),
            state,
            None,
            &mut resource,
        )?;
    }
    resource.context("CreateCommittedResource returned no resource")
}

fn upload(device: &ID3D12Device, bytes: &[u8]) -> Result<ID3D12Resource> {
    let resource = make_buffer(
        device,
        bytes.len() as u64,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
        false,
    )?;
    let mut data = std::ptr::null_mut();
    unsafe {
        resource.Map(0, None, Some(&mut data))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.cast::<u8>(), bytes.len());
        resource.Unmap(0, None);
    }
    Ok(resource)
}

struct Gpu {
    device: ID3D12Device,
    device5: ID3D12Device5,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList4,
    fence: ID3D12Fence,
    event: windows::Win32::Foundation::HANDLE,
    value: u64,
}

impl Gpu {
    fn new(device: ID3D12Device, device5: ID3D12Device5) -> Result<Self> {
        unsafe {
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
                Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                NodeMask: 0,
            })?;
            let allocator: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
            let list: ID3D12GraphicsCommandList4 =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)?;
            list.Close()?;
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
            let event = CreateEventW(None, false, false, None)?;
            Ok(Self {
                device,
                device5,
                queue,
                allocator,
                list,
                fence,
                event,
                value: 0,
            })
        }
    }

    fn wait(&mut self) -> Result<()> {
        self.value += 1;
        unsafe {
            self.queue.Signal(&self.fence, self.value)?;
            self.fence.SetEventOnCompletion(self.value, self.event)?;
            WaitForSingleObject(self.event, INFINITE);
        }
        Ok(())
    }

    fn begin(&mut self) -> Result<()> {
        unsafe {
            self.allocator.Reset()?;
            self.list.Reset(&self.allocator, None)?;
        }
        Ok(())
    }

    fn submit(&mut self) -> Result<()> {
        unsafe {
            self.list.Close()?;
            self.queue.ExecuteCommandLists(&[Some(self.list.cast()?)]);
        }
        self.wait()
    }
}

fn build_inputs(
    geometry: &D3D12_RAYTRACING_GEOMETRY_DESC,
    flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAGS,
) -> D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
    D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
        Flags: flags,
        NumDescs: 1,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
            pGeometryDescs: geometry,
        },
    }
}

fn build_as(
    gpu: &mut Gpu,
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    info: &D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
) -> Result<ID3D12Resource> {
    let result = make_buffer(
        &gpu.device,
        info.ResultDataMaxSizeInBytes,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        true,
    )?;
    let scratch = make_buffer(
        &gpu.device,
        info.ScratchDataSizeInBytes,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        true,
    )?;
    let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
        DestAccelerationStructureData: unsafe { result.GetGPUVirtualAddress() },
        Inputs: *inputs,
        SourceAccelerationStructureData: 0,
        ScratchAccelerationStructureData: unsafe { scratch.GetGPUVirtualAddress() },
    };
    gpu.begin()?;
    unsafe {
        gpu.list.BuildRaytracingAccelerationStructure(&desc, None);
    }
    gpu.submit()?;
    Ok(result)
}

fn compile_shader(source: &str, entry: &str) -> Result<Vec<u8>> {
    let exe = std::env::var_os("DXC").map_or_else(
        || {
            PathBuf::from(
                r"C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\dxc.exe",
            )
        },
        PathBuf::from,
    );
    let dir = std::env::temp_dir();
    let (hlsl, cso) = (dir.join("rt_cost.hlsl"), dir.join("rt_cost.cso"));
    std::fs::write(&hlsl, source)?;
    let out = std::process::Command::new(exe)
        .args(["-T", "cs_6_5", "-E", entry, "-Fo"])
        .arg(&cso)
        .arg(&hlsl)
        .output()
        .context("dxc.exe runs")?;
    anyhow::ensure!(
        out.status.success(),
        "dxc failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(std::fs::read(&cso)?)
}

const SHADER: &str = r#"
RaytracingAccelerationStructure scene : register(t0);
StructuredBuffer<float4> origins : register(t1);
StructuredBuffer<float4> directions : register(t2);
RWStructuredBuffer<float4> hits : register(u0);

[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    uint i = id.x;
    float4 o = origins[i];
    float4 d = directions[i];
    RayDesc ray;
    ray.Origin = o.xyz;
    ray.Direction = d.xyz;
    ray.TMin = 0.0;
    ray.TMax = o.w;
    RayQuery<RAY_FLAG_NONE> q;
    q.TraceRayInline(scene, RAY_FLAG_NONE, 0xff, ray);
    while (q.Proceed()) {}
    if (q.CommittedStatus() == COMMITTED_TRIANGLE_HIT) {
        hits[i] = float4(q.CommittedRayT(), 1.0, 0.0, 0.0);
    } else {
        hits[i] = float4(-1.0, 0.0, 0.0, 0.0);
    }
}
"#;

const NO_TRACE: &str = r#"
StructuredBuffer<float4> origins : register(t1);
StructuredBuffer<float4> directions : register(t2);
RWStructuredBuffer<float4> hits : register(u0);

[numthreads(64, 1, 1)]
void main(uint3 id : SV_DispatchThreadID) {
    hits[id.x] = origins[id.x] + directions[id.x];
}
"#;

struct RayTracer {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    no_trace_pso: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
    increment: u32,
}

impl RayTracer {
    fn new(gpu: &Gpu) -> Result<Self> {
        unsafe {
            let ranges = [
                D3D12_DESCRIPTOR_RANGE {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                    NumDescriptors: 1,
                    BaseShaderRegister: 0,
                    RegisterSpace: 0,
                    OffsetInDescriptorsFromTableStart: 0,
                },
                D3D12_DESCRIPTOR_RANGE {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                    NumDescriptors: 1,
                    BaseShaderRegister: 1,
                    RegisterSpace: 0,
                    OffsetInDescriptorsFromTableStart: 1,
                },
                D3D12_DESCRIPTOR_RANGE {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                    NumDescriptors: 1,
                    BaseShaderRegister: 2,
                    RegisterSpace: 0,
                    OffsetInDescriptorsFromTableStart: 2,
                },
                D3D12_DESCRIPTOR_RANGE {
                    RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
                    NumDescriptors: 1,
                    BaseShaderRegister: 0,
                    RegisterSpace: 0,
                    OffsetInDescriptorsFromTableStart: 3,
                },
            ];
            let parameter = D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: ranges.len() as u32,
                        pDescriptorRanges: ranges.as_ptr(),
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            };
            let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
                Version: D3D_ROOT_SIGNATURE_VERSION_1_0,
                Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
                    Desc_1_0: D3D12_ROOT_SIGNATURE_DESC {
                        NumParameters: 1,
                        pParameters: &parameter,
                        NumStaticSamplers: 0,
                        pStaticSamplers: std::ptr::null(),
                        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
                    },
                },
            };
            let mut blob: Option<ID3DBlob> = None;
            D3D12SerializeVersionedRootSignature(&desc, &mut blob, None)?;
            let blob = blob.context("root signature blob")?;
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            let root: ID3D12RootSignature = gpu.device.CreateRootSignature(0, bytes)?;
            let code = compile_shader(SHADER, "main")?;
            let pso: ID3D12PipelineState =
                gpu.device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE {
                            pShaderBytecode: code.as_ptr().cast(),
                            BytecodeLength: code.len(),
                        },
                        ..Default::default()
                    })?;
            let no_trace = compile_shader(NO_TRACE, "main")?;
            let no_trace_pso: ID3D12PipelineState =
                gpu.device
                    .CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                        pRootSignature: std::mem::transmute_copy(&root),
                        CS: D3D12_SHADER_BYTECODE {
                            pShaderBytecode: no_trace.as_ptr().cast(),
                            BytecodeLength: no_trace.len(),
                        },
                        ..Default::default()
                    })?;
            let heap: ID3D12DescriptorHeap =
                gpu.device
                    .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                        NumDescriptors: 4,
                        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                        NodeMask: 0,
                    })?;
            let increment = gpu
                .device
                .GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
            Ok(Self {
                root,
                pso,
                no_trace_pso,
                heap,
                increment,
            })
        }
    }

    fn cpu_handle(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        unsafe {
            let base = self.heap.GetCPUDescriptorHandleForHeapStart();
            let mut handle = base;
            handle.ptr += (self.increment * index) as usize;
            handle
        }
    }

    fn gpu_handle(&self) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        unsafe { self.heap.GetGPUDescriptorHandleForHeapStart() }
    }
}

fn make_tlas(gpu: &mut Gpu, blas_va: u64) -> Result<ID3D12Resource> {
    let mut instance = D3D12_RAYTRACING_INSTANCE_DESC {
        Transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        _bitfield1: 0,
        _bitfield2: 0,
        AccelerationStructure: blas_va,
    };
    instance._bitfield1 = 0xff00_0000;
    let instance_bytes = unsafe {
        std::slice::from_raw_parts(
            (&instance as *const D3D12_RAYTRACING_INSTANCE_DESC).cast::<u8>(),
            std::mem::size_of::<D3D12_RAYTRACING_INSTANCE_DESC>(),
        )
    };
    let instances = upload(&gpu.device, instance_bytes).context("upload TLAS instance")?;
    let inputs = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
        Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
        Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
        NumDescs: 1,
        DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
        Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 {
            InstanceDescs: unsafe { instances.GetGPUVirtualAddress() },
        },
    };
    let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
    unsafe {
        gpu.device5
            .GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info);
    }
    let result = build_as(gpu, &inputs, &info).context("build TLAS")?;
    drop(instances);
    Ok(result)
}

struct Trace {
    origin_buffer: ID3D12Resource,
    dir_buffer: ID3D12Resource,
    tlas: ID3D12Resource,
    rays: usize,
}

impl Trace {
    fn new(gpu: &mut Gpu, tracer: &RayTracer, blas_va: u64, rays: &[bvh::Ray]) -> Result<Self> {
        let mut origins = Vec::with_capacity(rays.len() * 4);
        let mut dirs = Vec::with_capacity(rays.len() * 4);
        for r in rays {
            origins.extend_from_slice(&[r.origin[0], r.origin[1], r.origin[2], r.extent]);
            dirs.extend_from_slice(&[r.direction[0], r.direction[1], r.direction[2], 0.0]);
        }
        let origin_buffer = upload(
            &gpu.device,
            unsafe {
                std::slice::from_raw_parts(origins.as_ptr().cast::<u8>(), origins.len() * 4)
            },
        )?;
        let dir_buffer = upload(
            &gpu.device,
            unsafe { std::slice::from_raw_parts(dirs.as_ptr().cast::<u8>(), dirs.len() * 4) },
        )?;
        let tlas = make_tlas(gpu, blas_va)?;
        unsafe {
            let buffer_srv = |elements: u32| D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_UNKNOWN,
                ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_SRV {
                        FirstElement: 0,
                        NumElements: elements,
                        StructureByteStride: 16,
                        Flags: D3D12_BUFFER_SRV_FLAG_NONE,
                    },
                },
            };
            gpu.device.CreateShaderResourceView(
                &origin_buffer,
                Some(&buffer_srv(rays.len() as u32)),
                tracer.cpu_handle(1),
            );
            gpu.device.CreateShaderResourceView(
                &dir_buffer,
                Some(&buffer_srv(rays.len() as u32)),
                tracer.cpu_handle(2),
            );
        }
        Ok(Self {
            origin_buffer,
            dir_buffer,
            tlas,
            rays: rays.len(),
        })
    }

    /// One command list with `reps` dispatches. With `timed`, a timestamp
    /// query brackets each dispatch and the durations (ms) are returned.
    fn run(
        &self,
        gpu: &mut Gpu,
        tracer: &RayTracer,
        pso: &ID3D12PipelineState,
        reps: usize,
        timed: bool,
    ) -> Result<(Vec<[f32; 4]>, Vec<f64>)> {
        let output = make_buffer(
            &gpu.device,
            (self.rays * 16) as u64,
            D3D12_HEAP_TYPE_DEFAULT,
            D3D12_RESOURCE_STATE_COMMON,
            true,
        )?;
        let readback = make_buffer(
            &gpu.device,
            (self.rays * 16) as u64,
            D3D12_HEAP_TYPE_READBACK,
            D3D12_RESOURCE_STATE_COPY_DEST,
            false,
        )?;
        let (query_heap, resolve, timestamps) = if timed {
            let desc = D3D12_QUERY_HEAP_DESC {
                Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
                Count: (2 * reps) as u32,
                NodeMask: 0,
            };
            let mut heap: Option<ID3D12QueryHeap> = None;
            unsafe { gpu.device.CreateQueryHeap(&desc, &mut heap) }?;
            let heap = heap.context("CreateQueryHeap returned no heap")?;
            let buffer = make_buffer(
                &gpu.device,
                (16 * reps) as u64,
                D3D12_HEAP_TYPE_READBACK,
                D3D12_RESOURCE_STATE_COPY_DEST,
                false,
            )?;
            (Some(heap), Some(buffer), Some(Vec::with_capacity(reps)))
        } else {
            (None, None, None)
        };
        unsafe {
            let tlas_srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: DXGI_FORMAT_UNKNOWN,
                ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                    RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV {
                        Location: self.tlas.GetGPUVirtualAddress(),
                    },
                },
            };
            gpu.device
                .CreateShaderResourceView(None, Some(&tlas_srv), tracer.cpu_handle(0));
            let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_UNKNOWN,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: self.rays as u32,
                        StructureByteStride: 16,
                        CounterOffsetInBytes: 0,
                        Flags: D3D12_BUFFER_UAV_FLAG_NONE,
                    },
                },
            };
            gpu.device
                .CreateUnorderedAccessView(&output, None, Some(&uav), tracer.cpu_handle(3));

            gpu.begin()?;
            let uav_barrier = |resource: &ID3D12Resource| D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                        pResource: std::mem::ManuallyDrop::new(Some(resource.clone())),
                    }),
                },
            };
            let to_uav = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::ManuallyDrop::new(Some(output.clone())),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_COMMON,
                        StateAfter: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    }),
                },
            };
            gpu.list
                .ResourceBarrier(&[uav_barrier(&self.tlas), to_uav]);
            gpu.list.SetDescriptorHeaps(&[Some(tracer.heap.clone())]);
            gpu.list.SetComputeRootSignature(&tracer.root);
            gpu.list
                .SetComputeRootDescriptorTable(0, tracer.gpu_handle());
            gpu.list.SetPipelineState(pso);
            let groups = (self.rays as u32).div_ceil(64);
            for rep in 0..reps {
                if let (Some(heap), Some(_)) = (&query_heap, &resolve) {
                    gpu.list
                        .EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, (2 * rep) as u32);
                }
                gpu.list.Dispatch(groups, 1, 1);
                if let (Some(heap), Some(_)) = (&query_heap, &resolve) {
                    gpu.list
                        .EndQuery(heap, D3D12_QUERY_TYPE_TIMESTAMP, (2 * rep + 1) as u32);
                }
            }
            if let (Some(heap), Some(buffer)) = (&query_heap, &resolve) {
                gpu.list.ResolveQueryData(
                    heap,
                    D3D12_QUERY_TYPE_TIMESTAMP,
                    0,
                    (2 * reps) as u32,
                    buffer,
                    0,
                );
            }
            let to_copy = D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        pResource: std::mem::ManuallyDrop::new(Some(output.clone())),
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                        StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                    }),
                },
            };
            gpu.list.ResourceBarrier(&[to_copy]);
            gpu.list.CopyResource(&readback, &output);
        }
        gpu.submit()?;

        let mut data = std::ptr::null_mut();
        let hits = unsafe {
            readback.Map(0, None, Some(&mut data)).context("map readback")?;
            let values = std::slice::from_raw_parts(data.cast::<[f32; 4]>(), self.rays);
            let out = values.to_vec();
            readback.Unmap(0, None);
            out
        };
        let mut durations = timestamps.unwrap_or_default();
        if let Some(buffer) = resolve {
            let freq = unsafe { gpu.queue.GetTimestampFrequency() }? as f64;
            let mut p = std::ptr::null_mut();
            unsafe {
                buffer.Map(0, None, Some(&mut p)).context("map timestamps")?;
                let ticks = std::slice::from_raw_parts(p.cast::<u64>(), 2 * reps);
                for rep in 0..reps {
                    let delta = ticks[2 * rep + 1].wrapping_sub(ticks[2 * rep]);
                    durations.push(delta as f64 / freq * 1000.0);
                }
                buffer.Unmap(0, None);
            }
        }
        Ok((hits, durations))
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

// ---- the work item file the emulated shader reads ------------------------

fn write_work(
    path: &Path,
    tree: &Tree,
    rays: &[bvh::Ray],
    sample_step: usize,
    work: &[WorkItem],
) -> Result<()> {
    let mut out = io::BufWriter::new(File::create(path)?);
    out.write_all(b"RTCW")?;
    out.write_all(&1u32.to_le_bytes())?;
    out.write_all(&(tree.slots.len() as u32).to_le_bytes())?;
    out.write_all(&(work.len() as u32).to_le_bytes())?;
    out.write_all(&(rays.len().div_ceil(sample_step) as u32).to_le_bytes())?;
    out.write_all(&0u32.to_le_bytes())?;
    for slot in &tree.slots {
        for &w in slot {
            out.write_all(&w.to_le_bytes())?;
        }
    }
    for item in work {
        let r = &item.ray;
        for x in [r.origin[0], r.origin[1], r.origin[2], r.extent] {
            out.write_all(&x.to_bits().to_le_bytes())?;
        }
        for x in [r.direction[0], r.direction[1], r.direction[2], 0.0] {
            out.write_all(&x.to_bits().to_le_bytes())?;
        }
        for x in [r.inverse[0], r.inverse[1], r.inverse[2], 0.0] {
            out.write_all(&x.to_bits().to_le_bytes())?;
        }
        out.write_all(&item.idx.to_le_bytes())?;
        out.write_all(&item.kind.to_le_bytes())?;
        out.write_all(&0u32.to_le_bytes())?;
        out.write_all(&0u32.to_le_bytes())?;
    }
    out.flush()?;
    Ok(())
}

fn default_work_path() -> PathBuf {
    std::env::var_os("RT_COST_WORK").map_or_else(
        || std::env::temp_dir().join("rt_cost_work.bin"),
        PathBuf::from,
    )
}

fn main() -> Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let default_dir = || r"C:\Users\Nix\Desktop\VIctory-research\dumps\2026-12-02".to_string();
    let (dir, rest) = match raw.first() {
        Some(s) if s.starts_with("0x") => (PathBuf::from(default_dir()), &raw[..]),
        Some(s) => (PathBuf::from(s.as_str()), &raw[1..]),
        None => (PathBuf::from(default_dir()), &raw[..]),
    };
    let address = rest
        .first()
        .map(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16))
        .transpose()?
        .unwrap_or(0xc89000100);
    let ray_count = rest
        .get(1)
        .map(|s| s.parse::<usize>())
        .transpose()?
        .unwrap_or(DEFAULT_RAYS)
        .max(1);

    let dump = Dump::open(&dir).with_context(|| format!("open dump {}", dir.display()))?;
    let header_bytes = dump
        .read_title(address, 64)
        .with_context(|| format!("header {address:#x}"))?;
    let header =
        Header::parse(&header_bytes).with_context(|| format!("{address:#x} is not a v6 header"))?;
    let element_bytes = dump.read_title(
        address + u64::from(header.element_offset),
        header.elements as usize * 64,
    )?;
    let tris = triangles_of_element_bytes(&element_bytes, header.elements);
    anyhow::ensure!(!tris.is_empty(), "{address:#x} has no usable triangles");
    println!(
        "structure {address:#x}: marks={:#06x} nodes={} elements={} triangles={}",
        header.marks,
        header.nodes,
        header.elements,
        tris.len()
    );

    let mut vertices = Vec::with_capacity(tris.len() * 9);
    for t in &tris {
        for p in t.p {
            vertices.extend_from_slice(&p);
        }
    }
    let vertex_bytes = unsafe {
        std::slice::from_raw_parts(
            vertices.as_ptr().cast::<u8>(),
            vertices.len() * std::mem::size_of::<f32>(),
        )
    };

    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
        let mut adapter: Option<IDXGIAdapter1> = None;
        let mut adapter_name = String::new();
        let mut i = 0;
        loop {
            let Ok(a) = factory.EnumAdapters1(i) else {
                break;
            };
            let desc = a.GetDesc1()?;
            let name = String::from_utf16_lossy(&desc.Description)
                .trim_end_matches('\0')
                .to_string();
            let software = desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
            println!(
                "adapter {i}: {name} vendor={:#06x} device={:#06x} video={:.2} GiB",
                desc.VendorId,
                desc.DeviceId,
                desc.DedicatedVideoMemory as f64 / (1u64 << 30) as f64,
            );
            if adapter.is_none() && !software {
                adapter = Some(a);
                adapter_name = name;
            }
            i += 1;
        }
        let adapter = adapter.context("no hardware DXGI adapter")?;
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device)?;
        let device = device.context("D3D12CreateDevice returned no device")?;
        let device5: ID3D12Device5 = device.cast()?;

        let mut options5 = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS5,
            (&mut options5 as *mut D3D12_FEATURE_DATA_D3D12_OPTIONS5).cast(),
            std::mem::size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS5>() as u32,
        )?;
        if options5.RaytracingTier == D3D12_RAYTRACING_TIER_NOT_SUPPORTED {
            println!("no DXR on {adapter_name}; stopping without faking it");
            return Ok(());
        }
        println!("device: {adapter_name} RaytracingTier={}", options5.RaytracingTier.0);

        let mut gpu = Gpu::new(device, device5)?;
        let tracer = RayTracer::new(&gpu)?;
        let vertex_buffer = upload(&gpu.device, vertex_bytes)?;
        let geometry = D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    Transform3x4: 0,
                    IndexFormat: DXGI_FORMAT_UNKNOWN,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    IndexCount: 0,
                    VertexCount: (tris.len() * 3) as u32,
                    IndexBuffer: 0,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: vertex_buffer.GetGPUVirtualAddress(),
                        StrideInBytes: 12,
                    },
                },
            },
        };
        let inputs = build_inputs(
            &geometry,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
        );
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        gpu.device5
            .GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info);
        let blas = build_as(&mut gpu, &inputs, &info)?;
        println!(
            "BLAS: {} triangles, result={} B scratch={} B",
            tris.len(),
            info.ResultDataMaxSizeInBytes,
            info.ScratchDataSizeInBytes
        );

        let rays = make_rays(&tris, ray_count);
        println!("rays: {ray_count} (bounded at 8x the structure size)");
        let trace = Trace::new(&mut gpu, &tracer, blas.GetGPUVirtualAddress(), &rays)?;

        let warm_start = Instant::now();
        let _ = trace.run(&mut gpu, &tracer, &tracer.pso, WARMUP, false)?;
        let _ = trace.run(&mut gpu, &tracer, &tracer.no_trace_pso, WARMUP, false)?;
        println!(
            "warm-up: {WARMUP} dispatch each in {:.1} ms wall",
            warm_start.elapsed().as_secs_f64() * 1000.0
        );

        let (hits, durations) = trace.run(&mut gpu, &tracer, &tracer.pso, REPS, true)?;
        let median_ms = median(durations.clone());
        println!(
            "hardware RayQuery: {REPS} dispatches, median {:.4} ms, min {:.4}, max {:.4} \
             ({:.3} ns/ray)",
            median_ms,
            durations.iter().copied().fold(f64::INFINITY, f64::min),
            durations.iter().copied().fold(0.0, f64::max),
            median_ms * 1e6 / ray_count as f64
        );
        println!(
            "  per dispatch ms: {}",
            durations
                .iter()
                .map(|x| format!("{x:.4}"))
                .collect::<Vec<_>>()
                .join(" ")
        );

        // The same million threads with the RayQuery removed: reads the same
        // 64 MiB of rays and writes the same 16 MiB, so the difference is
        // the traversal itself.
        let (_, control) = trace.run(&mut gpu, &tracer, &tracer.no_trace_pso, REPS, true)?;
        let control_ms = median(control.clone());
        println!(
            "control (same threads and memory, no RayQuery): median {:.4} ms \
             ({:.3} ns/ray); traversal marginal {:.4} ms ({:.3} ns/ray)",
            control_ms,
            control_ms * 1e6 / ray_count as f64,
            (median_ms - control_ms).max(0.0),
            (median_ms - control_ms).max(0.0) * 1e6 / ray_count as f64
        );

        // ---- the console-format tree, the CPU reference, the work items ----
        let tree = build_tree(&tris);
        let box_slots = tree.slots.len() - tris.len();
        println!(
            "emulated tree: {} 64-byte slots ({} triangle nodes, {} box32 nodes, four-wide)",
            tree.slots.len(),
            tris.len(),
            box_slots / 2
        );
        let emu_rays = std::env::var("RT_COST_EMU_RAYS")
            .ok()
            .and_then(|x| x.parse().ok())
            .unwrap_or(EMU_RAYS)
            .max(1);
        let sample_step = (ray_count / emu_rays).max(1);
        let mut work = Vec::new();
        let mut tests_total = 0usize;
        let mut tests = Vec::with_capacity(ray_count);
        let mut mismatches = 0usize;
        let mut both_miss = 0usize;
        let mut hit_count = 0usize;
        let mut worst = 0.0f32;
        let mut shown = 0usize;
        let (mut gpu_miss_cpu_hit, mut gpu_hit_cpu_miss, mut both_hit_far) = (0usize, 0usize, 0usize);
        let cpu_start = Instant::now();
        for (i, ray) in rays.iter().enumerate() {
            let sampling = i % sample_step == 0;
            let (cpu, n) = traverse(&tree.slots, tree.root, ray, sampling.then_some(&mut work));
            tests_total += n;
            tests.push(n);
            let gpu_hit = hits[i][1] != 0.0;
            match (gpu_hit, cpu) {
                (false, None) => both_miss += 1,
                (true, Some(t)) => {
                    hit_count += 1;
                    let err = (hits[i][0] - t).abs() / t.abs().max(1.0);
                    worst = worst.max(err);
                    if err > 1e-3 {
                        mismatches += 1;
                        if shown < 5 {
                            println!(
                                "  mismatch i={i}: gpu_t={:.6} cpu_t={:.6} rel={err:.3e}",
                                hits[i][0], t
                            );
                            shown += 1;
                        }
                    }
                }
                (true, None) => {
                    gpu_hit_cpu_miss += 1;
                    mismatches += 1;
                }
                (false, Some(_)) => {
                    gpu_miss_cpu_hit += 1;
                    mismatches += 1;
                }
                _ => unreachable!(),
            }
        }
        if mismatches > 0 {
            // Recount the hit/hit disagreements by size.
            for (i, ray) in rays.iter().enumerate() {
                let cpu = traverse(&tree.slots, tree.root, ray, None).0;
                if hits[i][1] != 0.0
                    && let Some(t) = cpu
                {
                    let err = (hits[i][0] - t).abs() / t.abs().max(1.0);
                    if err > 1e-3 {
                        both_hit_far += 1;
                    }
                }
            }
            println!(
                "  mismatch kinds: {gpu_miss_cpu_hit} hardware miss / software hit, \
                 {gpu_hit_cpu_miss} hardware hit / software miss, \
                 {both_hit_far} both hit at a different t"
            );
        }
        tests.sort_unstable();
        println!(
            "CPU traversal (same triangles, console-format tree): {:.1} s; \
             {tests_total} node tests, {:.2} per ray, median {}, p95 {}, max {}",
            cpu_start.elapsed().as_secs_f64(),
            tests_total as f64 / ray_count as f64,
            tests[ray_count / 2],
            tests[(ray_count * 95) / 100],
            tests[ray_count - 1]
        );
        println!(
            "hits: {hit_count} hit, {both_miss} both miss, {mismatches} mismatches, \
             worst relative t error {:e}",
            worst
        );

        let sampled_rays = rays.len().div_ceil(sample_step);
        let box_tests = work
            .iter()
            .filter(|w| w.kind == 4 || w.kind == 5)
            .count();
        println!(
            "work items: {} node tests from {sampled_rays} sampled rays ({:.3} box + {:.3} \
             triangle per ray)",
            work.len(),
            box_tests as f64 / sampled_rays as f64,
            (work.len() - box_tests) as f64 / sampled_rays as f64,
        );
        let path = default_work_path();
        write_work(&path, &tree, &rays, sample_step, &work)?;
        println!("  -> {}", path.display());

        // A brute-force check of the tree itself on a small sample.
        let check = rays.len().min(200);
        let mut tree_bad = 0usize;
        for ray in rays.iter().take(check) {
            let a = traverse(&tree.slots, tree.root, ray, None).0;
            let b = brute(&tris, ray);
            if a != b {
                tree_bad += 1;
            }
        }
        println!("tree vs brute force: {check} rays, {tree_bad} differ");
        drop((blas, vertex_buffer, trace));
    }
    Ok(())
}
