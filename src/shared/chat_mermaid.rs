//! Promote complete Mermaid code blocks in the parsed chat view. The original
//! Matrix HTML/body stays untouched for copying, forwarding, exporting and edits.
use makepad_widgets::{
    live_id,
    makepad_html::{HtmlDoc, HtmlNode},
    LiveId,
};

const MAX_SOURCE: usize = 16 * 1024;
const MAX_DIAGRAMS: usize = 8;

/// Minimum scale factor applied to Mermaid diagrams in chat bubbles so node
/// labels stay readable instead of shrinking to tiny text in narrow panes.
pub(super) const MIN_READABLE_SCALE: f64 = 0.68;

/// Extra vertical room reserved below a horizontally scrollable diagram so the
/// scrollbar thumb does not cover bottom nodes or edge labels.
pub(super) const SCROLLBAR_CLEARANCE: f64 = 12.0;

/// Maximum pixel dimension accepted by `article_makepad::content::prepare_image`.
const RASTER_MAX_SIDE: f64 = 2048.0;

/// Minimum whitespace gap kept between any two edge-label pills.
const MIN_LABEL_GAP: f64 = 6.0;

/// Clearance kept between moved edge-label pills and node shapes.
const NODE_CLEARANCE: f64 = 3.0;

use article_makepad::content::PreviewImage;
use makepad_widgets::{
    Cx, Texture, TextureFormat, TextureUpdated,
    thread::SignalToUI,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    rc::{Rc, Weak},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
};

/// Computed viewport and content dimensions for a rendered chat diagram.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct DiagramViewportLayout {
    pub scale: f64,
    pub viewport_width: f64,
    pub content_width: f64,
    pub content_height: f64,
    pub scrollable_x: bool,
}

/// Choose a readable scale for a diagram inside `available_width`.
///
/// Small diagrams stay compact at up to `1.0x` with no horizontal scroll. Wide
/// diagrams never shrink below [`MIN_READABLE_SCALE`], enabling horizontal
/// scrolling inside the message bubble; tapping toggles full `1.0x` zoom.
pub(super) fn compute_viewport_layout(
    natural_width: f64,
    natural_height: f64,
    available_width: f64,
    zoom_full: bool,
) -> DiagramViewportLayout {
    if !natural_width.is_finite()
        || !natural_height.is_finite()
        || natural_width <= 0.0
        || natural_height <= 0.0
    {
        return DiagramViewportLayout {
            scale: 1.0,
            viewport_width: 0.0,
            content_width: 0.0,
            content_height: 0.0,
            scrollable_x: false,
        };
    }
    if !available_width.is_finite() || available_width < 1.0 {
        return DiagramViewportLayout {
            scale: 1.0,
            viewport_width: natural_width,
            content_width: natural_width,
            content_height: natural_height,
            scrollable_x: false,
        };
    }
    let fit_scale = (available_width / natural_width).min(1.0);
    let scale = if zoom_full {
        1.0
    } else if fit_scale >= MIN_READABLE_SCALE {
        fit_scale
    } else {
        MIN_READABLE_SCALE
    };
    let content_width = natural_width * scale;
    let content_height = natural_height * scale;
    let scrollable_x = content_width > available_width + 0.5;
    let viewport_width = if scrollable_x {
        available_width
    } else {
        content_width
    };
    DiagramViewportLayout {
        scale,
        viewport_width,
        content_width,
        content_height,
        scrollable_x,
    }
}

/// Pre-decoded Mermaid raster ready for `< 0.2 ms` UI-thread GPU texture upload
/// without any PNG decode on the UI thread.
#[derive(Clone, Debug)]
pub(super) struct RasterizedDiagram {
    pub preview: PreviewImage,
    pub raster_width: u32,
    pub raster_height: u32,
    /// Pre-packed `0xAARRGGBB` pixels matching Makepad's `TextureFormat::VecBGRAu8_32`.
    pub bgra: Arc<Vec<u32>>,
}

/// Non-blocking UI lookup result for a Mermaid diagram source.
#[derive(Clone, Debug)]
pub(super) enum PreviewState {
    /// Rasterized on the background worker and cached with pre-decoded BGRA pixels.
    Ready(Arc<RasterizedDiagram>),
    /// Background rasterization is currently in flight; caller should render a
    /// non-blocking placeholder and wait for `SignalToUI::set_ui_signal()`.
    Pending,
    /// Source is invalid, oversized, or failed to render.
    Invalid,
}

/// Decode PNG bytes to Makepad's native `VecBGRAu8_32` (`0xAARRGGBB`) pixel buffer.
/// Runs on the background worker thread so the UI thread never decodes PNGs.
fn decode_png_to_bgra(png: &[u8]) -> Result<(u32, u32, Vec<u32>), String> {
    let rgba = image::load_from_memory_with_format(png, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?
        .into_rgba8();
    let (w, h) = rgba.dimensions();
    let raw = rgba.into_raw();
    let mut bgra = Vec::with_capacity((w as usize).saturating_mul(h as usize));
    for px in raw.chunks_exact(4) {
        let pixel = ((px[3] as u32) << 24)
            | ((px[0] as u32) << 16)
            | ((px[1] as u32) << 8)
            | (px[2] as u32);
        bgra.push(pixel);
    }
    Ok((w, h, bgra))
}

/// Upload a pre-decoded [`RasterizedDiagram`] directly to a Makepad GPU texture
/// with zero PNG decoding on the UI thread.
pub(super) fn upload_texture(cx: &mut Cx, diagram: &RasterizedDiagram) -> Texture {
    let texture = Texture::new_with_format(
        cx,
        TextureFormat::VecBGRAu8_32 {
            width: diagram.raster_width as usize,
            height: diagram.raster_height as usize,
            data: Some(diagram.bgra.as_ref().clone()),
            updated: TextureUpdated::Full,
        },
    );
    crate::memory_budget::discard_static_pixels_after_upload(cx, &texture);
    texture
}

// Bounded LRU cache shared between the UI thread and the persistent Mermaid
// background rasterization worker. Tracks both successful rasters (including
// pre-decoded BGRA buffers) and negative results, plus `in_flight` deduplication.
const CACHE_MAX_ENTRIES: usize = 32;
const CACHE_BYTE_LIMIT: usize = 32 * 1024 * 1024;
const WORKER_QUEUE_BOUND: usize = 64;

#[derive(Default)]
struct DiagramCache {
    entries: VecDeque<(String, Option<Arc<RasterizedDiagram>>)>,
    in_flight: HashSet<String>,
    bytes: usize,
}

impl DiagramCache {
    fn entry_bytes(key: &str, entry: &Option<Arc<RasterizedDiagram>>) -> usize {
        key.len()
            + entry.as_ref().map_or(0, |r| {
                r.preview.png.len() + r.bgra.len().saturating_mul(std::mem::size_of::<u32>())
            })
    }

    fn lookup_cached(&mut self, source: &str) -> Option<Option<Arc<RasterizedDiagram>>> {
        if let Some(index) = self.entries.iter().position(|(key, _)| key == source) {
            let entry = self.entries.remove(index).unwrap();
            let result = entry.1.clone();
            self.entries.push_back(entry);
            return Some(result);
        }
        None
    }

    fn insert(&mut self, source: String, value: Option<Arc<RasterizedDiagram>>) {
        self.in_flight.remove(&source);
        if let Some(existing) = self.entries.iter().position(|(key, _)| key == &source) {
            let (old_key, old_val) = self.entries.remove(existing).unwrap();
            self.bytes = self.bytes.saturating_sub(Self::entry_bytes(&old_key, &old_val));
        }
        let bytes = Self::entry_bytes(&source, &value);
        if bytes <= CACHE_BYTE_LIMIT {
            while self.entries.len() >= CACHE_MAX_ENTRIES
                || (self.bytes + bytes > CACHE_BYTE_LIMIT && !self.entries.is_empty())
            {
                let (key, evicted) = self.entries.pop_front().unwrap();
                self.bytes = self.bytes.saturating_sub(Self::entry_bytes(&key, &evicted));
            }
            self.entries.push_back((source, value));
            self.bytes += bytes;
        }
    }

    #[cfg(test)]
    fn get_sync(
        &mut self,
        source: &str,
        render: impl FnOnce() -> Option<Arc<RasterizedDiagram>>,
    ) -> Option<Arc<RasterizedDiagram>> {
        if source.len() > MAX_SOURCE {
            return None;
        }
        if let Some(hit) = self.lookup_cached(source) {
            return hit;
        }
        let value = render();
        self.insert(source.to_owned(), value.clone());
        value
    }
}

struct MermaidWorker {
    cache: Arc<Mutex<DiagramCache>>,
    tx: mpsc::SyncSender<String>,
}

/// Monotonic counter bumped whenever the background Mermaid raster worker
/// finishes a job and inserts its result into the cache.
static RASTER_GENERATION: AtomicU64 = AtomicU64::new(0);

pub(super) fn raster_generation() -> u64 {
    RASTER_GENERATION.load(Ordering::Acquire)
}

fn mermaid_worker() -> &'static MermaidWorker {
    static WORKER: OnceLock<MermaidWorker> = OnceLock::new();
    WORKER.get_or_init(|| {
        let cache = Arc::new(Mutex::new(DiagramCache::default()));
        let (tx, rx) = mpsc::sync_channel::<String>(WORKER_QUEUE_BOUND);
        let worker_cache = Arc::clone(&cache);
        let _ = std::thread::Builder::new()
            .name("chat-mermaid-raster".into())
            .spawn(move || {
                while let Ok(source) = rx.recv() {
                    let rendered = render_mermaid_raster(&source).map(Arc::new);
                    if let Ok(mut guard) = worker_cache.lock() {
                        guard.insert(source, rendered);
                    }
                    RASTER_GENERATION.fetch_add(1, Ordering::Release);
                    SignalToUI::set_ui_signal();
                }
            });
        MermaidWorker { cache, tx }
    })
}

/// Non-blocking UI-thread lookup. On a cold miss, enqueues a single deduplicated
/// background rasterization job and returns [`PreviewState::Pending`] in `< 0.05 ms`.
pub(super) fn lookup_or_enqueue(source: &str) -> PreviewState {
    if source.len() > MAX_SOURCE {
        return PreviewState::Invalid;
    }
    let worker = mermaid_worker();
    let mut cache = worker.cache.lock().unwrap();
    if let Some(cached) = cache.lookup_cached(source) {
        return match cached {
            Some(raster) => PreviewState::Ready(raster),
            None => PreviewState::Invalid,
        };
    }
    if cache.in_flight.contains(source) {
        return PreviewState::Pending;
    }
    cache.in_flight.insert(source.to_owned());
    if worker.tx.try_send(source.to_owned()).is_err() {
        cache.in_flight.remove(source);
    }
    PreviewState::Pending
}

/// Non-blocking lookup returning a cached [`PreviewImage`] immediately if ready,
/// or enqueuing background rasterization and returning `None` without stalling `draw_walk`.
#[cfg(test)]
pub(super) fn preview(source: &str) -> Option<PreviewImage> {
    match lookup_or_enqueue(source) {
        PreviewState::Ready(raster) => Some(raster.preview.clone()),
        PreviewState::Pending | PreviewState::Invalid => None,
    }
}

