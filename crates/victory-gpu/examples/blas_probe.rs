//! M1 of the RT programme: build one static bottom-level acceleration
//! structure per structure from the M0 dump, on plain retail DXR.
//!
//! ```text
//! cargo run --release -p victory-gpu --example blas_probe
//! cargo run --release -p victory-gpu --example blas_probe -- <dump-dir> [0xADDR ...]
//! ```
//!
//! For each structure the tool extracts the triangles the M0 scanner proved
//! (`crates/victory-shader/examples/arena_scan.rs`), uploads them as a
//! triangle list, asks the device for the prebuild sizes, builds a BLAS with
//! `PREFER_FAST_TRACE`, and times the submit plus fence. A second build with
//! `ALLOW_COMPACTION` emits the compacted size. Finally it traces 1,000 rays
//! per structure with an inline `RayQuery` compute shader and compares
//! hit/miss and closest `t` against `victory_shader::bvh` over the same
//! triangles.
//!
//! No game process, no experimental features, no preview headers: this is
//! `D3D12CreateDevice` + `ID3D12Device5` + `ID3D12GraphicsCommandList4`.

use std::collections::HashMap;
use std::fs::File;
use std::io;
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
const DXR_RAYS: usize = 1_000;
const BUILD_REPEATS: usize = 5;

// ---- the dump, as arena_scan.rs reads it --------------------------------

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

    fn label(&self) -> String {
        let kind = match self.marks {
            m if m & 0x8100 == 0x8100 => "packed(0x8100)",
            m if m & 0x0002 != 0 => "offline/rehydrated(0x8002)",
            m if m & 0x0004 != 0 => "compacted(0x8004)",
            m if m & 0x8000 == 0 => "top level",
            _ => "other",
        };
        format!(
            "{} marks={:#06x} nodes={} size={} KiB elements={} box+{:#x} elem+{:#x} root={:#x}",
            kind,
            self.marks,
            self.nodes,
            self.size >> 10,
            self.elements,
            self.box_offset,
            self.element_offset,
            self.root
        )
    }
}

