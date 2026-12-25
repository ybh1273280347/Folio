//! Raster watercolor wash renderer and async cache for the 彩 (`FillStyle::Watercolor`) fill style.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, LazyLock, Mutex, mpsc};

use gpui::RenderImage;
use roughr::core::OpSetType;

use crate::render::cache::fingerprint;
use crate::render::rough::WorldGeom;
use crate::scene::{Element, ElementId, Scene, WBounds};

const BLEED: f32 = 3.5;
const SOFT_EDGE: f32 = 1.4;
const WANDER: f32 = 2.2;
const WANDER_HALF: f32 = WANDER / 2.0;
const WANDER_CELL: f32 = 14.0;
const POOLING_WIDTH: f32 = 7.0;
const POOLING_STRENGTH: f32 = 1.1;
const POOLING_TINT: f32 = 0.8;
const POOLED_SHADE: f32 = 0.62;
const UNEVEN_LOW: f32 = 0.72;
const UNEVEN_CELL: f32 = 62.0;
const GRAIN_LOW: f32 = 0.93;
const GRAIN_SPAN: f32 = 0.14;
const PAD: f64 = ((BLEED + WANDER / 2.0 + SOFT_EDGE) as f64).max(1.0);
const FLATTEN_TOLERANCE: f64 = 0.25;
const SNAP: f64 = 1_000_000.0;
const SUPERSAMPLE: usize = 3;
const PIXELS_PER_SCREEN_PIXEL: f64 = 1.0;
pub const MAX_SIDE: u32 = 2048;
const MAX_PIXELS: f64 = 1_000_000.0;

pub fn bucket_scale(scale: f64) -> f64 {
    let scale = scale * PIXELS_PER_SCREEN_PIXEL;
    let base = 2f64.powf(scale.max(1e-6).log2().floor());
    if scale <= base * 1.5 {
        base * 1.5
    } else {
        base * 2.0
    }
}

pub struct WashImage {
    pub image: Arc<RenderImage>,
    pub rect: WBounds,
    pub px_per_world: f64,
}

impl WashImage {
    pub fn world_rect(&self, at: (f64, f64)) -> WBounds {
        WBounds::new(
            at.0 + self.rect.x,
            at.1 + self.rect.y,
            self.rect.w,
            self.rect.h,
        )
    }
}

pub fn rasterize(
    geom: &WorldGeom,
    color: u32,
    seed: u64,
    px_per_world: f64,
    origin: (f64, f64),
) -> Option<WashImage> {
    let (pixels, rect, px_per_world) = wash_pixels(geom, color, seed, px_per_world, origin)?;
    Some(WashImage {
        image: Arc::new(RenderImage::new(vec![image::Frame::new(pixels)])),
        rect,
        px_per_world,
    })
}

/// Rasterize the wash as RGBA8 bytes (for SVG/PNG/PDF export).
pub fn rasterize_rgba(
    geom: &WorldGeom,
    color: u32,
    seed: u64,
    px_per_world: f64,
    origin: (f64, f64),
) -> Option<(image::RgbaImage, WBounds)> {
    let (mut bgra, rect, _) = wash_pixels(geom, color, seed, px_per_world, origin)?;
    for px in bgra.as_mut().chunks_exact_mut(4) {
        px.swap(0, 2);
    }
    Some((bgra, rect))
}

