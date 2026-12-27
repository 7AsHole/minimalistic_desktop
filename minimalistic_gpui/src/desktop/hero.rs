//! Aspect-aware RGB grids, rasterized with a tiny bitmap glyph atlas.
use bytes::Bytes;
use gpui::RenderImage;
use image::{AnimationDecoder, DynamicImage, RgbaImage};
use std::{path::Path, sync::Arc};
// Keep one high-resolution source per frame. The display grid is sampled
// from it as we paint, so changing detail never duplicates the animation.
const W: usize = 288;
const H: usize = 156;
pub const MIN_DETAIL: u32 = 75;
pub const MAX_DETAIL: u32 = 300;
pub fn detail_step(current: u32, steps: i32) -> u32 {
    current
        .saturating_add_signed(steps.saturating_mul(25))
        .clamp(MIN_DETAIL, MAX_DETAIL)
}
const LEN: usize = W * H * 3;
const VIDEO_FPS: usize = 15;
const MAX_VIDEO_SECONDS: usize = 30;
pub const MAX: usize = VIDEO_FPS * MAX_VIDEO_SECONDS;
// Older builds saved up to a minute. Play the first MAX frames without rewriting the file.
const LEGACY_CACHE_FRAMES: usize = 900;
const MAGIC: &[u8; 8] = b"MDASCII2";
const HEADER: usize = 16;

#[derive(Debug)]
pub struct Frames {
    cols: usize,
    rows: usize,
    pub aspect: f32,
    grids: Vec<Bytes>,
    source: Option<FrameFile>,
}
impl Default for Frames {
    fn default() -> Self {
        Self {
            cols: W,
            rows: H,
            aspect: 384. / 312.,
            grids: Vec::new(),
            source: None,
        }
    }
}
#[cfg(test)]
impl PartialEq for Frames {
    fn eq(&self, other: &Self) -> bool {
        self.cols == other.cols
            && self.rows == other.rows
            && self.aspect == other.aspect
            && self.len() == other.len()
            && (0..self.len()).all(|i| self.grid(i).unwrap() == other.grid(i).unwrap())
    }
}
impl Frames {
    pub fn len(&self) -> usize {
        self.source.as_ref().map_or(self.grids.len(), |s| s.count)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn grid(&self, i: usize) -> std::io::Result<Bytes> {
        match &self.source {
            Some(source) => source.grid(i),
            None => Ok(self.grids[i].clone()),
        }
    }
    pub fn display_grid(&self, detail: u32) -> (usize, usize) {
        let detail = detail.clamp(MIN_DETAIL, MAX_DETAIL) as f32 / 100.;
        let cols = (78. * self.aspect).min(96.) * detail;
        let rows = (64. / self.aspect).min(52.) * detail;
        (
            (cols.round() as usize).max(1),
            (rows.round() as usize).max(1),
        )
    }
    fn for_image(width: u32, height: u32) -> Self {
        let aspect = width as f32 / height as f32;
        // Each glyph occupies four horizontal and six vertical pixels.
        let cols = (H as f32 * 1.5 * aspect).round().clamp(1., W as f32) as usize;
        let rows = (W as f32 / 1.5 / aspect).round().clamp(1., H as f32) as usize;
        Self {
            cols,
            rows,
            aspect,
            grids: vec![],
            source: None,
        }
    }
    fn push(&mut self, img: DynamicImage) {
        let small = img
            .resize_exact(
                self.cols as u32,
                self.rows as u32,
                image::imageops::FilterType::Triangle,
            )
            .into_rgba8();
        self.grids.push(composite(small.as_raw()).into());
    }
    fn write(&self, mut out: impl std::io::Write) -> std::io::Result<()> {
        out.write_all(MAGIC)?;
        out.write_all(&(self.cols as u16).to_le_bytes())?;
        out.write_all(&(self.rows as u16).to_le_bytes())?;
        out.write_all(&self.aspect.to_le_bytes())?;
        for i in 0..self.len() {
            out.write_all(&self.grid(i)?)?;
        }
        Ok(())
    }
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        super::layout::save_with(path, |file| self.write(file))
    }
    #[cfg(test)]
    fn encode(&self) -> Vec<u8> {
        let mut data = Vec::new();
        self.write(&mut data).unwrap();
        data
    }
    #[cfg(test)]
    fn decode(bytes: &[u8]) -> Option<Self> {
        Self::from_bytes(Bytes::copy_from_slice(bytes))
    }
    fn from_bytes(source: Bytes) -> Option<Self> {
        let len = source.len();
        Self::parse(source, None, len)
    }
    fn parse(source: Bytes, file: Option<std::fs::File>, total: usize) -> Option<Self> {
        let bytes = source.as_ref();
        let (mut frames, data) = if bytes.starts_with(MAGIC) || bytes.starts_with(b"MDASCII1") {
            let (cols, rows, body) = if let Some(old) = bytes.strip_prefix(b"MDASCII1") {
                (*old.first()? as usize, *old.get(1)? as usize, &old[2..])
            } else {
                (
                    u16::from_le_bytes(bytes.get(8..10)?.try_into().ok()?) as usize,
                    u16::from_le_bytes(bytes.get(10..12)?.try_into().ok()?) as usize,
                    &bytes[12..],
                )
            };
            let aspect = f32::from_le_bytes(body.get(..4)?.try_into().ok()?);
            if !(1..=W).contains(&cols)
                || !(1..=H).contains(&rows)
                || !aspect.is_finite()
                || aspect <= 0.
            {
                return None;
            }
            (
                Self {
                    cols,
                    rows,
                    aspect,
                    grids: vec![],
                    source: None,
                },
                &body[4..],
            )
        } else {
            (
                Self {
                    cols: 96,
                    rows: 52,
                    ..Default::default()
                },
                bytes,
            )
        };
        let len = frames.cols * frames.rows * 3;
        let header = bytes.len() - data.len();
        let size = total.checked_sub(header)?;
        if size == 0 || size > LEGACY_CACHE_FRAMES * len || size % len != 0 {
            return None;
        }
        if let Some(file) = file {
            let backing = FrameFile {
                file: Arc::new(file),
                header,
                count: (size / len).min(MAX),
                stride: len,
                window: Default::default(),
            };
            backing.grid(0).ok()?;
            frames.source = Some(backing);
            return Some(frames);
        }
        frames.grids = data
            .chunks_exact(len)
            .take(MAX)
            .map(|b| source.slice_ref(b))
            .collect();
        Some(frames)
    }
}
fn composite(rgba: &[u8]) -> Vec<u8> {
    let mut grid = Vec::with_capacity(rgba.len() / 4 * 3);
    for p in rgba.chunks_exact(4) {
        for &v in &p[..3] {
            grid.push((v as u16 * p[3] as u16 / 255) as u8);
        }
    }
    grid
}