#[derive(Clone)]
struct Triangle {
    p: [[f32; 3]; 3],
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
/// of a random non-degenerate triangle, extent 8x the bounds.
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
    // Committed resources are 64 KiB aligned, so the 256-byte alignment the
    // acceleration-structure buffers need comes for free.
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

fn read_u64(device: &ID3D12Device, resource: &ID3D12Resource) -> Result<u64> {
    let _ = device;
    let mut data = std::ptr::null_mut();
    unsafe {
        resource.Map(0, None, Some(&mut data))?;
        let value = std::ptr::read_unaligned(data.cast::<u64>());
        resource.Unmap(0, None);
        Ok(value)
    }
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
            let list: ID3D12GraphicsCommandList4 = device.CreateCommandList(
                0,
                D3D12_COMMAND_LIST_TYPE_DIRECT,
                &allocator,
                None,
            )?;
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

/// Builds a BLAS once, without timing, so the driver's first-build cost does
/// not land in the measurement.
fn build_blas(
    gpu: &mut Gpu,
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    info: &D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
) -> Result<(ID3D12Resource, ID3D12Resource)> {
    let result = make_buffer(
        &gpu.device,
        info.ResultDataMaxSizeInBytes,
        D3D12_HEAP_TYPE_DEFAULT,
        // DXR 1.x: a buffer used as an acceleration structure is created in this
        // state and never transitioned (transitioning into it is invalid).
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        true,
    )?;
    let scratch = make_buffer(
        &gpu.device,
        info.ScratchDataSizeInBytes,
        D3D12_HEAP_TYPE_DEFAULT,
        // Scratch is UAV memory for the build.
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
    gpu.submit().context("BLAS submit")?;
    Ok((result, scratch))
}

/// Runs the same build `BUILD_REPEATS` times and returns the measured
/// submit-plus-fence milliseconds.
fn timed_builds(
    gpu: &mut Gpu,
    inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS,
    result: &ID3D12Resource,
    scratch: &ID3D12Resource,
) -> Result<Vec<f64>> {
    let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
        DestAccelerationStructureData: unsafe { result.GetGPUVirtualAddress() },
        Inputs: *inputs,
        SourceAccelerationStructureData: 0,
        ScratchAccelerationStructureData: unsafe { scratch.GetGPUVirtualAddress() },
    };
    let mut times = Vec::with_capacity(BUILD_REPEATS);
    for _ in 0..BUILD_REPEATS {
        let start = Instant::now();
        gpu.begin()?;
        unsafe {
            gpu.list.BuildRaytracingAccelerationStructure(&desc, None);
        }
        // submit() records the close and waits on the fence.
        unsafe {
            gpu.list.Close()?;
            gpu.queue.ExecuteCommandLists(&[Some(gpu.list.cast()?)]);
        }
        gpu.wait()?;
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(times)
}

fn compacted_size(
    gpu: &mut Gpu,
    result: &ID3D12Resource,
    upload: &ID3D12Resource,
    upload_va: u64,
) -> Result<u64> {
    let postbuild = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_DESC {
        DestBuffer: upload_va,
        InfoType: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
    };
    gpu.begin()?;
    unsafe {
        let uav = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                UAV: std::mem::ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER {
                    pResource: std::mem::ManuallyDrop::new(Some(result.clone())),
                }),
            },
        };
        gpu.list.ResourceBarrier(&[uav]);
        gpu.list.EmitRaytracingAccelerationStructurePostbuildInfo(
            &postbuild,
            &[result.GetGPUVirtualAddress()],
        );
    }
    gpu.submit()?;
    read_u64(&gpu.device, upload)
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
    let (hlsl, cso) = (dir.join("blas_probe.hlsl"), dir.join("blas_probe.cso"));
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

struct RayTracer {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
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

fn make_tlas(
    gpu: &mut Gpu,
    blas_va: u64,
) -> Result<(
    ID3D12Resource,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO,
)> {
    // One instance, identity transform, 24-bit InstanceID 0, mask 0xff.
    let mut instance = D3D12_RAYTRACING_INSTANCE_DESC {
        Transform: [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        _bitfield1: 0,
        _bitfield2: 0,
        AccelerationStructure: blas_va,
    };
    instance._bitfield1 = 0xff00_0000; // InstanceMask 0xff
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
    println!(
        "  TLAS prebuild: result={} B scratch={} B update_scratch={} B",
        info.ResultDataMaxSizeInBytes, info.ScratchDataSizeInBytes, info.UpdateScratchDataSizeInBytes
    );
    let (result, _scratch) = build_blas(gpu, &inputs, &info).context("build TLAS")?;
    // `instances` may drop now: the build above waited on its fence.
    drop(instances);
    Ok((result, info))
}

#[allow(clippy::too_many_arguments)]
fn trace_on_gpu(
    gpu: &mut Gpu,
    tracer: &RayTracer,
    blas: &ID3D12Resource,
    tlas: &ID3D12Resource,
    rays: &[bvh::Ray],
) -> Result<Vec<[f32; 4]>> {
    let mut origins = Vec::with_capacity(rays.len() * 4);
    let mut dirs = Vec::with_capacity(rays.len() * 4);
    for r in rays {
        origins.extend_from_slice(&[r.origin[0], r.origin[1], r.origin[2], r.extent]);
        dirs.extend_from_slice(&[r.direction[0], r.direction[1], r.direction[2], 0.0]);
    }
    let origins_bytes = unsafe {
        std::slice::from_raw_parts(origins.as_ptr().cast::<u8>(), origins.len() * 4)
    };
    let dirs_bytes =
        unsafe { std::slice::from_raw_parts(dirs.as_ptr().cast::<u8>(), dirs.len() * 4) };
    let origin_buffer = upload(&gpu.device, origins_bytes)?;
    let dir_buffer = upload(&gpu.device, dirs_bytes)?;
    let output = make_buffer(
        &gpu.device,
        (rays.len() * 16) as u64,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_COMMON,
        true,
    )?;
    let readback = make_buffer(
        &gpu.device,
        (rays.len() * 16) as u64,
        D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_STATE_COPY_DEST,
        false,
    )?;

    unsafe {
        // TLAS SRV.
        let tlas_srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_UNKNOWN,
            ViewDimension: D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                RaytracingAccelerationStructure: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_SRV {
                    Location: tlas.GetGPUVirtualAddress(),
                },
            },
        };
        gpu.device
            .CreateShaderResourceView(None, Some(&tlas_srv), tracer.cpu_handle(0));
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
        let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_UNKNOWN,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_UAV {
                    FirstElement: 0,
                    NumElements: rays.len() as u32,
                    StructureByteStride: 16,
                    CounterOffsetInBytes: 0,
                    Flags: D3D12_BUFFER_UAV_FLAG_NONE,
                },
            },
        };
        gpu.device
            .CreateUnorderedAccessView(&output, None, Some(&uav), tracer.cpu_handle(3));

