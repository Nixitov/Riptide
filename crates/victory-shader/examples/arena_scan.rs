//! Offline inspection of an `VICTORY_MEMORY_DUMP` capture (issue #26, M0).
//!
//! Reads `pages.txt` (title page, arena, offset) and the `arena-<n>.bin`
//! files, finds structure headers, extracts the triangles rehydration already
//! wrote into the element array, and checks a rebuilt tree against the
//! reference node test in [`victory_shader::bvh`].
//!
//! ```text
//! cargo run --release -p victory-shader --example arena_scan -- <dump-dir>
//! cargo run --release -p victory-shader --example arena_scan -- <dump-dir> --header 0xdb4fa0000
//! cargo run --release -p victory-shader --example arena_scan -- <dump-dir> --validate 0xcc7b80100 5000
//! ```
//!
//! No game process and no GPU are involved. The layout used here is the one
//! documented in `docs/fork-ray-tracing.md` plus the element/box order these
//! captures show: header, parent table, element (triangle) nodes, box nodes.

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io;
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};

use victory_shader::bvh;

const PAGE: u64 = 1 << 16;
const MAX_STRUCTURE: u64 = 64 << 20;

#[derive(Clone, Copy)]
struct Page {
    arena: usize,
    offset: u64,
}

struct Dump {
    dir: PathBuf,
    pages: HashMap<u64, Page>,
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
            pages.insert(page, Page { arena, offset });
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
            dir: dir.to_path_buf(),
            pages,
            reverse,
            arenas,
            arena_len,
        })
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

    /// Bytes of title address `address`, across page boundaries as recorded.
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

    fn title_of(&self, arena: usize, offset: u64) -> Option<u64> {
        let page_offset = offset & !(PAGE - 1);
        self.reverse
            .get(&(arena, page_offset))
            .map(|page| page + (offset - page_offset))
    }
}

#[derive(Clone, Copy)]
struct Header {
    address: u64,
    marks: u16,
    size: u64,
    nodes: u32,
    elements: u32,
    box_offset: u32,
    root: u32,
    element_offset: u32,
    parent: i32,
}