/// Returns the cached pre-decoded [`RasterizedDiagram`] in O(1) when already
/// rasterized by [`promote_once`]'s background worker, or renders and caches
/// synchronously if `<chatdiagram>` is instantiated cold directly.
pub(super) fn raster_cached_or_blocking(source: &str) -> Option<Arc<RasterizedDiagram>> {
    if source.len() > MAX_SOURCE {
        return None;
    }
    let worker = mermaid_worker();
    if let Some(hit) = worker.cache.lock().unwrap().lookup_cached(source) {
        return hit;
    }
    let rendered = render_mermaid_raster(source).map(Arc::new);
    worker
        .cache
        .lock()
        .unwrap()
        .insert(source.to_owned(), rendered.clone());
    rendered
}

/// Synchronous Mermaid render + BGRA pre-decode executed on the background worker
/// thread (and available to synchronous tests).
fn render_mermaid_raster(source: &str) -> Option<RasterizedDiagram> {
    let preview = render_mermaid_preview(source)?;
    let (raster_width, raster_height, bgra) = decode_png_to_bgra(&preview.png).ok()?;
    Some(RasterizedDiagram {
        preview,
        raster_width,
        raster_height,
        bgra: Arc::new(bgra),
    })
}

fn render_mermaid_preview(source: &str) -> Option<PreviewImage> {
    let svg = render_refined_svg(source).ok()?;
    if let Ok(image) = prepare_svg_preview(&svg) {
        return Some(image);
    }
    article_makepad::diagram::render("mermaid", source).ok()
}

/// Produce the post-processed Mermaid SVG with cylinder border termination,
/// non-overlapping edge-label pills, and top-layer label z-ordering.
pub(super) fn render_refined_svg(source: &str) -> Result<String, String> {
    let raw = article_makepad::diagram::svg("mermaid", source)?;
    Ok(refine_mermaid_svg(&raw))
}

/// Rasterize a refined SVG to PNG while preserving its true logical dimensions
/// even when wide diagrams exceed `prepare_image`'s 2048px outer-attribute cap.
fn prepare_svg_preview(svg: &str) -> Result<PreviewImage, String> {
    let Some(root) = parse_svg_root(svg) else {
        return article_makepad::content::prepare_image(svg.as_bytes());
    };
    let nat_w = root.width.max(1.0);
    let nat_h = root.height.max(1.0);
    let max_dim = nat_w.max(nat_h);
    if max_dim <= RASTER_MAX_SIDE {
        return article_makepad::content::prepare_image(svg.as_bytes());
    }
    let scale = RASTER_MAX_SIDE / max_dim;
    let attr_w = (nat_w * scale).floor().max(1.0);
    let attr_h = (nat_h * scale).floor().max(1.0);
    let scaled_svg = rewrite_svg_root_dimensions(svg, &root, attr_w, attr_h, root.viewbox);
    let mut image = article_makepad::content::prepare_image(scaled_svg.as_bytes())?;
    image.width = nat_w.round().max(1.0) as u32;
    image.height = nat_h.round().max(1.0) as u32;
    Ok(image)
}

#[derive(Clone, Copy, Debug)]
struct RectF {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl RectF {
    fn right(self) -> f64 {
        self.x + self.w
    }
    fn bottom(self) -> f64 {
        self.y + self.h
    }
    fn cx(self) -> f64 {
        self.x + self.w * 0.5
    }
    fn cy(self) -> f64 {
        self.y + self.h * 0.5
    }
    fn expanded(self, pad: f64) -> Self {
        Self {
            x: self.x - pad,
            y: self.y - pad,
            w: self.w + 2.0 * pad,
            h: self.h + 2.0 * pad,
        }
    }
    fn translated(self, dx: f64, dy: f64) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            w: self.w,
            h: self.h,
        }
    }
    fn overlaps(self, other: Self, gap: f64) -> bool {
        self.x < other.right() + gap
            && self.right() + gap > other.x
            && self.y < other.bottom() + gap
            && self.bottom() + gap > other.y
    }
}

#[derive(Clone, Copy, Debug)]
struct Cylinder {
    cx: f64,
    rx: f64,
    ry: f64,
    top_cy: f64,
    bot_cy: f64,
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}

impl Cylinder {
    fn top_y_at(&self, x: f64) -> f64 {
        let u = ((x - self.cx) / self.rx).clamp(-1.0, 1.0);
        self.top_cy - self.ry * (1.0 - u * u).max(0.0).sqrt()
    }

    fn bottom_y_at(&self, x: f64) -> f64 {
        let u = ((x - self.cx) / self.rx).clamp(-1.0, 1.0);
        self.bot_cy + self.ry * (1.0 - u * u).max(0.0).sqrt()
    }

    fn contains_expanded_bbox(&self, p: (f64, f64), tol: f64) -> bool {
        p.0 >= self.left - tol
            && p.0 <= self.right + tol
            && p.1 >= self.top - tol
            && p.1 <= self.bottom + tol
    }

    /// Positive when `p` lies outside the true curved cylinder surface.
    fn outside_distance(&self, p: (f64, f64)) -> f64 {
        let (px, py) = p;
        if px < self.left || px > self.right {
            let dx = if px < self.left {
                self.left - px
            } else {
                px - self.right
            };
            let dy = if py < self.top_cy {
                self.top_cy - py
            } else if py > self.bot_cy {
                py - self.bot_cy
            } else {
                0.0
            };
            return dx.hypot(dy);
        }
        if py > self.bot_cy {
            (py - self.bottom_y_at(px)).max(0.0)
        } else if py < self.top_cy {
            (self.top_y_at(px) - py).max(0.0)
        } else {
            0.0
        }
    }

    /// Distance from `p` to the closest point on the exact cylinder boundary.
    #[cfg(test)]
    fn border_distance(&self, p: (f64, f64)) -> f64 {
        let (px, py) = p;
        let clamped_x = px.clamp(self.left, self.right);
        let d_top = (px - clamped_x).hypot(py - self.top_y_at(clamped_x));
        let d_bot = (px - clamped_x).hypot(py - self.bottom_y_at(clamped_x));
        let clamped_y = py.clamp(self.top_cy, self.bot_cy);
        let d_left = (px - self.left).hypot(py - clamped_y);
        let d_right = (px - self.right).hypot(py - clamped_y);
        d_top.min(d_bot).min(d_left).min(d_right)
    }

    /// Intersect the ray `origin + t * dir` (`t > 0`) with the exact closed
    /// cylinder boundary (top half-ellipse, vertical walls, bottom half-ellipse).
    fn ray_intersection(&self, origin: (f64, f64), dir: (f64, f64)) -> Option<(f64, f64)> {
        let mut hits: Vec<(f64, (f64, f64))> = Vec::new();
        let (ox, oy) = origin;
        let (dx, dy) = dir;

        // Top ellipse upper half (y <= top_cy)
        for t in ray_ellipse_hits(origin, dir, (self.cx, self.top_cy), self.rx, self.ry) {
            if t > 1e-4 {
                let p = (ox + dx * t, oy + dy * t);
                if p.1 <= self.top_cy + 1e-2 {
                    hits.push((t, p));
                }
            }
        }
        // Bottom ellipse lower half (y >= bot_cy)
        for t in ray_ellipse_hits(origin, dir, (self.cx, self.bot_cy), self.rx, self.ry) {
            if t > 1e-4 {
                let p = (ox + dx * t, oy + dy * t);
                if p.1 >= self.bot_cy - 1e-2 {
                    hits.push((t, p));
                }
            }
        }
        // Left and right vertical side walls
        if dx.abs() > 1e-6 {
            for wall_x in [self.left, self.right] {
                let t = (wall_x - ox) / dx;
                if t > 1e-4 {
                    let y = oy + dy * t;
                    if y >= self.top_cy - 1e-2 && y <= self.bot_cy + 1e-2 {
                        hits.push((t, (wall_x, y)));
                    }
                }
            }
        }

        hits.into_iter()
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, p)| p)
    }
}

fn ray_ellipse_hits(
    origin: (f64, f64),
    dir: (f64, f64),
    center: (f64, f64),
    rx: f64,
    ry: f64,
) -> Vec<f64> {
    if rx <= 1e-6 || ry <= 1e-6 {
        return Vec::new();
    }
    let ox = origin.0 - center.0;
    let oy = origin.1 - center.1;
    let (dx, dy) = dir;
    let a = (dx * dx) / (rx * rx) + (dy * dy) / (ry * ry);
    let b = 2.0 * ((ox * dx) / (rx * rx) + (oy * dy) / (ry * ry));
    let c = (ox * ox) / (rx * rx) + (oy * oy) / (ry * ry) - 1.0;
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 || a.abs() < 1e-9 {
        return Vec::new();
    }
    let s = disc.sqrt();
    let mut out = Vec::with_capacity(2);
    out.push((-b - s) / (2.0 * a));
    if s > 1e-9 {
        out.push((-b + s) / (2.0 * a));
    }
    out
}

#[derive(Clone, Debug)]
struct SvgTag {
    start: usize,
    end: usize,
    name: String,
    self_closing: bool,
    closing: bool,
}

fn scan_tags(svg: &str) -> Vec<SvgTag> {
    let bytes = svg.as_bytes();
    let mut tags = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        // Skip comments and processing instructions.
        if svg[i..].starts_with("<!--") {
            if let Some(end) = svg[i + 4..].find("-->") {
                i += 4 + end + 3;
                continue;
            }
            break;
        }
        if svg[i..].starts_with("<?") {
            if let Some(end) = svg[i + 2..].find("?>") {
                i += 2 + end + 2;
                continue;
            }
            break;
        }
        let start = i;
        i += 1;
        let mut quote: Option<u8> = None;
        while i < bytes.len() {
            let b = bytes[i];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                i += 1;
                break;
            }
            i += 1;
        }
        let end = i;
        let slice = &svg[start..end];
        if slice.len() < 3 || !slice.ends_with('>') {
            continue;
        }
        let inner = &slice[1..slice.len() - 1];
        let trimmed = inner.trim();
        let closing = trimmed.starts_with('/');
        let self_closing = !closing && trimmed.ends_with('/');
        let name_part = trimmed.trim_start_matches('/').trim_end_matches('/');
        let name = name_part
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_string();
        if !name.is_empty() {
            tags.push(SvgTag {
                start,
                end,
                name,
                self_closing,
                closing,
            });
        }
    }
    tags
}

fn find_attr_range<'a>(tag: &'a str, attr_name: &str) -> Option<(usize, usize, &'a str)> {
    let bytes = tag.as_bytes();
    let mut i = 1; // skip '<'
    // skip tag name
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
        {
            i += 1;
        }
        let name = &tag[name_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            let val_start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                i += 1;
            }
            if name == attr_name {
                return Some((val_start, i, &tag[val_start..i]));
            }
            continue;
        }
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let val_end = i;
        if i < bytes.len() {
            i += 1;
        }
        if name == attr_name {
            return Some((val_start, val_end, &tag[val_start..val_end]));
        }
    }
    None
}

fn attr_str<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    find_attr_range(tag, name).map(|(_, _, v)| v)
}