        gpu.begin()?;
        // DXR 1.x synchronizes acceleration-structure use with UAV barriers:
        // the AS buffers were created in the AS state and never transitioned.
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
            .ResourceBarrier(&[uav_barrier(blas), uav_barrier(tlas), to_uav]);

        gpu.list.SetDescriptorHeaps(&[Some(tracer.heap.clone())]);
        gpu.list.SetComputeRootSignature(&tracer.root);
        gpu.list
            .SetComputeRootDescriptorTable(0, tracer.gpu_handle());
        gpu.list.SetPipelineState(&tracer.pso);
        gpu.list
            .Dispatch((rays.len() as u32).div_ceil(64), 1, 1);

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
    gpu.submit().context("dispatch ray-query submit")?;

    let mut data = std::ptr::null_mut();
    unsafe {
        readback.Map(0, None, Some(&mut data)).context("map readback")?;
        let values = std::slice::from_raw_parts(data.cast::<[f32; 4]>(), rays.len());
        let out = values.to_vec();
        readback.Unmap(0, None);
        Ok(out)
    }
}

fn scan_headers(dump: &Dump) -> io::Result<Vec<(u64, Header)>> {
    let mut out = Vec::new();
    for (a, &len) in dump.arena_len.iter().enumerate() {
        let bytes = dump.read_at(a, 0, len as usize)?;
        let mut off = 0usize;
        while off + 64 <= bytes.len() {
            if let Some(address) = dump.title_of(a, off as u64) {
                if let Some(h) = Header::parse(&bytes[off..off + 64]) {
                    out.push((address, h));
                }
            }
            off += 64;
        }
    }
    Ok(out)
}

fn triangles_of_dump(dump: &Dump, address: u64) -> Result<(Header, Vec<Triangle>)> {
    let header_bytes = dump
        .read_title(address, 64)
        .with_context(|| format!("header {address:#x}"))?;
    let header = Header::parse(&header_bytes)
        .with_context(|| format!("{address:#x} is not a version-6 header"))?;
    let element_bytes = dump.read_title(
        address + u64::from(header.element_offset),
        header.elements as usize * 64,
    )?;
    Ok((
        header,
        triangles_of_element_bytes(&element_bytes, header.elements),
    ))
}

