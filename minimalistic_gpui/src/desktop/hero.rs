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
pub const MAX: usize = 180;
const MAGIC: &[u8; 8] = b"MDASCII2";
const HEADER: usize = 16;

#[derive(Debug, PartialEq)]
pub struct Frames {
    cols: usize,
    rows: usize,
    pub aspect: f32,
    grids: Vec<Bytes>,
}
impl Default for Frames {
    fn default() -> Self {
        Self {
            cols: W,
            rows: H,
            aspect: 384. / 312.,
            grids: Vec::new(),
        }
    }
}
impl std::ops::Deref for Frames {
    type Target = [Bytes];
    fn deref(&self) -> &Self::Target {
        &self.grids
    }
}
impl Frames {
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
        for grid in &self.grids {
            out.write_all(grid)?;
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
        if data.is_empty() || data.len() > MAX * len || data.len() % len != 0 {
            return None;
        }
        frames.grids = data
            .chunks_exact(len)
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

pub fn raster(
    frames: &Frames,
    index: usize,
    mono: bool,
    contrast: f32,
    dense: bool,
    detail: u32,
) -> Arc<RenderImage> {
    let grid = &frames[index];
    let (cols, rows) = frames.display_grid(detail);
    let mut img = RgbaImage::new((cols * 4) as u32, (rows * 6) as u32);
    // Sample at cell centers. Cached grids from older builds can be smaller.
    let mut offsets = [0usize; W];
    for (x, offset) in offsets[..cols].iter_mut().enumerate() {
        *offset = ((2 * x + 1) * frames.cols / (2 * cols)) * 3;
    }
    for row in 0..rows {
        let src_row = (2 * row + 1) * frames.rows / (2 * rows);
        let start = src_row * frames.cols * 3;
        for (col, offset) in offsets[..cols].iter().enumerate() {
            let at = start + offset;
            let c = &grid[at..at + 3];
            let l = (c[0] as f32 * 0.25 + c[1] as f32 * 0.55 + c[2] as f32 * 0.2) * contrast;
            let index = ((l / 23.) as usize).min(9);
            if index == 0 {
                continue;
            }
            let glyph = if dense {
                index
            } else {
                [0, 1, 1, 2, 3, 4, 5, 5, 7, 7][index]
            };
            let lift = |v: u8| (v as f32 * contrast * 1.35).min(255.) as u8;
            let pixel = if mono {
                let v = lift(l.min(255.) as u8);
                [v, v, v, 255]
            } else {
                [lift(c[2]), lift(c[1]), lift(c[0]), 255]
            };
            // Copy BGRA pixels directly into a single row of the glyph.
            let stride = cols * 16;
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
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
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
    if std::fs::metadata(path).ok()?.len() > (HEADER + MAX * LEN) as u64 {
        return None;
    }
    Frames::from_bytes(std::fs::read(path).ok()?.into())
}
// The cache is replaced by rename. Keep the read handle open with write
// sharing disabled so its contents cannot change underneath a mapped frame.
struct Cache {
    map: memmap2::Mmap,
    _file: std::fs::File,
}
impl AsRef<[u8]> for Cache {
    fn as_ref(&self) -> &[u8] {
        &self.map
    }
}
pub fn load_cache(path: &Path) -> Option<Frames> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
    let mapped = || -> Option<Bytes> {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_DELETE).0)
            .open(path)
            .ok()?;
        let len = file.metadata().ok()?.len();
        if len == 0 || len > (HEADER + MAX * LEN) as u64 {
            return None;
        }
        // SAFETY: deny concurrent writers for the mapping lifetime. A replacement
        // file has a distinct handle and the old mapping retains the original.
        let map = unsafe { memmap2::Mmap::map(&file).ok()? };
        Some(Bytes::from_owner(Cache { map, _file: file }))
    };
    match mapped() {
        Some(data) => Frames::from_bytes(data),
        None => load(path),
    }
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
        let out=cmd.arg("-i").arg(path)
            .args(["-map","0:v:0","-an","-sn","-dn","-map_metadata","-1","-vf",
                "fps=15,scale='max(1,round(min(288,234*dar)))':'max(1,round(min(156,192/dar)))',format=rgba",
                "-frames:v",&MAX.to_string(),"-pix_fmt","rgba","-f","rawvideo","pipe:1"])
            .output().map_err(|_|"Cannot start FFmpeg · check installation".to_owned())?;
        if !out.status.success() || out.stdout.is_empty() {
            continue;
        }
        let log = String::from_utf8_lossy(&out.stderr);
        let Some((cols, rows, aspect)) = video_geometry(&log) else {
            continue;
        };
        let stride = cols * rows * 4;
        if out.stdout.len() % stride != 0 || out.stdout.len() > stride * MAX {
            continue;
        }
        let grids = out
            .stdout
            .chunks_exact(stride)
            .map(|b| Bytes::from(composite(b)))
            .collect();
        return Ok(Frames {
            cols,
            rows,
            aspect,
            grids,
        });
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
        for f in decoder.into_frames().take(MAX) {
            let f = f.map_err(|_| bad())?;
            frames.push(DynamicImage::ImageRgba8(f.into_buffer()));
        }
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
        assert!(frames.windows(2).any(|pair| pair[0] != pair[1]));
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
                    let image = raster(&loaded, i, false, 1., true, detail);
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
fn detail_limits_and_legacy_sampling() {
    assert_eq!(detail_step(75, -1), 75);
    assert_eq!(detail_step(200, 1), 225);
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
        let _ = raster(&old, 0, false, 1., true, detail);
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
        assert_eq!(a[0].len(), a.cols * a.rows * 3);
        assert_eq!(Frames::decode(&a.encode()).unwrap(), a);
        assert!((a.cols as f32 * 4. / (a.rows as f32 * 6.) - a.aspect).abs() < 0.06);
    }
    assert!(Frames::decode(b"MDASCII1").is_none());
    assert_eq!(
        video_geometry("Video: rawvideo (RGBA / 0x41424752), rgba(pc), 96x36 [SAR 2:3 DAR 16:9],"),
        Some((96, 36, 16. / 9.))
    );
}