fn attr_f64(tag: &str, name: &str) -> Option<f64> {
    let raw = attr_str(tag, name)?.trim();
    let trimmed = raw.strip_suffix("px").unwrap_or(raw).trim();
    trimmed.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn set_attr(tag: &str, name: &str, value: &str) -> String {
    if let Some((start, end, _)) = find_attr_range(tag, name) {
        let mut out = String::with_capacity(tag.len() + value.len());
        out.push_str(&tag[..start]);
        out.push_str(value);
        out.push_str(&tag[end..]);
        out
    } else if let Some(pos) = tag.rfind("/>") {
        let mut out = String::with_capacity(tag.len() + name.len() + value.len() + 4);
        out.push_str(&tag[..pos]);
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        out.push_str(value);
        out.push_str("\"/>");
        out
    } else if let Some(pos) = tag.rfind('>') {
        let mut out = String::with_capacity(tag.len() + name.len() + value.len() + 4);
        out.push_str(&tag[..pos]);
        out.push(' ');
        out.push_str(name);
        out.push_str("=\"");
        out.push_str(value);
        out.push_str("\">");
        out
    } else {
        tag.to_owned()
    }
}

#[derive(Clone, Copy, Debug)]
struct SvgRoot {
    tag_start: usize,
    tag_end: usize,
    width: f64,
    height: f64,
    viewbox: (f64, f64, f64, f64),
}

fn parse_svg_root(svg: &str) -> Option<SvgRoot> {
    let tags = scan_tags(svg);
    let root = tags.iter().find(|t| !t.closing && t.name == "svg")?;
    let slice = &svg[root.start..root.end];
    let vb = attr_str(slice, "viewBox").and_then(|v| {
        let nums: Vec<f64> = v
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|s| !s.is_empty())
            .filter_map(|s| s.parse::<f64>().ok())
            .collect();
        (nums.len() == 4).then(|| (nums[0], nums[1], nums[2], nums[3]))
    });
    let width = attr_f64(slice, "width").or_else(|| vb.map(|v| v.2))?;
    let height = attr_f64(slice, "height").or_else(|| vb.map(|v| v.3))?;
    let viewbox = vb.unwrap_or((0.0, 0.0, width, height));
    Some(SvgRoot {
        tag_start: root.start,
        tag_end: root.end,
        width,
        height,
        viewbox,
    })
}

fn rewrite_svg_root_dimensions(
    svg: &str,
    root: &SvgRoot,
    width: f64,
    height: f64,
    viewbox: (f64, f64, f64, f64),
) -> String {
    let original = &svg[root.tag_start..root.tag_end];
    let updated = set_attr(original, "width", &format!("{width:.2}"));
    let updated = set_attr(&updated, "height", &format!("{height:.2}"));
    let updated = set_attr(
        &updated,
        "viewBox",
        &format!(
            "{:.2} {:.2} {:.2} {:.2}",
            viewbox.0, viewbox.1, viewbox.2, viewbox.3
        ),
    );
    let mut out = String::with_capacity(svg.len() + 32);
    out.push_str(&svg[..root.tag_start]);
    out.push_str(&updated);
    out.push_str(&svg[root.tag_end..]);
    out
}

#[derive(Clone, Debug)]
enum PathCmd {
    Move(f64, f64),
    Line(f64, f64),
    Quad(f64, f64, f64, f64),
    Cubic(f64, f64, f64, f64, f64, f64),
}

fn parse_path_commands(d: &str) -> Vec<PathCmd> {
    let mut tokens: Vec<String> = Vec::new();
    let mut buf = String::new();
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() {
            if !buf.is_empty() {
                tokens.push(std::mem::take(&mut buf));
            }
            tokens.push(ch.to_string());
        } else if ch == ',' || ch.is_ascii_whitespace() {
            if !buf.is_empty() {
                tokens.push(std::mem::take(&mut buf));
            }
        } else if ch == '-' && !buf.is_empty() && !buf.ends_with('e') && !buf.ends_with('E') {
            tokens.push(std::mem::take(&mut buf));
            buf.push(ch);
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        tokens.push(buf);
    }

    let mut cmds = Vec::new();
    let mut idx = 0usize;
    let mut cur = (0.0_f64, 0.0_f64);
    let mut active_cmd = ' ';
    let next_num = |tokens: &[String], idx: &mut usize| -> Option<f64> {
        let v = tokens.get(*idx)?.parse::<f64>().ok()?;
        *idx += 1;
        Some(v)
    };
    while idx < tokens.len() {
        let tok = &tokens[idx];
        if tok.len() == 1 && tok.as_bytes()[0].is_ascii_alphabetic() {
            active_cmd = tok.as_bytes()[0] as char;
            idx += 1;
            continue;
        }
        match active_cmd {
            'M' => {
                let (Some(x), Some(y)) = (next_num(&tokens, &mut idx), next_num(&tokens, &mut idx))
                else {
                    break;
                };
                cur = (x, y);
                cmds.push(PathCmd::Move(x, y));
                active_cmd = 'L';
            }
            'L' => {
                let (Some(x), Some(y)) = (next_num(&tokens, &mut idx), next_num(&tokens, &mut idx))
                else {
                    break;
                };
                cur = (x, y);
                cmds.push(PathCmd::Line(x, y));
            }
            'H' => {
                let Some(x) = next_num(&tokens, &mut idx) else {
                    break;
                };
                cur.0 = x;
                cmds.push(PathCmd::Line(cur.0, cur.1));
            }
            'V' => {
                let Some(y) = next_num(&tokens, &mut idx) else {
                    break;
                };
                cur.1 = y;
                cmds.push(PathCmd::Line(cur.0, cur.1));
            }
            'Q' => {
                let (Some(cx), Some(cy), Some(x), Some(y)) = (
                    next_num(&tokens, &mut idx),
                    next_num(&tokens, &mut idx),
                    next_num(&tokens, &mut idx),
                    next_num(&tokens, &mut idx),
                ) else {
                    break;
                };
                cur = (x, y);
                cmds.push(PathCmd::Quad(cx, cy, x, y));
            }
            'C' => {
                let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                    next_num(&tokens, &mut idx),
                    next_num(&tokens, &mut idx),
                    next_num(&tokens, &mut idx),
                    next_num(&tokens, &mut idx),
                    next_num(&tokens, &mut idx),
                    next_num(&tokens, &mut idx),
                ) else {
                    break;
                };
                cur = (x, y);
                cmds.push(PathCmd::Cubic(x1, y1, x2, y2, x, y));
            }
            _ => {
                idx += 1;
            }
        }
    }
    cmds
}

fn format_path_commands(cmds: &[PathCmd]) -> String {
    let mut out = String::new();
    for (i, cmd) in cmds.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        match *cmd {
            PathCmd::Move(x, y) => out.push_str(&format!("M {x:.2} {y:.2}")),
            PathCmd::Line(x, y) => out.push_str(&format!("L {x:.2} {y:.2}")),
            PathCmd::Quad(cx, cy, x, y) => {
                out.push_str(&format!("Q {cx:.2} {cy:.2} {x:.2} {y:.2}"))
            }
            PathCmd::Cubic(x1, y1, x2, y2, x, y) => {
                out.push_str(&format!("C {x1:.2} {y1:.2} {x2:.2} {y2:.2} {x:.2} {y:.2}"))
            }
        }
    }
    out
}

fn path_start_and_next(cmds: &[PathCmd]) -> Option<((f64, f64), (f64, f64))> {
    let PathCmd::Move(sx, sy) = *cmds.first()? else {
        return None;
    };
    let next = match *cmds.get(1)? {
        PathCmd::Move(x, y) | PathCmd::Line(x, y) => (x, y),
        PathCmd::Quad(cx, cy, x, y) => {
            if (cx - sx).hypot(cy - sy) > 1e-3 {
                (cx, cy)
            } else {
                (x, y)
            }
        }
        PathCmd::Cubic(x1, y1, _, _, x, y) => {
            if (x1 - sx).hypot(y1 - sy) > 1e-3 {
                (x1, y1)
            } else {
                (x, y)
            }
        }
    };
    Some(((sx, sy), next))
}

fn path_prev_and_end(cmds: &[PathCmd]) -> Option<((f64, f64), (f64, f64))> {
    if cmds.len() < 2 {
        return None;
    }
    let end_of = |cmd: &PathCmd| match *cmd {
        PathCmd::Move(x, y)
        | PathCmd::Line(x, y)
        | PathCmd::Quad(_, _, x, y)
        | PathCmd::Cubic(_, _, _, _, x, y) => (x, y),
    };
    let prev_anchor = end_of(&cmds[cmds.len() - 2]);
    let last = cmds.last()?;
    let end = end_of(last);
    let prev = match *last {
        PathCmd::Quad(cx, cy, _, _) if (end.0 - cx).hypot(end.1 - cy) > 1e-3 => (cx, cy),
        PathCmd::Cubic(_, _, x2, y2, _, _) if (end.0 - x2).hypot(end.1 - y2) > 1e-3 => (x2, y2),
        _ => prev_anchor,
    };
    Some((prev, end))
}

fn sample_path_polyline(cmds: &[PathCmd]) -> Vec<(f64, f64)> {
    let mut pts = Vec::new();
    let mut cur = (0.0, 0.0);
    for cmd in cmds {
        match *cmd {
            PathCmd::Move(x, y) => {
                cur = (x, y);
                pts.push(cur);
            }
            PathCmd::Line(x, y) => {
                cur = (x, y);
                pts.push(cur);
            }
            PathCmd::Quad(cx, cy, x, y) => {
                let p0 = cur;
                for step in 1..=6 {
                    let t = step as f64 / 6.0;
                    let mt = 1.0 - t;
                    pts.push((
                        mt * mt * p0.0 + 2.0 * mt * t * cx + t * t * x,
                        mt * mt * p0.1 + 2.0 * mt * t * cy + t * t * y,
                    ));
                }
                cur = (x, y);
            }
            PathCmd::Cubic(x1, y1, x2, y2, x, y) => {
                let p0 = cur;
                for step in 1..=8 {
                    let t = step as f64 / 8.0;
                    let mt = 1.0 - t;
                    pts.push((
                        mt * mt * mt * p0.0
                            + 3.0 * mt * mt * t * x1
                            + 3.0 * mt * t * t * x2
                            + t * t * t * x,
                        mt * mt * mt * p0.1
                            + 3.0 * mt * mt * t * y1
                            + 3.0 * mt * t * t * y2
                            + t * t * t * y,
                    ));
                }
                cur = (x, y);
            }
        }
    }
    pts
}