fn wash_pixels(
    geom: &WorldGeom,
    color: u32,
    seed: u64,
    px_per_world: f64,
    origin: (f64, f64),
) -> Option<(image::RgbaImage, WBounds, f64)> {
    let WorldGeom::Rough(sets) = geom else {
        return None;
    };
    let mut glazes: Vec<(Vec<(f64, f64)>, f32)> = Vec::new();
    for set in sets {
        if set.op_set_type != OpSetType::FillPath {
            continue;
        }
        let Some(alpha) = set.paint.as_ref().and_then(|p| p.color).map(|c| c.a) else {
            continue;
        };
        let mut pts = Vec::new();
        kurbo::flatten(
            set.ops.elements().iter().copied(),
            FLATTEN_TOLERANCE,
            |el| {
                if let kurbo::PathEl::MoveTo(p) | kurbo::PathEl::LineTo(p) = el {
                    pts.push((
                        ((p.x - origin.0) * SNAP).round() / SNAP,
                        ((p.y - origin.1) * SNAP).round() / SNAP,
                    ));
                }
            },
        );
        if pts.len() >= 3 {
            glazes.push((pts, alpha));
        }
    }
    if glazes.is_empty() {
        return None;
    }

    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for (pts, _) in &glazes {
        for &(x, y) in pts {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    let rect = WBounds::new(x0 - PAD, y0 - PAD, x1 - x0 + 2.0 * PAD, y1 - y0 + 2.0 * PAD);
    let q = px_per_world
        .min(MAX_SIDE as f64 / rect.w.max(1e-6))
        .min(MAX_SIDE as f64 / rect.h.max(1e-6))
        .min((MAX_PIXELS / (rect.w * rect.h).max(1e-6)).sqrt())
        .max(1e-3);
    let (pw, ph) = (
        ((rect.w * q).round() as u32).clamp(1, MAX_SIDE),
        ((rect.h * q).round() as u32).clamp(1, MAX_SIDE),
    );
    let rect = WBounds::new(rect.x, rect.y, pw as f64 / q, ph as f64 / q);
    let (w, h) = (pw as usize, ph as usize);
    let n = w * h;
    let samples = (SUPERSAMPLE * SUPERSAMPLE) as u8;

    let mut count = vec![0u8; n];
    let mut edge = vec![0u8; n];
    let mut dist = vec![0f32; n];
    let (mut red, mut green, mut blue) = (vec![0f32; n], vec![0f32; n], vec![0f32; n]);
    let mut acc_a = vec![0f32; n];
    let paper: Vec<f32> = (0..n)
        .map(|i| GRAIN_LOW + GRAIN_SPAN * hash((i % w) as i32, (i / w) as i32, seed))
        .collect();
    let base = [
        ((color >> 16) & 0xff) as f32 / 255.0,
        ((color >> 8) & 0xff) as f32 / 255.0,
        (color & 0xff) as f32 / 255.0,
    ];
    let tint: [Vec<f32>; 3] = base.map(|b| {
        POOLING
            .iter()
            .map(|pooled| (b * POOLED_SHADE - b) * POOLING_TINT * pooled)
            .collect()
    });
    let qf = q as f32;
    let inv_q = 1.0 / qf;

    for (li, (pts, glaze_a)) in glazes.iter().enumerate() {
        count.fill(0);
        fill_polygon(pts, rect.x, rect.y, q, w, h, &mut count);
        mark_edges(&count, w, h, samples, &mut edge);
        chamfer(&edge, w, h, &mut dist);
        let wander = Lattice::new((WANDER_CELL * qf).max(2.0), w, h, seed + li as u64 * 13);
        let uneven = Lattice::new((UNEVEN_CELL * qf).max(2.0), w, h, seed + 100 + li as u64);

        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let c = count[i];
                let d_px = if edge[i] != 0 {
                    match c {
                        0 => -0.5,
                        c if c == samples => 0.5,
                        c => c as f32 / samples as f32 - 0.5,
                    }
                } else if c * 2 >= samples {
                    dist[i] - 0.5
                } else {
                    0.5 - dist[i]
                };
                let clean = d_px * inv_q;
                let t = if clean > WANDER_HALF {
                    table_index(clean)
                } else if clean < -BLEED - WANDER_HALF {
                    continue;
                } else {
                    table_index(clean + (wander.at(x, y) - 0.5) * WANDER)
                };
                let cover = COVERAGE[t];
                if cover == 0.0 {
                    continue;
                }
                let settled = UNEVEN_LOW + (1.0 - UNEVEN_LOW) * uneven.at(x, y);
                let a =
                    (*glaze_a * cover * settled * paper[i] * (1.0 + POOLING_STRENGTH * POOLING[t]))
                        .min(1.0);
                let kept = acc_a[i] * (1.0 - a);
                let inv = 1.0 / (a + kept);
                red[i] = (base[0] + tint[0][t]) * a * inv + red[i] * kept * inv;
                green[i] = (base[1] + tint[1][t]) * a * inv + green[i] * kept * inv;
                blue[i] = (base[2] + tint[2][t]) * a * inv + blue[i] * kept * inv;
                acc_a[i] = a + kept;
            }
        }
    }

    let mut buf = Vec::with_capacity(n * 4);
    for i in 0..n {
        buf.extend_from_slice(&[
            (blue[i] * 255.0 + 0.5) as u8,
            (green[i] * 255.0 + 0.5) as u8,
            (red[i] * 255.0 + 0.5) as u8,
            (acc_a[i] * 255.0 + 0.5) as u8,
        ]);
    }
    Some((image::RgbaImage::from_raw(pw, ph, buf)?, rect, q))
}