// Space, dot, colon, dash, equals, plus, star, hash, percent, at.
const ATLAS: [[u8; 6]; 10] = [
    [0; 6],
    [0, 0, 0, 0, 2, 0],
    [0, 2, 0, 2, 0, 0],
    [0, 0, 7, 0, 0, 0],
    [0, 7, 0, 7, 0, 0],
    [0, 2, 7, 2, 0, 0],
    [0, 5, 2, 5, 0, 0],
    [5, 7, 5, 7, 5, 0],
    [5, 1, 2, 4, 5, 0],
    [7, 5, 7, 4, 7, 0],
];

pub struct Sprite {
    pub image: Arc<RenderImage>,
    // Fractions of the uncropped widget, so resize and drag keep their anchors.
    pub bounds: [f32; 4],
}

// Snap the cut to an exact output pixel and leave one transparent cell for
// bilinear filtering. With an incompatible scale, keep the entire axis.
fn trim(cells: usize, pixels: usize, first: usize, end: usize) -> std::ops::Range<usize> {
    if pixels == 0 {
        return 0..cells;
    }
    let (mut a, mut b) = (cells, pixels);
    while b != 0 {
        (a, b) = (b, a % b);
    }
    let step = cells / a;
    let start = first.saturating_sub(1) / step * step;
    let stop = (end + 1).div_ceil(step) * step;
    start..stop.min(cells)
}