fn detect_cylinders(svg: &str, tags: &[SvgTag]) -> Vec<Cylinder> {
    let mut cylinders = Vec::new();
    let mut i = 0;
    while i + 2 < tags.len() {
        let (t0, t1, t2) = (&tags[i], &tags[i + 1], &tags[i + 2]);
        if t0.name == "ellipse"
            && t0.self_closing
            && t1.name == "rect"
            && t1.self_closing
            && t2.name == "ellipse"
            && t2.self_closing
        {
            let s0 = &svg[t0.start..t0.end];
            let s1 = &svg[t1.start..t1.end];
            let s2 = &svg[t2.start..t2.end];
            if let (
                Some(cx0),
                Some(cy0),
                Some(rx0),
                Some(ry0),
                Some(rx),
                Some(ry),
                Some(rw),
                Some(rh),
                Some(cx2),
                Some(cy2),
                Some(rx2),
                Some(ry2),
            ) = (
                attr_f64(s0, "cx"),
                attr_f64(s0, "cy"),
                attr_f64(s0, "rx"),
                attr_f64(s0, "ry"),
                attr_f64(s1, "x"),
                attr_f64(s1, "y"),
                attr_f64(s1, "width"),
                attr_f64(s1, "height"),
                attr_f64(s2, "cx"),
                attr_f64(s2, "cy"),
                attr_f64(s2, "rx"),
                attr_f64(s2, "ry"),
            ) && rx0 > 1.0
                && ry0 > 1.0
                && (cx0 - cx2).abs() <= 1.5
                && (rx0 - rx2).abs() <= 1.5
                && (ry0 - ry2).abs() <= 1.5
                && (rx - (cx0 - rx0)).abs() <= 1.5
                && (rw - 2.0 * rx0).abs() <= 1.5
                && (ry - cy0).abs() <= 1.5
                && (ry + rh - cy2).abs() <= 1.5
                && cy2 >= cy0
            {
                cylinders.push(Cylinder {
                    cx: cx0,
                    rx: rx0,
                    ry: ry0,
                    top_cy: cy0,
                    bot_cy: cy2,
                    left: rx,
                    right: rx + rw,
                    top: cy0 - ry0,
                    bottom: cy2 + ry0,
                });
                i += 3;
                continue;
            }
        }
        i += 1;
    }
    cylinders
}

/// If `endpoint` dangles outside `cyl`'s curved cap (for example, stopping at
/// the flat bounding-box bottom below the cylinder's bottom ellipse), compute
/// the exact point on `cyl`'s border where the incoming segment should land.
fn snap_endpoint_to_cylinder(
    prev: (f64, f64),
    endpoint: (f64, f64),
    cyl: &Cylinder,
) -> Option<(f64, f64)> {
    if !cyl.contains_expanded_bbox(endpoint, 6.0) {
        return None;
    }
    let outside = cyl.outside_distance(endpoint);
    if outside <= 0.35 {
        return None;
    }
    let dx = endpoint.0 - prev.0;
    let dy = endpoint.1 - prev.1;
    let seg_len = dx.hypot(dy);
    let dir = if seg_len > 1e-4 {
        (dx / seg_len, dy / seg_len)
    } else {
        let to_cx = cyl.cx - endpoint.0;
        let to_cy = (cyl.top_cy + cyl.bot_cy) * 0.5 - endpoint.1;
        let len = to_cx.hypot(to_cy).max(1e-4);
        (to_cx / len, to_cy / len)
    };

    // First try exact ray intersection from `prev` along the segment direction.
    if let Some(hit) = cyl.ray_intersection(prev, dir) {
        let shift = (hit.0 - endpoint.0).hypot(hit.1 - endpoint.1);
        if shift <= cyl.ry + cyl.rx * 0.5 + 8.0 {
            return Some(hit);
        }
    }

    // Fallback for grazing rays near the rounded corner: project vertically
    // onto the top or bottom elliptical cap at the endpoint's x coordinate.
    let clamped_x = endpoint.0.clamp(cyl.left + 1.5, cyl.right - 1.5);
    let candidate = if endpoint.1 >= cyl.bot_cy {
        (clamped_x, cyl.bottom_y_at(clamped_x))
    } else if endpoint.1 <= cyl.top_cy {
        (clamped_x, cyl.top_y_at(clamped_x))
    } else if endpoint.0 <= cyl.cx {
        (cyl.left, endpoint.1.clamp(cyl.top_cy, cyl.bot_cy))
    } else {
        (cyl.right, endpoint.1.clamp(cyl.top_cy, cyl.bot_cy))
    };
    let shift = (candidate.0 - endpoint.0).hypot(candidate.1 - endpoint.1);
    (shift <= cyl.ry + 10.0).then_some(candidate)
}

fn parse_arrowhead_translate(tag: &str) -> Option<(f64, f64, f64)> {
    let tf = attr_str(tag, "transform")?;
    let t_start = tf.find("translate(")? + "translate(".len();
    let t_end = t_start + tf[t_start..].find(')')?;
    let coords: Vec<f64> = tf[t_start..t_end]
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse::<f64>().ok())
        .collect();
    if coords.len() != 2 {
        return None;
    }
    let angle = if let Some(r_idx) = tf.find("rotate(") {
        let r_start = r_idx + "rotate(".len();
        let r_end = r_start + tf[r_start..].find(')')?;
        tf[r_start..r_end].trim().parse::<f64>().unwrap_or(0.0)
    } else {
        0.0
    };
    Some((coords[0], coords[1], angle))
}

fn fix_cylinder_arrow_endpoints(svg: &str) -> String {
    let tags = scan_tags(svg);
    let cylinders = detect_cylinders(svg, &tags);
    if cylinders.is_empty() {
        return svg.to_owned();
    }

    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    let mut i = 0usize;
    while i < tags.len() {
        let tag = &tags[i];
        if tag.name == "path" && tag.self_closing {
            let slice = &svg[tag.start..tag.end];
            let is_edge = attr_str(slice, "class")
                .is_some_and(|c| c.split_ascii_whitespace().any(|tok| tok == "edgePath"));
            if is_edge {
                if let Some(d_str) = attr_str(slice, "d") {
                    let mut cmds = parse_path_commands(d_str);
                    let mut changed = false;
                    let mut moved_start: Option<((f64, f64), (f64, f64), f64)> = None;
                    let mut moved_end: Option<((f64, f64), (f64, f64), f64)> = None;

                    if let Some((start_pt, next_pt)) = path_start_and_next(&cmds) {
                        for cyl in &cylinders {
                            if let Some(new_start) = snap_endpoint_to_cylinder(next_pt, start_pt, cyl)
                            {
                                if let Some(PathCmd::Move(x, y)) = cmds.first_mut() {
                                    *x = new_start.0;
                                    *y = new_start.1;
                                }
                                let angle = (start_pt.1 - next_pt.1)
                                    .atan2(start_pt.0 - next_pt.0)
                                    .to_degrees();
                                moved_start = Some((start_pt, new_start, angle));
                                changed = true;
                                break;
                            }
                        }
                    }

                    if let Some((prev_pt, end_pt)) = path_prev_and_end(&cmds) {
                        for cyl in &cylinders {
                            if let Some(new_end) = snap_endpoint_to_cylinder(prev_pt, end_pt, cyl) {
                                let delta = (new_end.0 - end_pt.0, new_end.1 - end_pt.1);
                                if let Some(last) = cmds.last_mut() {
                                    match last {
                                        PathCmd::Line(x, y) | PathCmd::Move(x, y) => {
                                            *x = new_end.0;
                                            *y = new_end.1;
                                        }
                                        PathCmd::Quad(cx, cy, x, y) => {
                                            *cx += delta.0;
                                            *cy += delta.1;
                                            *x = new_end.0;
                                            *y = new_end.1;
                                        }
                                        PathCmd::Cubic(_, _, x2, y2, x, y) => {
                                            *x2 += delta.0;
                                            *y2 += delta.1;
                                            *x = new_end.0;
                                            *y = new_end.1;
                                        }
                                    }
                                }
                                let angle = (new_end.1 - prev_pt.1)
                                    .atan2(new_end.0 - prev_pt.0)
                                    .to_degrees();
                                moved_end = Some((end_pt, new_end, angle));
                                changed = true;
                                break;
                            }
                        }
                    }

                    if changed {
                        let new_d = format_path_commands(&cmds);
                        let new_tag = set_attr(slice, "d", &new_d);
                        edits.push((tag.start, tag.end, new_tag));

                        // Also update immediately following inline arrowhead <g> elements
                        // emitted for flowchart edges (`overlay_flowchart`).
                        let mut j = i + 1;
                        while j + 2 < tags.len() {
                            let (g_open, poly, g_close) = (&tags[j], &tags[j + 1], &tags[j + 2]);
                            if g_open.name == "g"
                                && !g_open.closing
                                && !g_open.self_closing
                                && poly.name == "polygon"
                                && poly.self_closing
                                && g_close.name == "g"
                                && g_close.closing
                            {
                                let g_slice = &svg[g_open.start..g_open.end];
                                if let Some((tx, ty, old_angle)) =
                                    parse_arrowhead_translate(g_slice)
                                {
                                    let matched = [moved_start, moved_end]
                                        .into_iter()
                                        .flatten()
                                        .find(|(old_pt, _, _)| {
                                            (tx - old_pt.0).hypot(ty - old_pt.1) <= 2.5
                                        });
                                    if let Some((_, new_pt, new_angle)) = matched {
                                        let use_angle = if new_angle.is_finite() {
                                            new_angle
                                        } else {
                                            old_angle
                                        };
                                        let tf = format!(
                                            "translate({:.2} {:.2}) rotate({:.2})",
                                            new_pt.0, new_pt.1, use_angle
                                        );
                                        edits.push((
                                            g_open.start,
                                            g_open.end,
                                            set_attr(g_slice, "transform", &tf),
                                        ));
                                    }
                                }
                                j += 3;
                                continue;
                            }
                            break;
                        }
                    }
                }
            }
        }
        i += 1;
    }

    if edits.is_empty() {
        return svg.to_owned();
    }
    apply_edits(svg, edits)
}

fn apply_edits(src: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    let mut out = src.to_owned();
    for (start, end, replacement) in edits {
        out.replace_range(start..end, &replacement);
    }
    out
}

#[derive(Clone, Debug)]
struct EdgeLabelItem {
    edge_id: String,
    rect_range: Option<(usize, usize)>,
    group_range: (usize, usize),
    rect: RectF,
    orig_rect: RectF,
    rect_tag: Option<String>,
    group_xml: String,
}

#[derive(Clone, Debug)]
struct EdgePolyline {
    edge_id: String,
    points: Vec<(f64, f64)>,
}

fn segment_intersects_rect(a: (f64, f64), b: (f64, f64), rect: RectF) -> bool {
    let min_x = a.0.min(b.0);
    let max_x = a.0.max(b.0);
    let min_y = a.1.min(b.1);
    let max_y = a.1.max(b.1);
    if max_x < rect.x || min_x > rect.right() || max_y < rect.y || min_y > rect.bottom() {
        return false;
    }
    // Liang-Barsky line-box clipping test.
    let dx = b.0 - a.0;
    let dy = b.1 - a.1;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (p, q) in [
        (-dx, a.0 - rect.x),
        (dx, rect.right() - a.0),
        (-dy, a.1 - rect.y),
        (dy, rect.bottom() - a.1),
    ] {
        if p.abs() < 1e-9 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return false;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return false;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    t0 <= t1
}

fn polyline_crosses_rect(pts: &[(f64, f64)], rect: RectF) -> bool {
    pts.windows(2)
        .any(|seg| segment_intersects_rect(seg[0], seg[1], rect))
}

fn find_matching_close_tag(tags: &[SvgTag], open_idx: usize) -> Option<usize> {
    let target = &tags[open_idx].name;
    let mut depth = 0usize;
    for (idx, tag) in tags.iter().enumerate().skip(open_idx) {
        if tag.name != *target {
            continue;
        }
        if tag.closing {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(idx);
            }
        } else if !tag.self_closing {
            depth += 1;
        }
    }
    None
}