impl Header {
    fn parse(address: u64, bytes: &[u8]) -> Option<Self> {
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
        let (box_offset, root, element_offset, parent) = (w(10), w(12), w(13), w(14) as i32);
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
            address,
            marks,
            size,
            nodes,
            elements,
            box_offset,
            root,
            element_offset,
            parent,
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

/// Triangles of the element array: one 64-byte leaf per element, four vertex
/// slots at 0, 12, 24, 36 and the per-triangle remap byte at 60.
fn triangles_of_element_bytes(bytes: &[u8], elements: u32) -> (Vec<Triangle>, usize, usize, usize) {
    let mut tris = Vec::new();
    let mut non_finite = 0usize;
    let mut remaps = 0usize;
    let mut degenerate = 0usize;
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
        // Runtime leaves hold four vertices: only TRI0 and TRI1 are emitted;
        // TRI2/TRI3 read slot 4, which overlaps the primitive metadata.
        for k in 0..2u32 {
            let b = (id >> (8 * k)) & 0xff;
            let i = b & 3;
            let j = (b >> 2) & 3;
            if i == j || i + j >= 4 {
                continue;
            }
            remaps += 1;
            let p = bvh::triangle_vertices(&words, k);
            if p.iter().flatten().any(|v| !v.is_finite()) {
                non_finite += 1;
                continue;
            }
            if is_degenerate(&p) {
                degenerate += 1;
                continue;
            }
            tris.push(Triangle { p });
        }
    }
    (tris, non_finite, remaps, degenerate)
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

struct ArenaScan {
    headers: Vec<Header>,
    by_marks: BTreeMap<u16, usize>,
    total_bytes: u64,
    packed: usize,
}

fn scan(dump: &Dump) -> io::Result<ArenaScan> {
    let mut headers = Vec::new();
    let mut by_marks = BTreeMap::new();
    let mut total_bytes = 0u64;
    let mut packed = 0usize;
    for (a, &len) in dump.arena_len.iter().enumerate() {
        total_bytes += len;
        let bytes = dump.read_at(a, 0, len as usize)?;
        let mut off = 0usize;
        while off + 64 <= bytes.len() {
            let address = dump.title_of(a, off as u64).unwrap_or(0);
            if address != 0 {
                if let Some(h) = Header::parse(address, &bytes[off..off + 64]) {
                    *by_marks.entry(h.marks).or_default() += 1;
                    if h.marks & 0x8100 == 0x8100 {
                        packed += 1;
                    }
                    headers.push(h);
                }
            }
            off += 64;
        }
    }
    Ok(ArenaScan {
        headers,
        by_marks,
        total_bytes,
        packed,
    })
}

/// The parent table is addressed as `parent_offset + 4 * (unit - element_unit)`
/// where `unit` counts 64-byte nodes from the structure start.
fn parent_map(_dump: &Dump, h: &Header, bytes: &[u8]) -> BTreeMap<u32, Vec<u32>> {
    let element_unit = h.element_offset / 64;
    let table_start = h.element_offset as i64 - 0x40;
    let mut children: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    if table_start <= 0 || h.element_offset < 0x40 {
        return children;
    }
    let base = element_unit as i64 + (0x40 - i64::from(h.parent)) / 4;
    let visible = (h.element_offset - 0x40) as usize / 4;
    for i in 0..visible {
        let v = u32::from_le_bytes(bytes[0x40 + 4 * i..0x44 + 4 * i].try_into().unwrap());
        if v == 0 || v == 0xffff_ffff {
            continue;
        }
        let node = base + i as i64;
        if node < 0 || node >= i64::from(h.nodes) {
            continue;
        }
        let parent = v >> 3;
        if parent < h.nodes {
            children.entry(parent).or_default().push(node as u32);
        }
    }
    children
}

/// The part of the original hierarchy that can still be followed: internal
/// boxes get their children from the parent table, leaf boxes from their own
/// four child pointers.
fn original_coverage(
    h: &Header,
    bytes: &[u8],
    children: &BTreeMap<u32, Vec<u32>>,
) -> (usize, usize) {
    let box0 = h.box_offset / 64;
    let elem0 = h.element_offset / 64;
    let elem_end = elem0 + h.elements;
    let mut seen = vec![false; h.nodes as usize];
    let mut elements = vec![false; elem_end as usize];
    let mut stack = vec![h.root >> 3];
    let mut reached = 0usize;
    while let Some(n) = stack.pop() {
        if n >= h.nodes || seen[n as usize] {
            continue;
        }
        seen[n as usize] = true;
        reached += 1;
        let at = n as usize * 64;
        let w: [u32; 4] = std::array::from_fn(|i| {
            u32::from_le_bytes(bytes[at + 4 * i..at + 4 * i + 4].try_into().unwrap())
        });
        if let Some(kids) = children.get(&n) {
            stack.extend_from_slice(kids);
        } else if n >= box0 {
            for c in w {
                if c == 0 || c == 0xffff_ffff {
                    continue;
                }
                let (kind, idx) = (c & 7, c >> 3);
                if kind <= 3 && idx >= elem0 && idx < elem_end {
                    elements[idx as usize] = true;
                    stack.push(idx);
                }
            }
        }
    }
    (elements.iter().filter(|x| **x).count(), reached)
}

/// All element leaves that any plain box in the box region names. This is the
/// geometry the boxes contain before the dehydrated upper levels are rebuilt.
fn plain_leaf_coverage(h: &Header, bytes: &[u8]) -> usize {
    let box0 = h.box_offset / 64;
    let elem0 = h.element_offset / 64;
    let elem_end = elem0 + h.elements;
    let mut elements = vec![false; elem_end as usize];
    for n in box0..h.nodes {
        let at = n as usize * 64;
        for i in 0..4 {
            let c = u32::from_le_bytes(bytes[at + 4 * i..at + 4 * i + 4].try_into().unwrap());
            if c == 0 || c == 0xffff_ffff {
                continue;
            }
            let (kind, idx) = (c & 7, c >> 3);
            if kind <= 3 && idx >= elem0 && idx < elem_end {
                elements[idx as usize] = true;
            }
        }
    }
    elements.iter().filter(|x| **x).count()
}

// ---- A small BVH over extracted triangles, for validation -----------------

struct Node {
    words: [u32; 28],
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

fn box_word(children: [u32; 4], boxes: [[f32; 6]; 4]) -> Node {
    let mut words = [0u32; 28];
    words[..4].copy_from_slice(&children);
    for (b, bx) in boxes.iter().enumerate() {
        for (k, x) in bx.iter().enumerate() {
            words[4 + 6 * b + k] = x.to_bits();
        }
    }
    Node { words }
}

fn triangle_word(t: &Triangle) -> Node {
    let mut words = [0u32; 28];
    for (n, v) in t.p.iter().enumerate() {
        for (c, x) in v.iter().enumerate() {
            words[3 * n + c] = x.to_bits();
        }
    }
    words[15] = 0x09; // triangle 0, I and J the second and third vertices
    Node { words }
}

fn empty_box() -> [f32; 6] {
    // A minimum x that is NaN switches the slot off in the reference test.
    [
        f32::NAN,
        f32::INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
        f32::NEG_INFINITY,
    ]
}

fn build_bvh(tris: &[Triangle]) -> (Vec<Node>, u32) {
    fn build(nodes: &mut Vec<Node>, tris: &[Triangle], depth: usize) -> u32 {
        if tris.len() == 1 || depth > 40 {
            let idx = nodes.len() as u32;
            nodes.push(triangle_word(&tris[0]));
            return (idx << 3) | 0;
        }
        let (lo, hi) = bounds_of(tris);
        let axis = (0..3)
            .max_by(|a, b| (hi[*a] - lo[*a]).total_cmp(&(hi[*b] - lo[*b])))
            .unwrap();
        let mut sorted: Vec<usize> = (0..tris.len()).collect();
        sorted.sort_by(|a, b| {
            let ca = (tris[*a].p[0][axis] + tris[*a].p[1][axis] + tris[*a].p[2][axis]) / 3.0;
            let cb = (tris[*b].p[0][axis] + tris[*b].p[1][axis] + tris[*b].p[2][axis]) / 3.0;
            ca.total_cmp(&cb)
        });
        let mid = sorted.len() / 2;
        let left: Vec<Triangle> = sorted[..mid].iter().map(|i| tris[*i].clone()).collect();
        let right: Vec<Triangle> = sorted[mid..].iter().map(|i| tris[*i].clone()).collect();
        let l = build(nodes, &left, depth + 1);
        let r = build(nodes, &right, depth + 1);
        let mut boxes = [empty_box(); 4];
        let (llo, lhi) = bounds_of(&left);
        let (rlo, rhi) = bounds_of(&right);
        boxes[0] = [llo[0], llo[1], llo[2], lhi[0], lhi[1], lhi[2]];
        boxes[1] = [rlo[0], rlo[1], rlo[2], rhi[0], rhi[1], rhi[2]];
        let idx = nodes.len() as u32;
        nodes.push(box_word([l, r, bvh::NONE, bvh::NONE], boxes));
        (idx << 3) | 5
    }
    let mut nodes = Vec::new();
    let root = build(&mut nodes, tris, 0);
    (nodes, root)
}

fn trace(nodes: &[Node], root: u32, ray: &bvh::Ray) -> Option<f32> {
    let mut stack = vec![root];
    let mut best = f32::INFINITY;
    while let Some(pointer) = stack.pop() {
        let idx = (pointer >> 3) as usize;
        let Some(node) = nodes.get(idx) else { continue };
        let kind = pointer & 7;
        let hit = bvh::intersect(&node.words, kind, ray, true);
        if kind == 5 {
            for c in hit {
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
    best.is_finite().then_some(best)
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

fn validate(tris: &[Triangle], rays: usize) -> (usize, usize, usize, f32) {
    let (lo, hi) = bounds_of(tris);
    let center = [0, 1, 2].map(|a| (lo[a] + hi[a]) * 0.5);
    let size = (0..3)
        .map(|a| hi[a] - lo[a])
        .fold(0.0f32, f32::max)
        .max(1e-3);
    let mut rng = Lcg(0x9e37_79b9_7f4a_7c15);
    let (nodes, root) = build_bvh(tris);
    let mut mismatches = 0usize;
    let mut misses = 0usize;
    let mut worst = 0.0f32;
    for _ in 0..rays {
        let origin = [
            center[0] + (rng.next() - 0.5) * size * 3.0,
            center[1] + (rng.next() - 0.5) * size * 3.0,
            center[2] + (rng.next() - 0.5) * size * 3.0,
        ];
        // Aim at a random point of a random extracted triangle, so most rays
        // exercise a hit rather than the empty part of the bounding box.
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
        let ray = bvh::Ray::new(origin, dir, size * 8.0);
        let a = trace(&nodes, root, &ray);
        let b = brute(tris, &ray);
        match (a, b) {
            (None, None) => misses += 1,
            (Some(x), Some(y)) => {
                let err = (x - y).abs() / x.abs().max(1.0);
                worst = worst.max(err);
                if err > 1e-3 {
                    mismatches += 1;
                }
            }
            _ => mismatches += 1,
        }
    }
    (rays, mismatches, misses, worst)
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let dir =
        PathBuf::from(args.next().unwrap_or_else(|| {
            r"C:\Users\Nix\Desktop\VIctory-research\dumps\2026-12-02".to_string()
        }));
    let dump = Dump::open(&dir)?;
    println!(
        "dump {}: {} mapped pages, {} arenas, {:.2} GiB",
        dump.dir.display(),
        dump.pages.len(),
        dump.arenas.len(),
        dump.arena_len.iter().sum::<u64>() as f64 / (1u64 << 30) as f64
    );

    let rest: Vec<String> = args.collect();
    if let Some(pos) = rest.iter().position(|x| x == "--header") {
        let at = u64::from_str_radix(rest[pos + 1].trim_start_matches("0x"), 16).unwrap();
        let page = at & !(PAGE - 1);
        let bytes = dump.read_title(at, 64)?;
        if let Some(p) = dump.pages.get(&page) {
            println!(
                "{at:#x}: page {page:#x} arena {} offset {:#x}",
                p.arena,
                p.offset + (at - page)
            );
        }
        match Header::parse(at, &bytes) {
            Some(h) => println!("  {}", h.label()),
            None => println!("  not a version-6 header"),
        }
        return Ok(());
    }
    if let Some(pos) = rest.iter().position(|x| x == "--validate") {
        let at = u64::from_str_radix(rest[pos + 1].trim_start_matches("0x"), 16).unwrap();
        let rays = rest
            .get(pos + 2)
            .and_then(|x| x.parse().ok())
            .unwrap_or(5000);
        let bytes = dump.read_title(at, 64)?;
        let h = Header::parse(at, &bytes).expect("a header");
        let elements =
            dump.read_title(at + u64::from(h.element_offset), h.elements as usize * 64)?;
        let (tris, non_finite, remaps, degenerate) =
            triangles_of_element_bytes(&elements, h.elements);
        let (n, bad, miss, worst) = validate(&tris, rays);
        println!(
            "validate {at:#x}: {} triangles ({} remaps, {} with a non-finite vertex), {n} rays, \
             {bad} mismatches, {miss} both miss, worst relative t error {worst:e}",
            tris.len(),
            remaps,
            non_finite
        );
        println!("  ({} degenerate triangles skipped)", degenerate);
        return Ok(());
    }

    let scan = scan(&dump)?;
    println!(
        "arenas scanned: {:.2} GiB; version-6 headers: {}; packed mark (0x8100): {}",
        scan.total_bytes as f64 / (1u64 << 30) as f64,
        scan.headers.len(),
        scan.packed
    );
    println!(
        "headers by marks: {:?}",
        scan.by_marks
            .iter()
            .map(|(m, n)| (format!("{m:#06x}"), *n))
            .collect::<Vec<_>>()
    );
    for h in scan
        .headers
        .iter()
        .filter(|h| h.marks & 0x8100 == 0x8100)
        .take(5)
    {
        println!("  still packed: {:#x} {}", h.address, h.label());
    }

    let mut sizes: Vec<u64> = scan.headers.iter().map(|h| h.size).collect();
    sizes.sort_unstable();
    if !sizes.is_empty() {
        println!(
            "structure size: {} B .. {} B, median {} B",
            sizes[0],
            sizes[sizes.len() - 1],
            sizes[sizes.len() / 2]
        );
    }

    // Reconcile the `packed` lines with the headers that are there now.
    let text = std::fs::read_to_string(dir.join("pages.txt"))?;
    let mut recorded = 0usize;
    let mut now_valid = 0usize;
    let mut now_marks: BTreeMap<u16, usize> = BTreeMap::new();
    for line in text.lines() {
        let mut t = line.split_whitespace();
        if t.next() != Some("packed") {
            continue;
        }
        let Some(at) = t
            .next()
            .and_then(|x| u64::from_str_radix(x.trim_start_matches("0x"), 16).ok())
        else {
            continue;
        };
        recorded += 1;
        if let Ok(bytes) = dump.read_title(at, 64) {
            if let Some(h) = Header::parse(at, &bytes) {
                now_valid += 1;
                *now_marks.entry(h.marks).or_default() += 1;
            }
        }
    }
    println!(
        "pages.txt recorded packed: {recorded}; still a version-6 header: {now_valid}; marks now {:?}",
        now_marks
            .iter()
            .map(|(m, n)| (format!("{m:#06x}"), *n))
            .collect::<Vec<_>>()
    );

    // Extract every valid header's triangles, aggregating and showing a few.
    let mut total_tris = 0usize;
    let mut extracted = 0usize;
    let mut non_finite_total = 0usize;
    let mut degenerate_total = 0usize;
    let mut shown = 0usize;
    let mut largest: Vec<&Header> = scan.headers.iter().collect();
    largest.sort_by_key(|h| std::cmp::Reverse(h.elements));
    let mut picked: Vec<&Header> = Vec::new();
    if let Some(h) = largest.first() {
        picked.push(h);
    }
    if largest.len() > 2 {
        picked.push(largest[largest.len() / 2]);
    }
    if let Some(h) = scan.headers.iter().find(|h| h.address == 0xcc7b80100) {
        picked.push(h);
    }
    for h in &scan.headers {
        let Ok(elements) = dump.read_title(
            h.address + u64::from(h.element_offset),
            h.elements as usize * 64,
        ) else {
            continue;
        };
        let (tris, non_finite, _, degenerate) = triangles_of_element_bytes(&elements, h.elements);
        extracted += 1;
        total_tris += tris.len();
        non_finite_total += non_finite;
        degenerate_total += degenerate;
        if picked.iter().any(|p| p.address == h.address) && shown < 6 {
            shown += 1;
            let bytes = dump
                .read_title(h.address, h.size as usize)
                .unwrap_or_default();
            let children = parent_map(&dump, h, &bytes);
            let (reachable, _nodes) = original_coverage(h, &bytes, &children);
            let plain = plain_leaf_coverage(h, &bytes);
            println!(
                "  {:#x}: {} ({} triangles, {} vertex bytes, plain leaves cover {}/{}, \
                 parent-table walk reaches {}/{})",
                h.address,
                h.label(),
                tris.len(),
                tris.len() * 36,
                plain,
                h.elements,
                reachable,
                h.elements
            );
        }
    }
    println!(
        "extracted {extracted} structures: {total_tris} triangles ({:.2} MiB of 3x f32 vertices); \
         {non_finite_total} skipped for a non-finite vertex, {degenerate_total} degenerate",
        total_tris as f64 * 36.0 / (1u64 << 20) as f64
    );

    for h in picked.iter().take(2) {
        let Ok(elements) = dump.read_title(
            h.address + u64::from(h.element_offset),
            h.elements as usize * 64,
        ) else {
            continue;
        };
        let (tris, non_finite, remaps, degenerate) =
            triangles_of_element_bytes(&elements, h.elements);
        let rays = 5000;
        let (n, bad, miss, worst) = validate(&tris, rays);
        println!(
            "validation {:#x}: {} triangles ({} remaps, {} non-finite), {n} rays, {bad} mismatches, \
             {miss} both miss, worst relative t error {worst:e}",
            h.address,
            tris.len(),
            remaps,
            non_finite
        );
        println!("  ({} degenerate triangles skipped)", degenerate);
    }
    Ok(())
}