pub fn raster(
    frames: &Frames,
    index: usize,
    mono: bool,
    contrast: f32,
    dense: bool,
    detail: u32,
    target: [usize; 2],
) -> Option<Sprite> {
    let grid = frames.grid(index).ok()?;
    let (cols, rows) = frames.display_grid(detail);
    let lift: [u8; 256] = std::array::from_fn(|v| (v as f32 * contrast * 1.35).min(255.) as u8);
    // Sample at cell centers. Cached grids from older builds can be smaller.
    let mut offsets = [0usize; W];
    for (x, offset) in offsets[..cols].iter_mut().enumerate() {
        *offset = ((2 * x + 1) * frames.cols / (2 * cols)) * 3;
    }
    let start_of = |row: usize| ((2 * row + 1) * frames.rows / (2 * rows)) * frames.cols * 3;
    let light = |c: &[u8]| (c[0] as f32 * 0.25 + c[1] as f32 * 0.55 + c[2] as f32 * 0.2) * contrast;
    // Only scan the margins. Once both extremes are occupied there is
    // nothing to trim horizontally, even on a fully opaque source.
    let visible = |x: usize, y: usize| {
        let at = start_of(y) + offsets[x];
        light(&grid[at..at + 3]) >= 23.
    };
    let mut left = cols;
    let mut right = 0;
    let mut top = rows;
    let mut bottom = 0;
    if target != [0, 0] {
        for y in 0..rows {
            if let Some(x) = (0..cols).find(|&x| visible(x, y)) {
                left = left.min(x);
                top = top.min(y);
                bottom = y + 1;
                if let Some(x) = (right..cols).rev().find(|&x| visible(x, y)) {
                    right = x + 1;
                }
            }
        }
    }
    let (xs, ys) = if bottom == 0 {
        if target == [0, 0] {
            (0..cols, 0..rows)
        } else {
            (0..1, 0..1)
        }
    } else {
        (
            trim(cols, target[0], left, right),
            trim(rows, target[1], top, bottom),
        )
    };
    let mut img = RgbaImage::new((xs.len() * 4) as u32, (ys.len() * 6) as u32);
    for (row, y) in ys.clone().enumerate() {
        let start = start_of(y);
        for (col, offset) in offsets[xs.clone()].iter().enumerate() {
            let at = start + offset;
            let c = &grid[at..at + 3];
            let l = light(c);
            let index = ((l / 23.) as usize).min(9);
            if index == 0 {
                continue;
            }
            let glyph = if dense {
                index
            } else {
                [0, 1, 1, 2, 3, 4, 5, 5, 7, 7][index]
            };

            let pixel = if mono {
                let v = lift[l.min(255.) as usize];
                [v, v, v, 255]
            } else {
                [
                    lift[c[2] as usize],
                    lift[c[1] as usize],
                    lift[c[0] as usize],
                    255,
                ]
            };
            // Copy BGRA pixels directly into a single row of the glyph.
            let stride = xs.len() * 16;
            let origin = row * 6 * stride + col * 16;
            for (y, &bits) in ATLAS[glyph].iter().enumerate() {
                if bits == 0 {
                    continue;
                }
                let pos = origin + y * stride;
                let line = &mut img.as_mut()[pos..pos + 12];
                if bits & 4 != 0 {
                    line[..4].copy_from_slice(&pixel);
                }
                if bits & 2 != 0 {
                    line[4..8].copy_from_slice(&pixel);
                }
                if bits & 1 != 0 {
                    line[8..12].copy_from_slice(&pixel);
                }
            }
        }
    }
    Some(Sprite {
        image: Arc::new(RenderImage::new(vec![image::Frame::new(img)])),
        bounds: [
            xs.start as f32 / cols as f32,
            ys.start as f32 / rows as f32,
            xs.len() as f32 / cols as f32,
            ys.len() as f32 / rows as f32,
        ],
    })
}