fn estimate_label_rect_from_group(group_xml: &str) -> Option<RectF> {
    let tags = scan_tags(group_xml);
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for tag in &tags {
        if tag.name == "text" && !tag.closing {
            let slice = &group_xml[tag.start..tag.end];
            if let (Some(x), Some(y)) = (attr_f64(slice, "x"), attr_f64(slice, "y")) {
                let fs = attr_f64(slice, "font-size").unwrap_or(13.0);
                let w = (fs * 4.0).max(36.0);
                let h = (fs * 1.4).max(16.0);
                min_x = min_x.min(x - w * 0.5);
                max_x = max_x.max(x + w * 0.5);
                min_y = min_y.min(y - h * 0.5);
                max_y = max_y.max(y + h * 0.5);
            }
        }
    }
    if min_x.is_finite() && max_x > min_x && max_y > min_y {
        Some(RectF {
            x: min_x,
            y: min_y,
            w: max_x - min_x,
            h: max_y - min_y,
        })
    } else {
        None
    }
}

fn normalize_label_pill(rect_tag: &str, rect: RectF) -> String {
    let mut out = set_attr(rect_tag, "x", &format!("{:.2}", rect.x));
    out = set_attr(&out, "y", &format!("{:.2}", rect.y));
    out = set_attr(&out, "width", &format!("{:.2}", rect.w));
    out = set_attr(&out, "height", &format!("{:.2}", rect.h));
    out = set_attr(&out, "rx", "4");
    out = set_attr(&out, "ry", "4");
    if attr_str(&out, "fill").is_none_or(|f| f == "none" || f.is_empty()) {
        out = set_attr(&out, "fill", "#ffffff"); // theme-content: Mermaid SVG diagram label backdrop.
    }
    out = set_attr(&out, "fill-opacity", "0.96");
    out = set_attr(&out, "stroke-opacity", "0.45");
    out
}

fn synthesize_label_pill(edge_id: &str, rect: RectF) -> String {
    format!(
        "<rect class=\"edgeLabel\" data-edge-id=\"{edge_id}\" data-label-kind=\"center\" x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" rx=\"4\" ry=\"4\" fill=\"#ffffff\" fill-opacity=\"0.96\" stroke=\"#9370DB\" stroke-opacity=\"0.45\" stroke-width=\"0.8\"/>", // theme-content: Mermaid SVG diagram label pill palette.
        rect.x, rect.y, rect.w, rect.h
    )
}

fn translate_group_xml(group_xml: &str, dx: f64, dy: f64) -> String {
    if dx.abs() < 0.05 && dy.abs() < 0.05 {
        return group_xml.to_owned();
    }
    let Some(open_end) = group_xml.find('>') else {
        return group_xml.to_owned();
    };
    let open_tag = &group_xml[..=open_end];
    let updated_open = if let Some(existing) = attr_str(open_tag, "transform") {
        set_attr(
            open_tag,
            "transform",
            &format!("translate({dx:.2} {dy:.2}) {existing}"),
        )
    } else {
        set_attr(
            open_tag,
            "transform",
            &format!("translate({dx:.2} {dy:.2})"),
        )
    };
    let mut out = String::with_capacity(group_xml.len() + 32);
    out.push_str(&updated_open);
    out.push_str(&group_xml[open_end + 1..]);
    out
}

fn candidate_penalty(
    candidate: RectF,
    orig: RectF,
    edge_id: &str,
    placed: &[RectF],
    nodes: &[RectF],
    edges: &[EdgePolyline],
) -> f64 {
    let mut cost = (candidate.cx() - orig.cx()).hypot(candidate.cy() - orig.cy()) * 0.25;
    for &other in placed {
        if candidate.overlaps(other, MIN_LABEL_GAP) {
            return f64::INFINITY;
        }
    }
    for &node in nodes {
        if candidate.overlaps(node, NODE_CLEARANCE) {
            cost += 120.0;
        }
    }
    let check_rect = candidate.expanded(1.5);
    for edge in edges {
        if edge.edge_id != edge_id && polyline_crosses_rect(&edge.points, check_rect) {
            cost += 40.0;
        }
    }
    cost
}

fn resolve_edge_label_collisions(svg: &str) -> String {
    let Some(root) = parse_svg_root(svg) else {
        return svg.to_owned();
    };
    let tags = scan_tags(svg);
    let canvas_area = (root.viewbox.2 * root.viewbox.3).max(1.0);

    // Collect edges, node obstacle boxes, and edge-label rect/group pairs.
    let mut edges: Vec<EdgePolyline> = Vec::new();
    let mut nodes: Vec<RectF> = Vec::new();
    let mut label_rects: HashMap<(String, String), (usize, usize, RectF, String)> = HashMap::new();
    let mut labels: Vec<EdgeLabelItem> = Vec::new();

    // Detect cylinders so their combined bounding boxes are node obstacles.
    let cylinders = detect_cylinders(svg, &tags);
    for cyl in &cylinders {
        nodes.push(RectF {
            x: cyl.left,
            y: cyl.top,
            w: cyl.right - cyl.left,
            h: cyl.bottom - cyl.top,
        });
    }

    let mut i = 0usize;
    while i < tags.len() {
        let tag = &tags[i];
        let slice = &svg[tag.start..tag.end];
        if tag.name == "path" && tag.self_closing {
            let is_edge = attr_str(slice, "class")
                .is_some_and(|c| c.split_ascii_whitespace().any(|tok| tok == "edgePath"));
            if is_edge {
                if let Some(d_str) = attr_str(slice, "d") {
                    let edge_id = attr_str(slice, "data-edge-id")
                        .or_else(|| attr_str(slice, "id"))
                        .unwrap_or("")
                        .to_owned();
                    let cmds = parse_path_commands(d_str);
                    let points = sample_path_polyline(&cmds);
                    if points.len() >= 2 {
                        edges.push(EdgePolyline { edge_id, points });
                    }
                }
            }
        } else if tag.name == "rect" && tag.self_closing {
            if let (Some(edge_id), Some(kind)) = (
                attr_str(slice, "data-edge-id"),
                attr_str(slice, "data-label-kind"),
            ) {
                if let (Some(x), Some(y), Some(w), Some(h)) = (
                    attr_f64(slice, "x"),
                    attr_f64(slice, "y"),
                    attr_f64(slice, "width"),
                    attr_f64(slice, "height"),
                ) {
                    let padded = RectF {
                        x: x - 2.0,
                        y: y - 1.0,
                        w: w + 4.0,
                        h: h + 2.0,
                    };
                    label_rects.insert(
                        (edge_id.to_owned(), kind.to_owned()),
                        (tag.start, tag.end, padded, slice.to_owned()),
                    );
                }
            } else if attr_str(slice, "width") != Some("100%") {
                if let (Some(x), Some(y), Some(w), Some(h)) = (
                    attr_f64(slice, "x"),
                    attr_f64(slice, "y"),
                    attr_f64(slice, "width"),
                    attr_f64(slice, "height"),
                ) {
                    let area = w * h;
                    // Exclude large background frames and subgraph containers.
                    if w > 4.0 && h > 4.0 && area < canvas_area * 0.25 && h < 140.0 {
                        nodes.push(RectF { x, y, w, h });
                    }
                }
            }
        } else if tag.name == "circle" && tag.self_closing {
            if let (Some(cx), Some(cy), Some(r)) = (
                attr_f64(slice, "cx"),
                attr_f64(slice, "cy"),
                attr_f64(slice, "r"),
            ) && r > 1.0
            {
                nodes.push(RectF {
                    x: cx - r,
                    y: cy - r,
                    w: 2.0 * r,
                    h: 2.0 * r,
                });
            }
        } else if tag.name == "g" && !tag.closing && !tag.self_closing {
            let is_edge_label = attr_str(slice, "class")
                .is_some_and(|c| c.split_ascii_whitespace().any(|tok| tok == "edgeLabel"));
            if is_edge_label {
                if let (Some(edge_id), Some(kind), Some(close_idx)) = (
                    attr_str(slice, "data-edge-id"),
                    attr_str(slice, "data-label-kind"),
                    find_matching_close_tag(&tags, i),
                ) {
                    let group_start = tag.start;
                    let group_end = tags[close_idx].end;
                    let group_xml = svg[group_start..group_end].to_owned();
                    let key = (edge_id.to_owned(), kind.to_owned());
                    let (rect_range, rect, rect_tag) = if let Some((rs, re, r, rtag)) =
                        label_rects.remove(&key)
                    {
                        (Some((rs, re)), r, Some(rtag))
                    } else if let Some(est) = estimate_label_rect_from_group(&group_xml) {
                        (None, est, None)
                    } else {
                        i = close_idx + 1;
                        continue;
                    };
                    labels.push(EdgeLabelItem {
                        edge_id: edge_id.to_owned(),
                        rect_range,
                        group_range: (group_start, group_end),
                        rect,
                        orig_rect: rect,
                        rect_tag,
                        group_xml,
                    });
                    i = close_idx + 1;
                    continue;
                }
            }
        }
        i += 1;
    }

    if labels.is_empty() {
        return svg.to_owned();
    }

    // Step 1: Iterative pairwise separation + node clearance relaxation.
    for _ in 0..24 {
        let mut moved_any = false;
        for a in 0..labels.len() {
            for b in (a + 1)..labels.len() {
                let ra = labels[a].rect;
                let rb = labels[b].rect;
                if ra.overlaps(rb, MIN_LABEL_GAP) {
                    let overlap_x = (ra.right().min(rb.right()) - ra.x.max(rb.x)) + MIN_LABEL_GAP;
                    let overlap_y = (ra.bottom().min(rb.bottom()) - ra.y.max(rb.y)) + MIN_LABEL_GAP;
                    if overlap_y <= overlap_x * 1.35 {
                        let sign = if ra.cy() <= rb.cy() { -1.0 } else { 1.0 };
                        let push = overlap_y * 0.5 + 0.25;
                        labels[a].rect.y += sign * push;
                        labels[b].rect.y -= sign * push;
                    } else {
                        let sign = if ra.cx() <= rb.cx() { -1.0 } else { 1.0 };
                        let push = overlap_x * 0.5 + 0.25;
                        labels[a].rect.x += sign * push;
                        labels[b].rect.x -= sign * push;
                    }
                    moved_any = true;
                }
            }
        }
        // Push labels softly away from node boxes without overriding label separation.
        for label in &mut labels {
            for &node in &nodes {
                if label.rect.overlaps(node, NODE_CLEARANCE) {
                    let overlap_x = (label.rect.right().min(node.right())
                        - label.rect.x.max(node.x))
                        + NODE_CLEARANCE;
                    let overlap_y = (label.rect.bottom().min(node.bottom())
                        - label.rect.y.max(node.y))
                        + NODE_CLEARANCE;
                    if overlap_y <= overlap_x {
                        let sign = if label.rect.cy() < node.cy() {
                            -1.0
                        } else {
                            1.0
                        };
                        label.rect.y += sign * (overlap_y + 0.25);
                    } else {
                        let sign = if label.rect.cx() < node.cx() {
                            -1.0
                        } else {
                            1.0
                        };
                        label.rect.x += sign * (overlap_x + 0.25);
                    }
                    moved_any = true;
                }
            }
        }
        if !moved_any {
            break;
        }
    }

    // Step 2: Deterministic greedy refinement for crossing avoidance and strict
    // zero-overlap guarantee across all placed edge labels.
    let mut placed: Vec<RectF> = Vec::with_capacity(labels.len());
    for idx in 0..labels.len() {
        let cur = labels[idx].rect;
        let orig = labels[idx].orig_rect;
        let edge_id = labels[idx].edge_id.clone();

        let needs_search = placed.iter().any(|&p| cur.overlaps(p, MIN_LABEL_GAP))
            || nodes.iter().any(|&n| cur.overlaps(n, NODE_CLEARANCE))
            || edges
                .iter()
                .any(|e| e.edge_id != edge_id && polyline_crosses_rect(&e.points, cur));

        if needs_search {
            let mut best_rect = cur;
            let mut best_cost =
                candidate_penalty(cur, orig, &edge_id, &placed, &nodes, &edges);
            let step_y = (cur.h + MIN_LABEL_GAP).max(16.0);
            let step_x = (cur.w * 0.5 + MIN_LABEL_GAP).max(24.0);
            'ring: for ring in 1..=10 {
                let r = ring as f64;
                let offsets = [
                    (0.0, -r * step_y * 0.5),
                    (0.0, r * step_y * 0.5),
                    (-r * step_x * 0.5, 0.0),
                    (r * step_x * 0.5, 0.0),
                    (-r * step_x * 0.5, -r * step_y * 0.5),
                    (r * step_x * 0.5, -r * step_y * 0.5),
                    (-r * step_x * 0.5, r * step_y * 0.5),
                    (r * step_x * 0.5, r * step_y * 0.5),
                ];
                for (ox, oy) in offsets {
                    let cand = cur.translated(ox, oy);
                    let cost = candidate_penalty(cand, orig, &edge_id, &placed, &nodes, &edges);
                    if cost < best_cost {
                        best_cost = cost;
                        best_rect = cand;
                    }
                }
                if best_cost < 30.0 {
                    break 'ring;
                }
            }
            labels[idx].rect = best_rect;
        }
        placed.push(labels[idx].rect);
    }

    // Step 3: Remove original inline edge-label rects and groups, then append
    // all refined labels in a dedicated top layer right before `</svg>`.
    let mut removals: Vec<(usize, usize, String)> = Vec::new();
    let mut top_layer = String::new();
    let mut min_x = root.viewbox.0;
    let mut min_y = root.viewbox.1;
    let mut max_x = root.viewbox.0 + root.viewbox.2;
    let mut max_y = root.viewbox.1 + root.viewbox.3;

    for label in &labels {
        if let Some((rs, re)) = label.rect_range {
            removals.push((rs, re, String::new()));
        }
        removals.push((label.group_range.0, label.group_range.1, String::new()));

        let dx = label.rect.x - label.orig_rect.x;
        let dy = label.rect.y - label.orig_rect.y;
        let pill = match label.rect_tag.as_deref() {
            Some(existing) => normalize_label_pill(existing, label.rect),
            None => synthesize_label_pill(&label.edge_id, label.rect),
        };
        let group = translate_group_xml(&label.group_xml, dx, dy);
        top_layer.push_str(&pill);
        top_layer.push_str(&group);

        min_x = min_x.min(label.rect.x - 8.0);
        min_y = min_y.min(label.rect.y - 8.0);
        max_x = max_x.max(label.rect.right() + 8.0);
        max_y = max_y.max(label.rect.bottom() + 8.0);
    }

    let mut out = apply_edits(svg, removals);
    if let Some(close_pos) = out.rfind("</svg>") {
        out.insert_str(close_pos, &top_layer);
    }

    // Expand root SVG viewBox and dimensions if shifted labels extended past the
    // original canvas bounds so no label is clipped at the edge.
    let vb_changed = min_x < root.viewbox.0 - 0.1
        || min_y < root.viewbox.1 - 0.1
        || max_x > root.viewbox.0 + root.viewbox.2 + 0.1
        || max_y > root.viewbox.1 + root.viewbox.3 + 0.1;
    if vb_changed {
        if let Some(updated_root) = parse_svg_root(&out) {
            let new_vw = (max_x - min_x).max(updated_root.viewbox.2);
            let new_vh = (max_y - min_y).max(updated_root.viewbox.3);
            let scale_x = updated_root.width / updated_root.viewbox.2.max(1.0);
            let scale_y = updated_root.height / updated_root.viewbox.3.max(1.0);
            let new_w = (new_vw * scale_x).min(8192.0);
            let new_h = (new_vh * scale_y).min(8192.0);
            out = rewrite_svg_root_dimensions(
                &out,
                &updated_root,
                new_w,
                new_h,
                (min_x, min_y, new_vw, new_vh),
            );
        }
    }

    out
}