const TABLE_STEPS: f32 = 16.0;
const TABLE_FIRST: f32 = -8.0;
const TABLE_LEN: usize = ((32.0 - TABLE_FIRST) * TABLE_STEPS) as usize;

static COVERAGE: LazyLock<[f32; TABLE_LEN]> = LazyLock::new(|| {
    let mut table = [0f32; TABLE_LEN];
    for (i, cover) in table.iter_mut().enumerate() {
        *cover = smoothstep(-BLEED, SOFT_EDGE, TABLE_FIRST + i as f32 / TABLE_STEPS);
    }
    table
});

static POOLING: LazyLock<[f32; TABLE_LEN]> = LazyLock::new(|| {
    let mut table = [0f32; TABLE_LEN];
    for (i, pooled) in table.iter_mut().enumerate() {
        let d = (TABLE_FIRST + i as f32 / TABLE_STEPS).max(0.0);
        *pooled = (-d / POOLING_WIDTH).exp();
    }
    table
});

#[inline]
fn table_index(d: f32) -> usize {
    ((d - TABLE_FIRST) * TABLE_STEPS + 0.5).clamp(0.0, TABLE_LEN as f32 - 1.0) as usize
}

fn fill_polygon(
    pts: &[(f64, f64)],
    ox: f64,
    oy: f64,
    q: f64,
    w: usize,
    h: usize,
    count: &mut [u8],
) {
    let ss = SUPERSAMPLE;
    let scale = q * ss as f64;
    let (cols, rows) = (w * ss, h * ss);
    let mut crossings: Vec<(f64, i32)> = Vec::with_capacity(32);
    for row in 0..rows {
        let y = row as f64 + 0.5;
        crossings.clear();
        for (i, &(ax, ay)) in pts.iter().enumerate() {
            let (bx, by) = pts[(i + 1) % pts.len()];
            let (ya, yb) = ((ay - oy) * scale, (by - oy) * scale);
            if (ya > y) != (yb > y) {
                let (xa, xb) = ((ax - ox) * scale, (bx - ox) * scale);
                crossings.push((
                    xa + (y - ya) / (yb - ya) * (xb - xa),
                    if yb > ya { 1 } else { -1 },
                ));
            }
        }
        if crossings.len() < 2 {
            continue;
        }
        crossings.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        let line = &mut count[(row / ss) * w..][..w];
        let (mut winding, mut open) = (0i32, 0f64);
        for &(x, direction) in &crossings {
            let outside = winding == 0;
            winding += direction;
            if outside {
                open = x;
            } else if winding == 0 {
                fill_span(open, x, ss, cols, line);
            }
        }
    }
}

fn fill_span(from: f64, to: f64, ss: usize, cols: usize, line: &mut [u8]) {
    let from = ((from - 0.5).ceil().max(0.0) as usize).min(cols);
    let to = ((to - 0.5).ceil().max(0.0) as usize).min(cols);
    for p in from / ss..=to.saturating_sub(1) / ss {
        let inside = to.min((p + 1) * ss) - from.max(p * ss);
        line[p] += inside as u8;
    }
}