fn glow(v: f32) -> f32 {
    1. / (1. + v * v)
}
fn ocean(t: f32) -> Vec<u8> {
    let mut grid = vec![0; LEN];
    let pulse = (2. * t).sin();
    for row in 0..H {
        let y = (row as f32 + 0.5) / 3. - 0.5 - 17. - 2. * t.sin();
        let drift = 4. * (t + 0.055 * y).sin();
        for col in 0..W {
            let x = (col as f32 + 0.5) / 3. - 0.5 - 47.5 - drift;
            let mut light = 0.;
            let u = x / (22. + pulse * 2.5);
            if u.abs() < 1.08 {
                let edge = -(1. - u * u).max(0.).sqrt() * (12. - pulse);
                let rim = 0.9 * (u * 15. + t * 2.).cos() + 1.3 * (1. - u * u);
                if u.abs() <= 1. {
                    let rib = (u.asin() * 12. + y * 0.12).cos();
                    light += 0.94 * glow((y - edge) * 1.35) + 0.96 * glow((y - rim) * 1.16);
                    if y > edge && y < rim {
                        light += 0.18
                            + 0.31 * glow((rib - 1.) * 4.)
                            + 0.42 * glow((y - edge - 2.) * 1.5);
                    }
                }
            }
            if y > 0. {
                let s = y / 31.;
                for j in -6..=6 {
                    let k = j as f32;
                    let length = 0.78 + 0.20 * (k * 2.).cos() - k.abs() * 0.036;
                    if s > length {
                        continue;
                    }
                    let trail = k * (3.1 + pulse * 0.34) * (1. - s * 0.6)
                        + (1.1 + s * 4.) * (t * 2. - s * 8. + k * 0.72).sin()
                        + 6. * s * (t - s * 4.).cos();
                    let ribbon = if j % 3 == 0 {
                        0.96 + 0.5 * (s * 21. - t * 3.).sin()
                    } else {
                        0.5
                    };
                    light += glow((x - trail) / ribbon) * (1. - s / length).sqrt() * 0.86;
                }
            }
            let seed = (col * 873 + row * 371 + col * row * 317) % 997;
            if seed < 10 {
                light += 0.24 + 0.18 * (t * 2. + col as f32).sin();
            }
            let i = (row * W + col) * 3;
            let a = light * (1. + 0.12 * (x * 11. + y * 4.).sin());
            grid[i] = (a * a * 108.) as u8;
            grid[i + 1] = (a * 178.) as u8;
            grid[i + 2] = (a * 255.) as u8;
        }
    }
    grid
}
pub fn generate() -> Frames {
    Frames {
        grids: (0..96)
            .map(|n| ocean(std::f32::consts::TAU * n as f32 / 96.).into())
            .collect(),
        ..Default::default()
    }
}
pub fn load(path: &Path) -> Option<Frames> {
    if std::fs::metadata(path).ok()?.len() > (HEADER + LEGACY_CACHE_FRAMES * LEN) as u64 {
        return None;
    }
    Frames::from_bytes(std::fs::read(path).ok()?.into())
}
// Map a small, aligned group of frames instead of keeping every frame
// resident after a loop. The same window works in either playback direction.
const WINDOW_FRAMES: usize = 12;

#[derive(Debug)]
struct FrameFile {
    file: Arc<std::fs::File>,
    header: usize,
    stride: usize,
    count: usize,
    window: std::cell::RefCell<Option<(usize, Bytes)>>,
}
struct Cache {
    map: memmap2::Mmap,
    _file: Arc<std::fs::File>,
}
impl AsRef<[u8]> for Cache {
    fn as_ref(&self) -> &[u8] {
        &self.map
    }
}
impl FrameFile {
    fn grid(&self, index: usize) -> std::io::Result<Bytes> {
        let first = index / WINDOW_FRAMES * WINDOW_FRAMES;
        let mut window = self.window.borrow_mut();
        if window.as_ref().map(|w| w.0) != Some(first) {
            let start = self.header + first * self.stride;
            let size = (self.count - first).min(WINDOW_FRAMES) * self.stride;
            // SAFETY: cache handles deny writes, and temporary files are private
            // and sealed after conversion. Views retain the original file even
            // if a new animation replaces the cache by rename.
            let map = unsafe {
                memmap2::MmapOptions::new()
                    .offset(start as u64)
                    .len(size)
                    .map(self.file.as_ref())?
            };
            let bytes = Bytes::from_owner(Cache {
                map,
                _file: self.file.clone(),
            });
            *window = Some((first, bytes));
        }
        let offset = (index - first) * self.stride;
        Ok(window
            .as_ref()
            .unwrap()
            .1
            .slice(offset..offset + self.stride))
    }
}
pub fn load_cache(path: &Path) -> Option<Frames> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
    std::fs::OpenOptions::new()
        .read(true)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
        .open(path)
        .ok()
        .and_then(mapped_import)
        .or_else(|| load(path))
}