/// Every static (non-packed) bottom-level structure in the dump: total
/// triangles, prebuild result bytes, one scratch allocation, and the actual
/// compacted size after a build. This is the whole-world memory answer.
fn stats(gpu: &mut Gpu, dump: &Dump) -> Result<()> {
    let headers = scan_headers(dump)?;
    let post = make_buffer(
        &gpu.device,
        8,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
        false,
    )?;
    let post_va = unsafe { post.GetGPUVirtualAddress() };

    let mut bottom = 0usize;
    let mut built = 0usize;
    let mut empty = 0usize;
    let mut tris_total = 0u64;
    let mut result_total = 0u64;
    let mut compact_total = 0u64;
    let mut scratch_max = 0u64;
    let mut build_times = Vec::new();
    let mut largest: Vec<(u64, u64)> = Vec::new(); // (result bytes, triangles)
    let start = Instant::now();

    for (address, header) in &headers {
        if header.marks & 0x8000 == 0 || header.marks & 0x8100 == 0x8100 {
            continue; // top level or still packed
        }
        bottom += 1;
        let Ok((_header, tris)) = triangles_of_dump(dump, *address) else {
            continue;
        };
        if tris.is_empty() {
            empty += 1;
            continue;
        }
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
                        StartAddress: unsafe { vertex_buffer.GetGPUVirtualAddress() },
                        StrideInBytes: 12,
                    },
                },
            },
        };
        let inputs = build_inputs(
            &geometry,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE
                | D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION,
        );
        let mut info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        unsafe {
            gpu.device5
                .GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut info);
        }
        let t0 = Instant::now();
        let (result, _scratch) = build_blas(gpu, &inputs, &info)?;
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        let compacted = compacted_size(gpu, &result, &post, post_va)?;

        build_times.push(ms);
        tris_total += tris.len() as u64;
        let result_bytes = info.ResultDataMaxSizeInBytes.max(256).next_multiple_of(256);
        result_total += result_bytes;
        scratch_max = scratch_max.max(
            info.ScratchDataSizeInBytes
                .max(256)
                .next_multiple_of(256),
        );
        compact_total += compacted.max(256).next_multiple_of(256);
        largest.push((result_bytes, tris.len() as u64));
        built += 1;
        if built % 200 == 0 {
            println!("  ... {built} built ({:.1} s)", start.elapsed().as_secs_f64());
        }
        drop((result, vertex_buffer));
    }

    build_times.sort_by(f64::total_cmp);
    let median = build_times
        .get(build_times.len() / 2)
        .copied()
        .unwrap_or(0.0);
    let total_ms: f64 = build_times.iter().sum();
    largest.sort_unstable();
    println!();
    println!(
        "== static BLAS totals ({} headers; {} bottom-level; {} built, {} empty) ==",
        headers.len(),
        bottom,
        built,
        empty
    );
    println!(
        "triangles: {tris_total} ({:.2} MiB of 3x f32 vertex data)",
        tris_total as f64 * 36.0 / (1u64 << 20) as f64
    );
    println!(
        "prebuild result bytes: {} ({:.2} MiB)",
        result_total,
        result_total as f64 / (1u64 << 20) as f64
    );
    println!(
        "compacted result bytes: {} ({:.2} MiB), {:.1}% of prebuild",
        compact_total,
        compact_total as f64 / (1u64 << 20) as f64,
        compact_total as f64 * 100.0 / result_total.max(1) as f64
    );
    println!(
        "largest single scratch allocation: {} ({:.2} MiB)",
        scratch_max,
        scratch_max as f64 / (1u64 << 20) as f64
    );
    println!(
        "one build per structure: {:.1} ms total, {:.3} ms median, {:.3} ms max; \
         wall {:.1} s",
        total_ms,
        median,
        build_times.last().copied().unwrap_or(0.0),
        start.elapsed().as_secs_f64()
    );
    let bytes_per_tri = compact_total as f64 / tris_total.max(1) as f64;
    println!("compacted bytes per triangle: {bytes_per_tri:.2}");
    if let Some((bytes, tri)) = largest.last() {
        println!("largest prebuild: {bytes} B for {tri} triangles");
    }
    Ok(())
}