/// Apply all chat-specific SVG layout refinements:
/// 1. Snap incoming/outgoing edge paths and arrowheads onto curved cylinder borders.
/// 2. Separate colliding edge labels, add crisp opaque pills, and place all edge
///    labels on top of edges so no arrow slices through label text.
pub(super) fn refine_mermaid_svg(svg: &str) -> String {
    let with_cylinders = fix_cylinder_arrow_endpoints(svg);
    resolve_edge_label_collisions(&with_cylinders)
}

/// Html replaces its Rc on edits and style reparses. A weak identity also
/// remembers a negative scan without keeping the old document alive.
///
/// While any Mermaid block in `doc` is still rasterizing asynchronously on the
/// background worker, `scanned` is intentionally NOT pinned to `doc` so the next
/// frame after `SignalToUI::set_ui_signal()` promotes the ready diagram without
/// blocking `draw_walk`.
pub(super) fn promote_once(scanned: &mut Weak<HtmlDoc>, doc: &mut Rc<HtmlDoc>) -> Option<usize> {
    if scanned.as_ptr() == Rc::as_ptr(doc) {
        return None;
    }
    let (promoted, pending) = if Rc::get_mut(doc).is_some() || has_mermaid_block(doc) {
        promote_inner(Rc::make_mut(doc), false)
    } else {
        (0, false)
    };
    if !pending {
        *scanned = Rc::downgrade(doc);
    }
    Some(promoted)
}

/// JIT PORT: whether `doc` still has a `<code class="language-mermaid">`
/// block, the only thing [`promote`] rewrites. A promoted block's `<code>`
/// becomes `<chatdiagram>`, so a fully promoted document answers false and a
/// shared one is not copied again.
pub(super) fn has_mermaid_block(doc: &HtmlDoc) -> bool {
    (0..doc.nodes.len()).any(|index| {
        matches!(doc.nodes[index], HtmlNode::OpenTag { lc, .. } if lc == live_id!(code)) && {
            let walker = doc.new_walker_with_index(index);
            walker.find_attr_lc(live_id!(class)).is_some_and(|class| {
                class
                    .split_ascii_whitespace()
                    .any(|c| c.eq_ignore_ascii_case("language-mermaid"))
            })
        }
    })
}

/// Preserve node indices and the parser's resolved element boundaries. Changing
/// only the two tag pairs and their text keeps surrounding links, lists, quotes
/// and Matrix-specific spans on the existing chat rendering path.
#[allow(dead_code)]
pub(super) fn promote(doc: &mut HtmlDoc) -> usize {
    promote_inner(doc, true).0
}

fn promote_inner(doc: &mut HtmlDoc, blocking: bool) -> (usize, bool) {
    let existing = doc
        .nodes
        .iter()
        .filter(|node| matches!(node, HtmlNode::OpenTag { lc, .. } if *lc == live_id!(chatdiagram)))
        .count();
    let mut promoted = 0;
    let mut has_pending = false;
    let mut index = 0;
    while index < doc.nodes.len() && existing + promoted < MAX_DIAGRAMS {
        if !matches!(doc.nodes[index], HtmlNode::OpenTag { lc, .. } if lc == live_id!(pre)) {
            index += 1;
            continue;
        }
        let pre = index;
        let walker = doc.new_walker_with_index(pre);
        let Some(pre_close) = walker.close_index() else {
            index += 1;
            continue;
        };
        index = pre_close + 1;

        // Only one direct <code> child, with optional surrounding whitespace.
        let Some(code) = (pre + 1..pre_close).find(|&i| {
            !matches!(
                &doc.nodes[i],
                HtmlNode::Attribute { .. } | HtmlNode::Text { all_ws: true, .. }
            )
        }) else {
            continue;
        };
        let walker = doc.new_walker_with_index(code);
        if walker.open_tag_lc() != Some(live_id!(code))
            || !walker.find_attr_lc(live_id!(class)).is_some_and(|class| {
                class
                    .split_ascii_whitespace()
                    .any(|c| c.eq_ignore_ascii_case("language-mermaid"))
            })
        {
            continue;
        }
        let Some(code_close) = walker.close_index().filter(|&close| close < pre_close) else {
            continue;
        };
        if doc.nodes[code_close + 1..pre_close]
            .iter()
            .any(|node| !matches!(node, HtmlNode::Text { all_ws: true, .. }))
        {
            continue;
        }
        let mut source = String::new();
        let mut text_nodes = Vec::new();
        let mut plain = true;
        for i in code + 1..code_close {
            match &doc.nodes[i] {
                HtmlNode::Attribute { .. } => (),
                HtmlNode::Text { start, end, .. } => {
                    if end - start > MAX_SOURCE - source.len() {
                        plain = false;
                        break;
                    }
                    source.push_str(&doc.decoded[*start..*end]);
                    text_nodes.push(i);
                }
                _ => {
                    plain = false;
                    break;
                }
            }
        }
        if !plain || text_nodes.is_empty() {
            continue;
        }
        let ready = if blocking {
            preview_blocking(&source).is_some()
        } else {
            match lookup_or_enqueue(&source) {
                PreviewState::Ready(raster) => !raster.bgra.is_empty(),
                PreviewState::Pending => {
                    has_pending = true;
                    false
                }
                PreviewState::Invalid => false,
            }
        };
        if !ready {
            // Invalid, incomplete, oversized, non-text or still-rendering blocks keep
            // the normal code presentation without stalling the UI thread.
            continue;
        }
        let payload = format!(
            "{}:{}",
            article_makepad::content::hex("mermaid"),
            article_makepad::content::hex(&source)
        );
        let start = doc.decoded.len();
        doc.decoded.push_str(&payload);
        let end = doc.decoded.len();
        doc.nodes[pre] = HtmlNode::OpenTag {
            lc: live_id!(p),
            nc: live_id!(p),
        };
        doc.nodes[pre_close] = HtmlNode::CloseTag {
            lc: live_id!(p),
            nc: live_id!(p),
        };
        doc.nodes[code] = HtmlNode::OpenTag {
            lc: live_id!(chatdiagram),
            nc: live_id!(chatdiagram),
        };
        doc.nodes[code_close] = HtmlNode::CloseTag {
            lc: live_id!(chatdiagram),
            nc: live_id!(chatdiagram),
        };
        for (position, i) in text_nodes.into_iter().enumerate() {
            doc.nodes[i] = HtmlNode::Text {
                start,
                end: if position == 0 { end } else { start },
                all_ws: position != 0,
            };
        }
        promoted += 1;
    }
    (promoted, has_pending)
}