fn video_geometry(log: &str) -> Option<(usize, usize, f32)> {
    let line = log.lines().rev().find(|s| s.contains("Video: rawvideo"))?;
    let size = line.split_whitespace().find_map(|s| {
        let (w, h) = s.trim_end_matches(',').split_once('x')?;
        Some((w.parse::<usize>().ok()?, h.parse::<usize>().ok()?))
    })?;
    let (w, h) = size;
    if !(1..=W).contains(&w) || !(1..=H).contains(&h) {
        return None;
    }
    let ratio = line
        .split_once(" DAR ")
        .and_then(|(_, dar)| {
            let (a, b) = dar.split(']').next()?.split_once(':')?;
            Some(a.parse::<f32>().ok()? / b.parse::<f32>().ok()?)
        })
        .filter(|r| r.is_finite() && *r > 0.)
        .unwrap_or(w as f32 * 4. / (h as f32 * 6.));
    Some((w, h, ratio))
}

fn import_file() -> std::io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    use windows::Win32::Storage::FileSystem::FILE_FLAG_DELETE_ON_CLOSE;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("md-hero-{}-{id}.tmp", std::process::id()));
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE.0)
        .open(path)
}

// Spool RGB grids to a private, automatically deleted file while importing.
// Reserve the cache header until FFmpeg reports the scaled dimensions.
fn spool_video(mut input: impl std::io::Read) -> std::io::Result<std::fs::File> {
    use std::io::Write;
    let mut file = import_file()?;
    file.write_all(&[0; HEADER])?;
    let mut buf = vec![0; 64 * 1024];
    let mut carry = 0;
    let mut remaining = MAX * W * H * 4;
    loop {
        let n = input.read(&mut buf[carry..])?;
        if n == 0 && carry == 0 {
            return Ok(file);
        }
        if n == 0 || n > remaining {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        remaining -= n;
        let end = carry + n;
        let aligned = end / 4 * 4;
        file.write_all(&composite(&buf[..aligned]))?;
        buf.copy_within(aligned..end, 0);
        carry = end - aligned;
    }
}

fn mapped_import(mut file: std::fs::File) -> Option<Frames> {
    use std::io::{Read, Seek};
    let len = file.metadata().ok()?.len();
    if len == 0 || len > (HEADER + LEGACY_CACHE_FRAMES * LEN) as u64 {
        return None;
    }
    file.rewind().ok()?;
    let mut header = [0; HEADER];
    file.read_exact(&mut header[..HEADER.min(len as usize)])
        .ok()?;
    Frames::parse(Bytes::copy_from_slice(&header), Some(file), len as usize)
}

fn video(path: &Path, webm: bool) -> Result<Frames, String> {
    use std::{os::windows::process::CommandExt, process::Command};
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.with_file_name("ffmpeg.exe"))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| "ffmpeg.exe".into());
    // Native VP9 decoding ignores the WebM alpha plane. Prefer libvpx
    // and retry automatic detection for other codecs such as AV1.
    let decoders: &[&str] = if webm {
        &["libvpx-vp9", "libvpx", ""]
    } else {
        &[""]
    };
    for decoder in decoders {
        let mut cmd = Command::new(&exe);
        cmd.creation_flags(0x08000000).args([
            "-nostdin",
            "-hide_banner",
            "-nostats",
            "-v",
            "info",
            "-protocol_whitelist",
            "file",
            "-threads",
            "2",
        ]);
        if !decoder.is_empty() {
            cmd.args(["-c:v", decoder]);
        }
        // Use the display aspect after FFmpeg applies rotation and pixel aspect.
        use std::io::{BufRead, BufReader, Seek};
        use std::process::Stdio;
        let mut child=cmd.arg("-i").arg(path)
            .args(["-map","0:v:0","-an","-sn","-dn","-map_metadata","-1","-vf",
                &format!("fps={VIDEO_FPS},scale='max(1,round(min(288,234*dar)))':'max(1,round(min(156,192/dar)))',format=rgba"),
                "-frames:v",&MAX.to_string(),"-pix_fmt","rgba","-f","rawvideo","pipe:1"])
            .stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn().map_err(|_|"Cannot start FFmpeg · check installation".to_owned())?;
        // Drain diagnostics concurrently so neither pipe can block the other.
        let stderr = child.stderr.take().unwrap();
        let geometry = std::thread::spawn(move || {
            let mut result = None;
            for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                if let Some(size) = video_geometry(&String::from_utf8_lossy(&line)) {
                    result = Some(size);
                }
            }
            result
        });
        let output = spool_video(child.stdout.take().unwrap());
        if output.is_err() {
            let _ = child.kill();
        }
        let status = child.wait();
        let size = geometry.join().ok().flatten();
        let storage_error = |_| "Cannot store video · check free space".to_owned();
        let mut file = output.map_err(storage_error)?;
        if !status.is_ok_and(|s| s.success()) {
            continue;
        }
        let Some((cols, rows, aspect)) = size else {
            continue;
        };
        file.rewind().map_err(storage_error)?;
        Frames {
            cols,
            rows,
            aspect,
            grids: vec![],
            source: None,
        }
        .write(&mut file)
        .map_err(storage_error)?;
        if let Some(frames) = mapped_import(file) {
            return Ok(frames);
        }
    }
    Err("Video failed · previous hero kept".into())
}