fn main() -> Result<()> {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let stats_mode = raw.iter().any(|a| a == "--stats");
    let positional: Vec<&String> = raw.iter().filter(|a| !a.starts_with("--")).collect();
    let default_dir = || r"C:\Users\Nix\Desktop\VIctory-research\dumps\2026-12-02".to_string();
    let (dir, first_address) = match positional.first() {
        Some(s) if s.starts_with("0x") => (PathBuf::from(default_dir()), 0),
        Some(s) => (PathBuf::from(s.as_str()), 1),
        None => (PathBuf::from(default_dir()), 0),
    };
    let structures: Vec<u64> = if positional.len() <= first_address {
        vec![0xc89000100, 0xcc7b80100]
    } else {
        positional[first_address..]
            .iter()
            .map(|x| u64::from_str_radix(x.trim_start_matches("0x"), 16).unwrap())
            .collect()
    };

    let dump = Dump::open(&dir).with_context(|| format!("open dump {}", dir.display()))?;
    println!("dump {}: {} mapped pages", dir.display(), dump.pages.len());

    unsafe {
        // ---- adapter and device ---------------------------------------
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
        let mut adapter: Option<IDXGIAdapter1> = None;
        let mut adapter_name = String::new();
        let mut vendor = 0u32;
        let mut device_id = 0u32;
        let mut dedicated = 0usize;
        let mut shared = 0usize;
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
                "adapter {i}: {name}{} vendor={:#06x} device={:#06x} video={:.2} GiB shared={:.2} GiB",
                if software { " (software)" } else { "" },
                desc.VendorId,
                desc.DeviceId,
                desc.DedicatedVideoMemory as f64 / (1u64 << 30) as f64,
                desc.SharedSystemMemory as f64 / (1u64 << 30) as f64,
            );
            if adapter.is_none() && !software {
                adapter = Some(a);
                adapter_name = name;
                vendor = desc.VendorId;
                device_id = desc.DeviceId;
                dedicated = desc.DedicatedVideoMemory;
                shared = desc.SharedSystemMemory;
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
        let tier = match options5.RaytracingTier {
            D3D12_RAYTRACING_TIER_NOT_SUPPORTED => "NOT_SUPPORTED",
            D3D12_RAYTRACING_TIER_1_0 => "1.0",
            D3D12_RAYTRACING_TIER_1_1 => "1.1",
            D3D12_RAYTRACING_TIER(12) => "1.2",
            _ => "unknown",
        };
        println!();
        println!(
            "device: {adapter_name} vendor={vendor:#06x} device={device_id:#06x} \
             video={:.2} GiB shared={:.2} GiB",
            dedicated as f64 / (1u64 << 30) as f64,
            shared as f64 / (1u64 << 30) as f64
        );
        println!(
            "D3D12_FEATURE_D3D12_OPTIONS5: RaytracingTier={tier} ({})",
            options5.RaytracingTier.0
        );
        if options5.RaytracingTier == D3D12_RAYTRACING_TIER_NOT_SUPPORTED {
            println!("no DXR on this device; stopping without faking it");
            return Ok(());
        }

        let mut gpu = Gpu::new(device, device5)?;
        if stats_mode {
            return stats(&mut gpu, &dump);
        }
        let tracer = RayTracer::new(&gpu)?;

        // ---- per structure --------------------------------------------
        println!();
        for &address in &structures {
            let header_bytes = dump
                .read_title(address, 64)
                .with_context(|| format!("header {address:#x}"))?;
            let header = Header::parse(&header_bytes)
                .with_context(|| format!("{address:#x} is not a version-6 header"))?;
            println!("structure {address:#x}: {}", header.label());
            let element_bytes = dump.read_title(
                address + u64::from(header.element_offset),
                header.elements as usize * 64,
            )?;
            let tris = triangles_of_element_bytes(&element_bytes, header.elements);
            anyhow::ensure!(!tris.is_empty(), "{address:#x} has no usable triangles");

            let mut vertices = Vec::with_capacity(tris.len() * 9);
            for t in &tris {
                for p in t.p {
                    vertices.extend_from_slice(&p);
                }
            }
            let vertex_bytes = std::slice::from_raw_parts(
                vertices.as_ptr().cast::<u8>(),
                vertices.len() * std::mem::size_of::<f32>(),
            );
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

            let fast_inputs = build_inputs(
                &geometry,
                D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            );
            let mut fast_info = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
            gpu.device5
                .GetRaytracingAccelerationStructurePrebuildInfo(&fast_inputs, &mut fast_info);

            let compact_inputs = build_inputs(
                &geometry,
                D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE
                    | D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION,
            );
            let mut compact_info =
                D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
            gpu.device5
                .GetRaytracingAccelerationStructurePrebuildInfo(&compact_inputs, &mut compact_info);

            // Warm-up, then the measured builds, then the compacted-size run.
            let (result, scratch) = build_blas(&mut gpu, &fast_inputs, &fast_info)?;
            let times = timed_builds(&mut gpu, &fast_inputs, &result, &scratch)?;
            let sort = |mut v: Vec<f64>| {
                v.sort_by(f64::total_cmp);
                v
            };
            let times = sort(times);
            let median = times[times.len() / 2];
            let minimum = times[0];

            let (compact_result, compact_scratch) =
                build_blas(&mut gpu, &compact_inputs, &compact_info)?;
            let compact_info_buffer = make_buffer(
                &gpu.device,
                8,
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_STATE_GENERIC_READ,
                false,
            )?;
            let compacted = compacted_size(
                &mut gpu,
                &compact_result,
                &compact_info_buffer,
                compact_info_buffer.GetGPUVirtualAddress(),
            )?;

            println!(
                "  triangles={} vertices={} vertex_bytes={} prebuild: result={} B scratch={} B \
                 update_scratch={} B",
                tris.len(),
                tris.len() * 3,
                tris.len() * 36,
                fast_info.ResultDataMaxSizeInBytes,
                fast_info.ScratchDataSizeInBytes,
                fast_info.UpdateScratchDataSizeInBytes,
            );
            println!(
                "  ALLOW_COMPACTION prebuild: result={} B scratch={} B; compacted={} B",
                compact_info.ResultDataMaxSizeInBytes,
                compact_info.ScratchDataSizeInBytes,
                compacted,
            );
            println!(
                "  build PREFER_FAST_TRACE: {:.3} ms min, {:.3} ms median of {} \
                 (submit + fence, warm-up excluded)",
                minimum, median, BUILD_REPEATS
            );

            // ---- inline RayQuery sanity check -------------------------
            let rays = make_rays(&tris, DXR_RAYS.min(tris.len() * 4));
            let (tlas, tlas_info) = make_tlas(&mut gpu, result.GetGPUVirtualAddress())
                .with_context(|| format!("TLAS for {address:#x}"))?;
            let start = Instant::now();
            let gpu_hits = trace_on_gpu(&mut gpu, &tracer, &result, &tlas, &rays)
                .with_context(|| format!("RayQuery for {address:#x}"))?;
            if std::env::var_os("RAYDIAG").is_some() {
                for i in 0..3 {
                    let cpu = brute(&tris, &rays[i]);
                    let d = rays[i].direction;
                    let len = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
                    println!(
                        "  diag {i}: cpu_t={:?} gpu_t={} gpu_hit={} |dir|={:.6} cpu*len={:?}",
                        cpu,
                        gpu_hits[i][0],
                        gpu_hits[i][1],
                        len,
                        cpu.map(|t| t * len)
                    );
                }
            }
            let dispatch_ms = start.elapsed().as_secs_f64() * 1000.0;
            let mut mismatches = 0usize;
            let mut both_miss = 0usize;
            let mut worst = 0.0f32;
            let mut hit_count = 0usize;
            for (i, ray) in rays.iter().enumerate() {
                let cpu = brute(&tris, ray);
                let hit = gpu_hits[i][1] != 0.0;
                match (hit, cpu) {
                    (false, None) => both_miss += 1,
                    (true, Some(t)) => {
                        hit_count += 1;
                        let g = gpu_hits[i][0];
                        let err = (g - t).abs() / t.abs().max(1.0);
                        worst = worst.max(err);
                        if err > 1e-3 {
                            mismatches += 1;
                        }
                    }
                    _ => mismatches += 1,
                }
            }
            println!(
                "  RayQuery: {} rays, tlas result={} B scratch={} B, dispatch {:.3} ms; \
                 {} hit, {} both miss, {} mismatches, worst relative t error {:e}",
                rays.len(),
                tlas_info.ResultDataMaxSizeInBytes,
                tlas_info.ScratchDataSizeInBytes,
                dispatch_ms,
                hit_count,
                both_miss,
                mismatches,
                worst,
            );

            // Keep the AS buffers alive until after the RayQuery run.
            drop((
                result,
                scratch,
                compact_result,
                compact_scratch,
                vertex_buffer,
                tlas,
            ));
        }
    }
    Ok(())
}