fn mark_edges(count: &[u8], w: usize, h: usize, samples: u8, edge: &mut [u8]) {
    let half = samples / 2 + 1;
    let covered = |c: u8| c >= half;
    edge.fill(0);
    for (row, marks) in count.chunks_exact(w).zip(edge.chunks_exact_mut(w)) {
        let mut left = covered(row[0]);
        let mut flipped = false;
        for (&c, mark) in row.iter().zip(marks) {
            let mine = covered(c);
            let flip = mine != left;
            *mark = u8::from(flip || flipped);
            flipped = flip;
            left = mine;
        }
    }
    for y in 1..h {
        let (above, below) = (&count[(y - 1) * w..][..w], &count[y * w..][..w]);
        let (upper, lower) = edge.split_at_mut(y * w);
        for ((&a, &b), (mark_a, mark_b)) in above
            .iter()
            .zip(below)
            .zip(upper[(y - 1) * w..].iter_mut().zip(lower))
        {
            if covered(a) != covered(b) {
                *mark_a = 1;
                *mark_b = 1;
            }
        }
    }
}

const FAR: f32 = 1.0e9;
const DIAGONAL: f32 = std::f32::consts::SQRT_2;

fn chamfer(to: &[u8], w: usize, h: usize, dist: &mut [f32]) {
    for (d, &t) in dist.iter_mut().zip(to) {
        *d = if t != 0 { 0.0 } else { FAR };
    }
    for y in 0..h {
        let above = y > 0;
        for x in 0..w {
            let i = y * w + x;
            let mut d = dist[i];
            if x > 0 {
                d = d.min(dist[i - 1] + 1.0);
                if above {
                    d = d.min(dist[i - w - 1] + DIAGONAL);
                }
            }
            if above {
                d = d.min(dist[i - w] + 1.0);
                if x + 1 < w {
                    d = d.min(dist[i - w + 1] + DIAGONAL);
                }
            }
            dist[i] = d;
        }
    }
    for y in (0..h).rev() {
        let below = y + 1 < h;
        for x in (0..w).rev() {
            let i = y * w + x;
            let mut d = dist[i];
            if x + 1 < w {
                d = d.min(dist[i + 1] + 1.0);
                if below {
                    d = d.min(dist[i + w + 1] + DIAGONAL);
                }
            }
            if below {
                d = d.min(dist[i + w] + 1.0);
                if x > 0 {
                    d = d.min(dist[i + w - 1] + DIAGONAL);
                }
            }
            dist[i] = d;
        }
    }
}

struct Lattice {
    w: usize,
    data: Vec<f32>,
    col: Axes,
    row: Axes,
}

struct Axes {
    index: Vec<u32>,
    between: Vec<f32>,
}

impl Lattice {
    fn new(cell: f32, w: usize, h: usize, seed: u64) -> Self {
        let axes = |n: usize| -> (Vec<u32>, Vec<f32>) {
            let (mut index, mut between) = (Vec::with_capacity(n), Vec::with_capacity(n));
            for p in 0..n {
                let f = p as f32 / cell;
                let i = f as usize;
                let t = f - i as f32;
                index.push(i as u32);
                between.push(t * t * (3.0 - 2.0 * t));
            }
            (index, between)
        };
        let (cols, rows) = (axes(w), axes(h));
        let (lw, lh) = (
            *cols.0.last().unwrap() as usize + 3,
            *rows.0.last().unwrap() as usize + 3,
        );
        Lattice {
            w: lw,
            data: (0..lw * lh)
                .map(|i| hash((i % lw) as i32, (i / lw) as i32, seed))
                .collect(),
            col: Axes {
                index: cols.0,
                between: cols.1,
            },
            row: Axes {
                index: rows.0,
                between: rows.1,
            },
        }
    }