pub fn import(path: &Path) -> Result<Frames, String> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("ascii"))
    {
        return load(path).ok_or_else(|| "Invalid desktop.ascii file".to_owned());
    }
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let mut frames;
    let bad = || "Could not decode this file".to_owned();
    if matches!(ext.as_str(), "mp4" | "webm" | "mov" | "mkv" | "avi") {
        return video(path, ext == "webm");
    } else if ext == "gif" {
        let file = std::fs::File::open(path).map_err(|_| bad())?;
        let decoder = image::codecs::gif::GifDecoder::new(std::io::BufReader::new(file))
            .map_err(|_| bad())?;
        use image::ImageDecoder;
        let (w, h) = decoder.dimensions();
        if w as u64 * h as u64 > 16_000_000 {
            return Err("GIF frame too large".into());
        }
        frames = Frames::for_image(w, h);
        use std::io::Write;
        let storage_error = |_| "Cannot store GIF · check free space".to_owned();
        let mut file = import_file().map_err(storage_error)?;
        frames.write(&mut file).map_err(storage_error)?;
        for f in decoder.into_frames().take(MAX) {
            let f = f.map_err(|_| bad())?;
            frames.push(DynamicImage::ImageRgba8(f.into_buffer()));
            file.write_all(&frames.grids.pop().unwrap())
                .map_err(storage_error)?;
        }
        return mapped_import(file).ok_or_else(bad);
    } else {
        let mut reader = image::ImageReader::open(path)
            .map_err(|_| bad())?
            .with_guessed_format()
            .map_err(|_| bad())?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(96 * 1024 * 1024);
        reader.limits(limits);
        let img = reader
            .decode()
            .map_err(|_| "Image too large or unsupported".to_owned())?;
        frames = Frames::for_image(img.width(), img.height());
        frames.push(img);
    }
    if frames.is_empty() {
        Err(bad())
    } else {
        Ok(frames)
    }
}
#[test]
#[ignore = "requires two local video fixtures and FFmpeg"]
fn replace_video_and_reload() {
    use super::layout::{save, Layout};
    let dir = std::env::temp_dir().join(format!("hero-replacement-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let cache = dir.join("desktop.ascii");
    let layout = dir.join("desktop.json");
    let mut first = None;
    for key in ["HERO_TEST_FIRST", "HERO_TEST_SECOND"] {
        let frames = import(Path::new(&std::env::var_os(key).unwrap())).unwrap();
        assert!(frames.len() > 1 && frames.len() <= MAX);
        assert!((1..frames.len()).any(|i| frames.grid(i - 1).unwrap() != frames.grid(i).unwrap()));
        let mut settings = Layout::read(&layout);
        settings.activate_import();
        frames.save(&cache).unwrap();
        settings.write(&layout).unwrap();
        assert!(Layout::read(&layout).imported);
        let loaded = load_cache(&cache).unwrap();
        assert!(loaded == frames);
        if let Some(previous) = first {
            assert!(loaded != previous);
        }
        println!(
            "Verified {key} with {} frames, {}x{} cells, aspect {}",
            loaded.len(),
            loaded.cols,
            loaded.rows,
            loaded.aspect
        );
        if key == "HERO_TEST_SECOND" {
            for detail in [100, 150, 200, 275, 300] {
                let (cols, rows) = loaded.display_grid(detail);
                let start = std::time::Instant::now();
                for i in 0..loaded.len() {
                    let image = raster(&loaded, i, false, 1., true, detail, [0, 0])
                        .unwrap()
                        .image;
                    assert_eq!(image.as_bytes(0).unwrap().len(), cols * 4 * rows * 6 * 4);
                }
                println!(
                    "{detail}%: {cols}x{rows}, {:.2} ms per frame",
                    start.elapsed().as_secs_f64() * 1000. / loaded.len() as f64
                );
            }
            if let Some(output) = std::env::var_os("HERO_TEST_EXPORT") {
                save(Path::new(&output), &loaded.encode()).unwrap();
            }
        }
        first = Some(loaded);
    }
    std::fs::remove_file(cache).unwrap();
    std::fs::remove_file(layout).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn trimmed_sprite_matches_full_grid() {
    let mut frames = Frames::for_image(16, 9);
    let mut grid = vec![0u8; frames.cols * frames.rows * 3];
    for (x, y) in [(65, 44), (210, 51), (133, 70)] {
        let at = (y * frames.cols + x) * 3;
        grid[at..at + 3].copy_from_slice(&[110, 246, 181]);
    }
    frames.grids.push(grid.into());
    let full = raster(&frames, 0, false, 1., true, 300, [0, 0]).unwrap();
    let original = full.image.as_bytes(0).unwrap();
    for target in [[960, 540], [1152, 648], [701, 409]] {
        let cropped = raster(&frames, 0, false, 1., true, 300, target).unwrap();
        let [x, y, w, h] = cropped.bounds;
        for (v, dim) in [
            (x, target[0]),
            (y, target[1]),
            (w, target[0]),
            (h, target[1]),
        ] {
            let pixel = v * dim as f32;
            assert!((pixel - pixel.round()).abs() < 0.001);
        }
        let width = (w * 1152.).round() as usize;
        let mut expanded = vec![0; original.len()];
        let start = ((y * 648.).round() as usize * 1152 + (x * 1152.).round() as usize) * 4;
        let data = cropped.image.as_bytes(0).unwrap();
        if target[0] == 960 {
            assert!(data.len() < original.len() / 2);
        }
        for (r, line) in data.chunks_exact(width * 4).enumerate() {
            let at = start + r * 1152 * 4;
            expanded[at..at + line.len()].copy_from_slice(line);
        }
        assert!(expanded.as_slice() == original);
    }
}

#[test]
fn windowed_playback_wraps_and_reverses() {
    let path = std::env::temp_dir().join(format!("gpui-window-{}.ascii", std::process::id()));
    let mut original = Frames::for_image(16, 9);
    for i in 0..(2 * WINDOW_FRAMES + 1) {
        original
            .grids
            .push(vec![i as u8; original.cols * original.rows * 3].into());
    }
    original.save(&path).unwrap();
    let mapped = load_cache(&path).unwrap();
    assert_eq!(original, mapped);
    for i in (0..original.len()).rev().chain(0..original.len()) {
        assert_eq!(mapped.grid(i).unwrap(), original.grid(i).unwrap());
        let file = mapped.source.as_ref().unwrap();
        assert!(file.window.borrow().as_ref().unwrap().1.len() <= WINDOW_FRAMES * file.stride);
    }
    drop(mapped);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn replace_live_cache() {
    let path = std::env::temp_dir().join(format!("gpui-live-{}.ascii", std::process::id()));
    let a = Frames::decode(&vec![13; 96 * 52 * 3]).unwrap();
    let b = Frames::decode(&vec![25; 96 * 52 * 3]).unwrap();
    a.save(&path).unwrap();
    let active = load_cache(&path).unwrap();
    b.save(&path).unwrap();
    assert_eq!(active, a);
    assert_eq!(load_cache(&path).unwrap(), b);
    drop(active);
    std::fs::remove_file(path).unwrap();
}
#[test]
fn imported_grids_round_trip() {
    let p = std::env::temp_dir().join(format!("minimalistic-test-{}.ascii", std::process::id()));
    let frames = vec![vec![17u8; 96 * 52 * 3], vec![38; 96 * 52 * 3]];
    std::fs::write(&p, frames.concat()).unwrap();
    assert_eq!(import(&p).unwrap().grids, frames);
    std::fs::write(&p, [1, 2]).unwrap();
    assert!(import(&p).is_err());
    std::fs::remove_file(p).unwrap();
}
#[test]
fn thirty_second_limit_and_legacy_cache() {
    let mut data = Frames {
        cols: 1,
        rows: 1,
        aspect: 1.,
        grids: vec![],
        source: None,
    }
    .encode();
    data.resize(HEADER + 30 * VIDEO_FPS * 3, 7);
    assert_eq!(Frames::decode(&data).unwrap().len(), MAX);
    data.resize(HEADER + 900 * 3, 8);
    let old = Frames::decode(&data).unwrap();
    assert_eq!(old.len(), 450);
    assert_eq!(old.grid(449).unwrap().as_ref(), &[7; 3]);
    data.extend([7; 3]);
    assert!(Frames::decode(&data).is_none());
}

#[test]
fn detail_limits_and_legacy_sampling() {
    assert_eq!(detail_step(75, -1), 75);
    assert_eq!(detail_step(200, 1), 225);
    assert_eq!(detail_step(400, 0), 300);
    assert_eq!(detail_step(300, 1), 300);
    let mut legacy = b"MDASCII1".to_vec();
    legacy.extend([192, 72]);
    legacy.extend((16f32 / 9.).to_le_bytes());
    legacy.extend(vec![6; 192 * 72 * 3]);
    let v1 = Frames::decode(&legacy).unwrap();
    assert_eq!(Frames::decode(&v1.encode()).unwrap(), v1);
    assert!(Frames::decode(b"MDASCII2").is_none());
    let old = Frames::decode(&vec![123; 96 * 52 * 3]).unwrap();
    assert_eq!(old.len(), 1);
    for detail in [75, 100, 125, 150, 175, 200, 225, 250, 275, 300] {
        let _ = raster(&old, 0, false, 1., true, detail, [0, 0]);
    }
}
#[test]
fn loop_and_grid() {
    let a = ocean(0.);
    assert_eq!(a.len(), LEN);
    assert_ne!(a, ocean(1.));
    assert!(a.iter().filter(|&&x| x > 100).count() > 200);
}
#[test]
fn preserves_source_geometry() {
    for (w, h) in [
        (1280, 720),
        (720, 1280),
        (300, 300),
        (640, 480),
        (1920, 800),
    ] {
        let mut a = Frames::for_image(w, h);
        if w == 1280 {
            assert_eq!((a.cols, a.rows), (288, 108));
            for (detail, expected) in [
                (75, (72, 27)),
                (100, (96, 36)),
                (125, (120, 45)),
                (150, (144, 54)),
                (175, (168, 63)),
                (200, (192, 72)),
                (225, (216, 81)),
                (250, (240, 90)),
                (275, (264, 99)),
                (300, (288, 108)),
            ] {
                assert_eq!(a.display_grid(detail), expected);
            }
        }
        a.push(DynamicImage::new_rgb8(40, 40));
        assert_eq!(a.grid(0).unwrap().len(), a.cols * a.rows * 3);
        assert_eq!(Frames::decode(&a.encode()).unwrap(), a);
        assert!((a.cols as f32 * 4. / (a.rows as f32 * 6.) - a.aspect).abs() < 0.06);
    }
    assert!(Frames::decode(b"MDASCII1").is_none());
    assert_eq!(
        video_geometry("Video: rawvideo (RGBA / 0x41424752), rgba(pc), 96x36 [SAR 2:3 DAR 16:9],"),
        Some((96, 36, 16. / 9.))
    );
}