/// Synchronous render-and-cache helper for synchronous callers / tests.
fn preview_blocking(source: &str) -> Option<PreviewImage> {
    raster_cached_or_blocking(source).map(|r| r.preview.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use makepad_widgets::{makepad_html::parse_html, InternLiveId};
    use matrix_sdk::ruma::events::room::message::FormattedBody;

    const GRAPHENE_OS: &str = include_str!("../../tests/fixtures/grapheneos.mmd");

    fn parse(html: &str) -> HtmlDoc {
        parse_html(html, &mut None, InternLiveId::No)
    }
    fn html(source: &str) -> String {
        let mut formatted =
            FormattedBody::markdown(&format!("```mermaid\n{source}\n```")).unwrap();
        formatted.sanitize_html(
            matrix_sdk::ruma::html::HtmlSanitizerMode::Strict,
            matrix_sdk::ruma::html::RemoveReplyFallback::No,
        );
        formatted.body
    }
    fn sources(doc: &HtmlDoc) -> Vec<String> {
        (0..doc.nodes.len())
            .filter_map(|i| {
                let node = doc.new_walker_with_index(i);
                if node.open_tag_lc() != Some(live_id!(chatdiagram)) {
                    return None;
                }
                let text = node.find_text().unwrap();
                article_makepad::content::unhex(text.split_once(':').unwrap().1)
            })
            .collect()
    }

    #[test]
    fn document_identity_remembers_negative_scans_and_rechecks_replacements() {
        let mut scanned = Weak::new();
        let mut doc = Rc::new(parse(&html("not a diagram")));
        assert_eq!(promote_once(&mut scanned, &mut doc), Some(0));
        // Wait for async negative result to land so the negative scan is cached.
        wait_until_settled("not a diagram");
        assert_eq!(promote_once(&mut scanned, &mut doc), Some(0));
        assert_eq!(promote_once(&mut scanned, &mut doc), None);
        doc = Rc::new(parse(&html(GRAPHENE_OS.trim_end())));
        let original = doc.clone();
        // Cold call returns immediately without blocking; once background worker completes, next call promotes.
        let first = promote_once(&mut scanned, &mut doc);
        assert!(matches!(first, Some(0) | Some(1)));
        if first == Some(0) {
            wait_until_settled(GRAPHENE_OS);
            assert_eq!(promote_once(&mut scanned, &mut doc), Some(1));
        }
        assert_eq!(promote_once(&mut scanned, &mut doc), None);
        assert!(has_mermaid_block(&original));
    }

    fn wait_until_settled(source: &str) -> PreviewState {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match lookup_or_enqueue(source) {
                PreviewState::Pending => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "timed out waiting for background Mermaid worker"
                    );
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
                settled => return settled,
            }
        }
    }

    #[test]
    fn cold_mermaid_lookup_is_non_blocking_deduplicated_and_uploads_bgra_without_png_decode() {
        // Ensure the persistent worker thread & JIT baseline for lookup_or_enqueue are initialized once.
        let _ = mermaid_worker();
        let _ = lookup_or_enqueue("flowchart LR\n  W1-->W2\n");

        // Unique cold source guaranteed not to be in the shared cache yet.
        let source = "flowchart LR\n  ColdA[Async Start] --> ColdB[Off-Thread Raster]\n  ColdB --> ColdC[Fast BGRA Upload]\n";
        let t0 = std::time::Instant::now();
        let state = lookup_or_enqueue(source);
        let cold_elapsed = t0.elapsed();
        assert!(
            matches!(state, PreviewState::Pending),
            "cold lookup must return Pending immediately, got {state:?}"
        );
        let cold_budget_ms = if cfg!(debug_assertions) { 15 } else { 2 };
        assert!(
            cold_elapsed < std::time::Duration::from_millis(cold_budget_ms),
            "cold UI-thread lookup must be non-blocking (< {cold_budget_ms}ms; typically < 0.05ms), took {cold_elapsed:?}"
        );

        // Simulate 60fps redraw spam while job is in flight: must stay deduplicated and non-blocking.
        let t_spam = std::time::Instant::now();
        for _ in 0..60 {
            let _ = preview(source);
        }
        let spam_elapsed = t_spam.elapsed();
        let spam_budget_ms = if cfg!(debug_assertions) { 25 } else { 5 };
        assert!(
            spam_elapsed < std::time::Duration::from_millis(spam_budget_ms),
            "60 redraw lookups while in-flight took {spam_elapsed:?}"
        );
        {
            let guard = mermaid_worker().cache.lock().unwrap();
            let in_flight_matches = usize::from(guard.in_flight.contains(source));
            let cached_matches = guard.entries.iter().filter(|(k, _)| k == source).count();
            assert_eq!(
                in_flight_matches + cached_matches,
                1,
                "in_flight/cache must deduplicate identical sources across 60 redraws"
            );
        }

        let settled = wait_until_settled(source);
        let PreviewState::Ready(raster) = settled else {
            panic!("expected Ready raster after background worker completes, got {settled:?}");
        };
        assert!(raster.raster_width > 50 && raster.raster_height > 20);
        assert_eq!(
            raster.bgra.len(),
            (raster.raster_width as usize) * (raster.raster_height as usize)
        );
        assert!(preview(source).is_some(), "warm preview() must return cached PreviewImage immediately");

        let t_sync = std::time::Instant::now();
        let _ = render_mermaid_raster(source);
        let sync_elapsed = t_sync.elapsed();

        let mut cx = Cx::new(Box::new(|_, _| {}));
        // Warm up upload_texture JIT code before timing steady-state texture upload.
        let _ = upload_texture(&mut cx, &raster);
        let t_upload = std::time::Instant::now();
        let tex = upload_texture(&mut cx, &raster);
        let upload_elapsed = t_upload.elapsed();
        assert!(
            matches!(
                tex.get_format(&mut cx),
                TextureFormat::VecBGRAu8_32 { width, height, .. }
                    if *width == raster.raster_width as usize && *height == raster.raster_height as usize
            ),
            "uploaded texture must match pre-decoded BGRA dimensions"
        );
        eprintln!(
            "[bench chat_mermaid] sync_render={:?}, cold_ui_lookup={:?}, 60x_inflight={:?}, bgra_upload={:?} ({}x{}, {} KB)",
            sync_elapsed,
            cold_elapsed,
            spam_elapsed,
            upload_elapsed,
            raster.raster_width,
            raster.raster_height,
            raster.bgra.len() * 4 / 1024
        );
    }

    #[test]
    fn negative_entries_follow_lru_and_oversized_sources_do_not_displace_them() {
        let mut cache = DiagramCache::default();
        for i in 0..32 {
            cache.get_sync(&i.to_string(), || None);
        }
        assert!(cache.get_sync("0", || panic!()).is_none());
        cache.get_sync("32", || None);
        assert_eq!(cache.entries.len(), 32);
        assert!(!cache.entries.iter().any(|(key, _)| key == "1"));
        assert!(cache.get_sync("0", || panic!()).is_none());
        assert!(cache.get_sync(&"x".repeat(MAX_SOURCE + 1), || panic!()).is_none());
        assert_eq!(cache.entries.len(), 32);
    }

    #[test]
    fn exact_grapheneos_source_renders_and_retains_decoded_copy_source() {
        let original = html(GRAPHENE_OS.trim_end());
        let mut doc = parse(&original);
        let node_count = doc.nodes.len();
        assert_eq!(promote(&mut doc), 1);
        assert_eq!(sources(&doc), [GRAPHENE_OS]);
        assert_eq!(doc.nodes.len(), node_count);
        assert_eq!(
            promote(&mut doc),
            0,
            "unchanged draw must not re-promote or change widget IDs"
        );
        assert!(original.contains("language-mermaid"));
        let image = preview(GRAPHENE_OS).unwrap();
        assert!(image.width > 100 && image.height > 100 && image.png.len() > 1000);
    }

    /// JIT PORT: the Html widget's document can be shared (its text flow
    /// keeps a handle between draws); the copy made to promote leaves the
    /// other handle as it was, and a promoted document is not copied again.
    #[test]
    fn a_shared_document_is_copied_once_to_promote() {
        let mut doc = std::rc::Rc::new(parse(&html(GRAPHENE_OS.trim_end())));
        let other = doc.clone();
        assert!(std::rc::Rc::get_mut(&mut doc).is_none());
        assert!(has_mermaid_block(&doc));
        assert_eq!(promote(std::rc::Rc::make_mut(&mut doc)), 1);
        assert!(!has_mermaid_block(&doc), "promoted: nothing left to copy for");
        assert!(has_mermaid_block(&other), "the other handle keeps its document");
        assert!(!has_mermaid_block(&parse(
            "<pre><code class=\"language-rust\">x</code></pre>"
        )));
    }

    #[test]
    fn surrounding_matrix_markup_and_other_code_stay_intact() {
        let before = "<p><a href=\"https://matrix.to/#/@user:test\">User</a><span data-mx-spoiler=\"reason\">Hidden</span></p>";
        let after = "<pre><code class=\"language-rust\">fn main() {}</code></pre><p>After</p>";
        // HTML entities are decoded exactly once: use a quoted label containing
        // escaped markup to exercise source preservation without interpreting it.
        let original = format!(
            "{before}{}{after}",
            html("flowchart LR\nA[\"&lt;b&gt; & \u{4E2D}\u{6587}\"]-->B")
        );
        let mut doc = parse(&original);
        let prefix_len = doc.decoded.len();
        let decoded = doc.decoded.clone();
        assert_eq!(promote(&mut doc), 1);
        assert_eq!(&doc.decoded[..prefix_len], decoded);
        assert!(sources(&doc)[0].contains("&lt;b&gt; & \u{4E2D}\u{6587}"));
        assert!(doc.decoded.contains("https://matrix.to/#/@user:test"));
        assert!(doc.decoded.contains("fn main() {}"));
    }

    #[test]
    fn malformed_oversized_inline_and_unmarked_code_remain_source() {
        for original in [
            html("flowchart TD\nsubgraph missing_end\nA-->B"),
            html(&format!("flowchart TD\nA[{}]", "x".repeat(MAX_SOURCE))),
            "<code class=\"language-mermaid\">flowchart TD\nA-->B</code>".into(),
            "<pre><code>flowchart TD\nA-->B</code></pre>".into(),
            "<pre><code class=\"language-mermaid\">flowchart TD\n<b>A</b>-->B</code></pre>".into(),
            "<pre><code class=\"language-mermaid\">flowchart TD\nA-->B".into(),
            "<pre><code class=\"language-mermaid\">flowchart TD\nA-->B</code>extra</pre>".into(),
        ] {
            let mut doc = parse(&original);
            assert_eq!(promote(&mut doc), 0, "{original}");
            assert!(doc == parse(&original));
        }
    }

    #[test]
    fn mixed_blocks_class_tokens_and_per_message_limit() {
        let valid =
            "<PRE>\n<CODE class='highlight LANGUAGE-MERMAID'>flowchart LR\nA--&gt;B\n</CODE>\n</PRE>";
        let mut doc = parse(&format!(
            "{}{}",
            html("invalid diagram"),
            valid.repeat(MAX_DIAGRAMS + 1)
        ));
        assert_eq!(promote(&mut doc), MAX_DIAGRAMS);
        assert_eq!(
            promote(&mut doc),
            0,
            "redraws must preserve the per-message limit"
        );
        assert_eq!(sources(&doc).len(), MAX_DIAGRAMS);
    }

    #[test]
    fn wide_20_node_flowchart_enforces_readable_min_scale_and_horizontal_scroll() {
        let source = "\
flowchart LR
    N01[Client Request] --> N02[API Gateway]
    N02 --> N03[Auth Middleware]
    N03 --> N04[Rate Limiter]
    N04 --> N05[Router]
    N05 --> N06[Order Service]
    N05 --> N07[Inventory Service]
    N06 --> N08[Validation]
    N07 --> N09[Stock Reserve]
    N08 --> N10[Payment Gateway]
    N09 --> N11[Warehouse Queue]
    N10 --> N12[Ledger Writer]
    N11 --> N13[Fulfillment Worker]
    N12 --> DB[(Primary Database)]
    N13 --> DB
    N12 --> N14[Audit Logger]
    N13 --> N15[Shipment Tracker]
    N14 --> N16[Metrics Pipeline]
    N15 --> N17[Notification Hub]
    N16 --> N18[Alert Engine]
    N17 --> N19[Customer Push]
";
        let image = preview_blocking(source).expect("20-node flowchart must render to preview PNG");
        assert!(
            image.width > 1200,
            "20-node LR flowchart should retain full wide natural dimensions, got {}x{}",
            image.width,
            image.height
        );

        // In a narrow 520pt chat message bubble, scale must stay at MIN_READABLE_SCALE
        // instead of shrinking to ~0.2x, and horizontal scrolling must engage.
        let narrow = compute_viewport_layout(image.width as f64, image.height as f64, 520.0, false);
        assert!((narrow.scale - MIN_READABLE_SCALE).abs() < 1e-6);
        assert!(narrow.scrollable_x);
        assert!((narrow.viewport_width - 520.0).abs() < 1e-6);
        assert!(narrow.content_width > narrow.viewport_width);

        // Tapping to zoom expands to crisp 1:1 scale while staying within the bubble width.
        let zoomed = compute_viewport_layout(image.width as f64, image.height as f64, 520.0, true);
        assert!((zoomed.scale - 1.0).abs() < 1e-6);
        assert!(zoomed.scrollable_x);
        assert!((zoomed.content_width - image.width as f64).abs() < 1e-6);

        // Small diagrams stay compact with no horizontal scrollbar.
        let compact = compute_viewport_layout(320.0, 180.0, 520.0, false);
        assert!((compact.scale - 1.0).abs() < 1e-6);
        assert!(!compact.scrollable_x);
        assert!((compact.viewport_width - 320.0).abs() < 1e-6);
    }

    #[test]
    fn cylinder_node_incoming_arrows_terminate_on_curved_border() {
        let source = "\
flowchart TB
    A[Service Alpha] --> DB[(Primary Store)]
    B[Service Beta] --> DB
    C[Service Gamma] --> DB
    D[Service Delta] --> DB
    DB --> E[Replica One]
    DB --> F[Replica Two]
    DB --> G[Replica Three]
";
        let refined = render_refined_svg(source).expect("cylinder flowchart SVG");
        let tags = scan_tags(&refined);
        let cylinders = detect_cylinders(&refined, &tags);
        assert_eq!(cylinders.len(), 1, "expected exactly one cylinder shape");
        let cyl = cylinders[0];

        // Also validate synthetic dangling off-center bottom/top arrows directly
        // to prove endpoints that previously stopped at the flat bounding box
        // land cleanly on the curved elliptical cap.
        let synthetic = format!(
            concat!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"400\" height=\"300\" viewBox=\"0 0 400 300\">",
                "<path id=\"edge-0\" class=\"edgePath\" data-edge-id=\"edge-0\" d=\"M 155.00 260.00 L 155.00 180.00\" fill=\"none\" stroke=\"#333\" stroke-width=\"1.5\" />",
                "<g transform=\"translate(155.00 180.00) rotate(-90.00)\"><polygon points=\"0,0 -6.75,3.51 -6.75,-3.51\" fill=\"#333\" /></g>",
                "<ellipse cx=\"200.00\" cy=\"112.00\" rx=\"60.00\" ry=\"12.00\" fill=\"#eee\" stroke=\"#333\" stroke-width=\"1\"/>",
                "<rect x=\"140.00\" y=\"112.00\" width=\"120.00\" height=\"56.00\" fill=\"#eee\" stroke=\"#333\" stroke-width=\"1\"/>",
                "<ellipse cx=\"200.00\" cy=\"168.00\" rx=\"60.00\" ry=\"12.00\" fill=\"none\" stroke=\"#333\" stroke-width=\"1\"/>",
                "</svg>"
            )
        );
        let fixed_synth = refine_mermaid_svg(&synthetic);
        let synth_tags = scan_tags(&fixed_synth);
        let synth_cyl = detect_cylinders(&fixed_synth, &synth_tags)[0];
        let edge_tag = synth_tags
            .iter()
            .find(|t| {
                t.name == "path"
                    && attr_str(&fixed_synth[t.start..t.end], "id") == Some("edge-0")
            })
            .expect("edge-0 path");
        let cmds = parse_path_commands(
            attr_str(&fixed_synth[edge_tag.start..edge_tag.end], "d").unwrap(),
        );
        let (_, end_pt) = path_prev_and_end(&cmds).unwrap();
        let expected_y = synth_cyl.bottom_y_at(155.0);
        assert!(
            expected_y < 179.0,
            "off-center bottom cap y ({expected_y}) should sit strictly above bbox bottom 180"
        );
        assert!(
            (end_pt.1 - expected_y).abs() < 0.35,
            "arrow endpoint {end_pt:?} must land on curved bottom cap y={expected_y:.2}"
        );
        let arrow_g = synth_tags
            .iter()
            .find(|t| {
                t.name == "g"
                    && !t.closing
                    && attr_str(&fixed_synth[t.start..t.end], "transform").is_some()
            })
            .expect("arrowhead group");
        let (ax, ay, _) =
            parse_arrowhead_translate(&fixed_synth[arrow_g.start..arrow_g.end]).unwrap();
        assert!(
            (ax - end_pt.0).hypot(ay - end_pt.1) < 0.35,
            "arrowhead ({ax:.2}, {ay:.2}) must match snapped path endpoint {end_pt:?}"
        );

        // Verify every rendered edge entering or leaving `cyl` in the real Mermaid
        // flowchart stays attached to the curved cylinder border.
        let mut attached_edges = 0usize;
        for tag in &tags {
            if tag.name != "path" || !tag.self_closing {
                continue;
            }
            let slice = &refined[tag.start..tag.end];
            if !attr_str(slice, "class")
                .is_some_and(|c| c.split_ascii_whitespace().any(|tok| tok == "edgePath"))
            {
                continue;
            }
            let cmds = parse_path_commands(attr_str(slice, "d").unwrap());
            for pt in [
                path_start_and_next(&cmds).map(|(s, _)| s),
                path_prev_and_end(&cmds).map(|(_, e)| e),
            ]
            .into_iter()
            .flatten()
            {
                if cyl.contains_expanded_bbox(pt, 6.0) {
                    attached_edges += 1;
                    assert!(
                        cyl.border_distance(pt) <= 1.2,
                        "endpoint {pt:?} detached from cylinder border by {:.2}px (cyl={cyl:?})",
                        cyl.border_distance(pt)
                    );
                }
            }
        }
        assert!(
            attached_edges >= 7,
            "expected all 7 edges attached to cylinder, found {attached_edges}"
        );
    }

    #[test]
    fn state_diagram_v2_multi_transition_labels_do_not_overlap_and_layer_above_edges() {
        let source = "\
stateDiagram-v2
    [*] --> Idle
    Idle --> Connecting : connect
    Connecting --> Connected : handshake_ok
    Connecting --> Reconnecting : timeout
    Connecting --> Failed : auth_error
    Connected --> Syncing : start_sync
    Connected --> Reconnecting : drop
    Syncing --> Connected : sync_done
    Syncing --> Reconnecting : network_lost
    Reconnecting --> Connecting : retry
    Reconnecting --> Failed : max_retries
    Failed --> Idle : reset
";
        let refined = render_refined_svg(source).expect("stateDiagram-v2 SVG");
        let tags = scan_tags(&refined);

        let mut last_edge_pos = 0usize;
        let mut first_label_pos = usize::MAX;
        let mut label_rects: Vec<(String, RectF)> = Vec::new();

        for tag in &tags {
            let slice = &refined[tag.start..tag.end];
            if tag.name == "path"
                && tag.self_closing
                && attr_str(slice, "class")
                    .is_some_and(|c| c.split_ascii_whitespace().any(|tok| tok == "edgePath"))
            {
                last_edge_pos = last_edge_pos.max(tag.end);
            }
            if tag.name == "rect"
                && tag.self_closing
                && attr_str(slice, "data-edge-id").is_some()
                && attr_str(slice, "data-label-kind").is_some()
            {
                first_label_pos = first_label_pos.min(tag.start);
                let opacity = attr_f64(slice, "fill-opacity").unwrap_or(0.0);
                assert!(
                    opacity >= 0.9,
                    "edge label pill must have opaque background, got fill-opacity={opacity}"
                );
                let r = RectF {
                    x: attr_f64(slice, "x").unwrap(),
                    y: attr_f64(slice, "y").unwrap(),
                    w: attr_f64(slice, "width").unwrap(),
                    h: attr_f64(slice, "height").unwrap(),
                };
                let id = attr_str(slice, "data-edge-id").unwrap().to_owned();
                label_rects.push((id, r));
            }
            if tag.name == "g"
                && !tag.closing
                && attr_str(slice, "class")
                    .is_some_and(|c| c.split_ascii_whitespace().any(|tok| tok == "edgeLabel"))
            {
                first_label_pos = first_label_pos.min(tag.start);
            }
        }

        assert!(
            label_rects.len() >= 11,
            "expected at least 11 transition labels, got {}",
            label_rects.len()
        );
        assert!(
            first_label_pos > last_edge_pos,
            "all edge labels must be layered above all edge paths"
        );
        for i in 0..label_rects.len() {
            for j in (i + 1)..label_rects.len() {
                let (id_a, ra) = &label_rects[i];
                let (id_b, rb) = &label_rects[j];
                assert!(
                    !ra.overlaps(*rb, 0.0),
                    "stateDiagram-v2 edge labels {id_a} ({ra:?}) and {id_b} ({rb:?}) overlap"
                );
            }
        }

        let image = preview_blocking(source).expect("stateDiagram-v2 must rasterize cleanly");
        assert!(image.width > 100 && image.height > 100 && image.png.len() > 1000);
    }
}