    #[inline]
    fn at(&self, x: usize, y: usize) -> f32 {
        let i = self.row.index[y] as usize * self.w + self.col.index[x] as usize;
        let (a, b) = (self.data[i], self.data[i + 1]);
        let (c, d) = (self.data[i + self.w], self.data[i + self.w + 1]);
        let tx = self.col.between[x];
        let ty = self.row.between[y];
        (a + (b - a) * tx) * (1.0 - ty) + (c + (d - c) * tx) * ty
    }
}

fn hash(x: i32, y: i32, seed: u64) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed;
    h = (h ^ (h >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h = (h ^ (h >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^= h >> 31;
    (h >> 40) as f32 / 16_777_216.0
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// --- Async WashCache --------------------------------------------------------

const MAX_ENTRIES: usize = 512;
const WORKERS: usize = 3;

#[derive(Clone)]
pub enum WashDraw {
    Ready(Arc<WashImage>),
    Pending(Option<Arc<WashImage>>),
}

struct Entry {
    seen: u64,
    seen_scale: Option<i64>,
    image: Option<Arc<WashImage>>,
    image_fp: u64,
    image_scale: f64,
    queued: bool,
}

struct Job {
    el: Element,
    fp: u64,
    scale: f64,
}

struct Task {
    el: Element,
    fp: u64,
    scale: f64,
    geom: Arc<WorldGeom>,
}

struct Done {
    id: ElementId,
    fp: u64,
    scale: f64,
    wash: Option<WashImage>,
}

fn raster(task: &Task) -> Done {
    Done {
        id: task.el.id,
        fp: task.fp,
        scale: task.scale,
        wash: rasterize(
            &task.geom,
            task.el.style.background.unwrap_or(0),
            task.el.seed,
            task.scale,
            (task.el.bounds.x, task.el.bounds.y),
        ),
    }
}

pub struct WashCache {
    entries: RefCell<HashMap<ElementId, Entry>>,
    queued: RefCell<VecDeque<Job>>,
    outstanding: Cell<usize>,
    pool: RefCell<Option<(mpsc::Sender<Task>, mpsc::Receiver<Done>)>>,
    stale: RefCell<Vec<Arc<RenderImage>>>,
}

fn wash_fingerprint(el: &Element) -> u64 {
    let mut moved = el.clone();
    moved.bounds.x = 0.0;
    moved.bounds.y = 0.0;
    fingerprint(&moved)
}

impl Default for WashCache {
    fn default() -> Self {
        Self::new()
    }
}

impl WashCache {
    pub fn new() -> Self {
        Self::with_pool(Self::start_pool())
    }

    pub fn inline() -> Self {
        Self::with_pool(None)
    }

    fn with_pool(pool: Option<(mpsc::Sender<Task>, mpsc::Receiver<Done>)>) -> Self {
        WashCache {
            entries: RefCell::new(HashMap::new()),
            queued: RefCell::new(VecDeque::new()),
            outstanding: Cell::new(0),
            pool: RefCell::new(pool),
            stale: RefCell::new(Vec::new()),
        }
    }

    fn start_pool() -> Option<(mpsc::Sender<Task>, mpsc::Receiver<Done>)> {
        let (tasks, receiver) = mpsc::channel::<Task>();
        let (results, finished) = mpsc::channel::<Done>();
        let receiver = Arc::new(Mutex::new(receiver));
        for _ in 0..WORKERS {
            let (receiver, results) = (Arc::clone(&receiver), results.clone());
            let running = std::thread::Builder::new()
                .name("folio-canvas-wash".into())
                .spawn(move || loop {
                    let task = {
                        let queue = receiver.lock().unwrap_or_else(|e| e.into_inner());
                        queue.recv()
                    };
                    let Ok(task) = task else {
                        return;
                    };
                    let done =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| raster(&task)))
                            .unwrap_or_else(|_| Done {
                                id: task.el.id,
                                fp: task.fp,
                                scale: task.scale,
                                wash: None,
                            });
                    if results.send(done).is_err() {
                        return;
                    }
                });
            if running.is_err() {
                return None;
            }
        }
        Some((tasks, finished))
    }

    fn retire(&self, image: &Option<Arc<WashImage>>) {
        if let Some(wash) = image {
            self.stale.borrow_mut().push(wash.image.clone());
        }
    }

    pub fn image(&self, el: &Element, scale: f64) -> WashDraw {
        let fp = wash_fingerprint(el);
        let raw = (scale * 10_000.0).round() as i64;
        let scale = bucket_scale(scale);
        let mut entries = self.entries.borrow_mut();
        if entries.len() >= MAX_ENTRIES && !entries.contains_key(&el.id) {
            for ent in entries.values() {
                self.retire(&ent.image);
            }
            entries.clear();
            self.queued.borrow_mut().clear();
        }
        let ent = entries.entry(el.id).or_insert_with(|| Entry {
            seen: 0,
            seen_scale: None,
            image: None,
            image_fp: 0,
            image_scale: 0.0,
            queued: false,
        });
        let still = ent.seen == fp && ent.seen_scale == Some(raw);
        ent.seen = fp;
        ent.seen_scale = Some(raw);
        if ent.image_fp == fp
            && ent.image_scale == scale
            && let Some(image) = &ent.image
        {
            return WashDraw::Ready(image.clone());
        }
        if !still {
            ent.queued = false;
        }
        if still && !ent.queued {
            self.queued.borrow_mut().push_back(Job {
                el: el.clone(),
                fp,
                scale,
            });
            ent.queued = true;
        }
        WashDraw::Pending(ent.image.clone())
    }

    fn wants(&self, job: &Job) -> bool {
        self.entries
            .borrow()
            .get(&job.el.id)
            .is_some_and(|e| e.queued && e.seen == job.fp)
    }

    pub fn work(&self, geom_of: impl Fn(&Element) -> Arc<WorldGeom>) -> bool {
        self.collect();
        let inbox = self.pool.borrow().as_ref().map(|(tasks, _)| tasks.clone());
        let mut handed = false;
        while let Some(job) = self.queued.borrow_mut().pop_front() {
            if !self.wants(&job) {
                continue;
            }
            let geom = geom_of(&job.el);
            let task = Task {
                el: job.el,
                fp: job.fp,
                scale: job.scale,
                geom,
            };
            match &inbox {
                Some(tasks) => {
                    self.outstanding.set(self.outstanding.get() + 1);
                    if let Err(unsent) = tasks.send(task) {
                        *self.pool.borrow_mut() = None;
                        self.outstanding.set(self.outstanding.get() - 1);
                        self.raster_inline(unsent.0);
                    }
                }
                None => self.raster_inline(task),
            }
            handed = true;
        }
        handed
    }

    fn raster_inline(&self, task: Task) {
        self.deliver(raster(&task));
    }

    fn collect(&self) {
        let pool = self.pool.borrow();
        let Some((_, finished)) = pool.as_ref() else {
            return;
        };
        while let Ok(done) = finished.try_recv() {
            self.outstanding
                .set(self.outstanding.get().saturating_sub(1));
            self.deliver(done);
        }
    }

    fn deliver(&self, done: Done) {
        let mut entries = self.entries.borrow_mut();
        let Some(ent) = entries.get_mut(&done.id) else {
            return;
        };
        if !ent.queued || ent.seen != done.fp {
            return;
        }
        ent.queued = false;
        self.retire(&ent.image);
        ent.image = done.wash.map(Arc::new);
        ent.image_fp = done.fp;
        ent.image_scale = done.scale;
    }

    pub fn busy(&self) -> bool {
        !self.queued.borrow().is_empty() || self.outstanding.get() > 0
    }

    pub fn retain_scene(&self, scene: &Scene) {
        self.entries.borrow_mut().retain(|id, ent| {
            let alive = scene.get(*id).is_some();
            if !alive {
                self.retire(&ent.image);
            }
            alive
        });
        self.queued
            .borrow_mut()
            .retain(|job| scene.get(job.el.id).is_some());
    }

    pub fn take_stale(&self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut *self.stale.borrow_mut())
    }
}
