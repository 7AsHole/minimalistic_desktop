use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
pub const NAMES: [&str; 5] = [
    "Shortcuts",
    "Clock & date",
    "ASCII hero",
    "Spotify",
    "Notes",
];
pub const APPS: usize = 0;
pub const CLOCK: usize = 1;
pub const HERO: usize = 2;
pub fn max_scale(i: usize) -> f32 {
    if i == HERO {
        2.5
    } else {
        1.6
    }
}
pub const MUSIC: usize = 3;
pub const NOTE: usize = 4;
// A per-user location survives moving the executable or changing the working directory.
// An absolute override lets a portable profile or test run keep its own data.
pub fn file(name: &str) -> PathBuf {
    if name == "pins.json" {
        if let Some(path) = std::env::var_os("MD_PINS") {
            return PathBuf::from(path);
        }
    }
    if let Some(root) = std::env::var_os("MD_DESKTOP_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return root.join(name);
    }
    if matches!(
        name,
        "desktop.json" | "desktop.ascii" | "start-pins.json" | "start-hidden.json"
    ) {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(dir).join("MinimalisticDesktop").join(name);
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    if root.is_dir() {
        root.join(name)
    } else {
        std::env::current_exe().unwrap().with_file_name(name)
    }
}
pub fn save(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    save_with(path, |f| f.write_all(bytes))
}
pub fn save_with(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&temp)?;
    write(&mut f)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(temp, path)
}
#[derive(Clone, Copy, Deserialize, Serialize)]
pub struct Widget {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    // Old layouts only supplied a uniform scale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    pub opacity: f32,
    pub visible: bool,
}
fn widget(x: f32, y: f32) -> Widget {
    Widget {
        x,
        y,
        scale: 1.,
        width: None,
        height: None,
        opacity: 1.,
        visible: true,
    }
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct Layout {
    pub widgets: [Widget; 5],
    pub note_border: u32,
    pub note_fill: u32,
    // None keeps the two card surfaces in sync.
    pub spotify_fill: Option<u32>,
    pub fps: u32,
    pub mono: bool,
    pub dense: bool,
    pub detail: u32,
    pub contrast: f32,
    pub reverse: bool,
    pub ping_pong: bool,
    pub imported: bool,
    #[serde(skip)]
    pub hero_aspect: f32,
    pub paused: bool,
    pub battery_saver: bool,
    pub auto_pause: bool,
}
impl Default for Layout {
    fn default() -> Self {
        Self {
            widgets: [
                widget(0.024, 0.40),
                widget(0.5, 0.26),
                widget(0.5, 0.72),
                widget(0.975, 0.185),
                widget(0.975, 0.415),
            ],
            note_border: 0x0a0a0a,
            note_fill: 0x060606,
            spotify_fill: None,
            fps: 15,
            mono: false,
            dense: true,
            detail: 150,
            contrast: 1.,
            reverse: false,
            ping_pong: false,
            imported: false,
            hero_aspect: 384. / 312.,
            paused: false,
            battery_saver: true,
            auto_pause: true,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub fn independent(i: usize) -> bool {
    matches!(i, APPS | MUSIC | NOTE)
}
fn limits(i: usize) -> (f32, f32) {
    match i {
        APPS => (125., 80.),
        MUSIC => (232., 112.),
        NOTE => (140., 64.),
        _ => (1., 1.),
    }
}
impl Layout {
    pub fn music_color(&self) -> u32 {
        self.spotify_fill.unwrap_or(self.note_border)
    }
    pub fn resize(&mut self, i: usize, size: (f32, f32), start: Rect, dx: f32, dy: f32) {
        let current = self.rect(i, size);
        let item = &mut self.widgets[i];
        let (min_w, min_h) = limits(i);
        // Keep the opposite corner fixed, sliding inward only at the screen edge.
        let width = (start.w + dx).max(min_w).min(size.0);
        let max_h = if i == NOTE {
            size.1.min(super::notes::MAX_HEIGHT)
        } else {
            size.1
        };
        let height = (start.h + dy).max(min_h).min(max_h);
        if dx != 0. || current.w != start.w {
            item.width = Some(width);
            item.x = (start.x / (size.0 - width).max(1.)).clamp(0., 1.);
        }
        if dy != 0. || current.h != start.h {
            item.height = Some(height);
            item.y = (start.y / (size.1 - height).max(1.)).clamp(0., 1.);
        }
    }
    pub fn activate_import(&mut self) {
        self.imported = true;
        self.widgets[HERO].visible = true;
        self.paused = false;
    }
    pub fn write(&self, path: &Path) -> std::io::Result<()> {
        save(path, &serde_json::to_vec_pretty(self)?)
    }
    pub fn read(path: &Path) -> Self {
        let mut l: Self = std::fs::read(path)
            .ok()
            .and_then(|bytes| {
                let data: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
                let legacy = data.get("spotify_fill").is_none();
                let mut layout: Self = serde_json::from_value(data).ok()?;
                // The old border was a hairline. A bright hairline color would fill
                // the entire frame and obscure the menu button on older layouts.
                if legacy {
                    let defaults = Self::default();
                    if matches!(
                        layout.note_border,
                        0x252528 | 0x404045 | 0x67676e | 0x9a9aa0 | 0xe7e7ea
                    ) {
                        layout.note_border = defaults.note_border;
                        if matches!(layout.note_fill, 0 | 0x101012) {
                            layout.note_fill = defaults.note_fill;
                        }
                    }
                }
                Some(layout)
            })
            .unwrap_or_default();
        if let Some(h) = &mut l.widgets[NOTE].height {
            *h = h.min(super::notes::MAX_HEIGHT);
        }
        l.fps = l.fps.clamp(4, 30);
        l.detail = super::hero::detail_step(l.detail, 0);
        l.contrast = l.contrast.clamp(0.5, 2.);
        for (i, w) in l.widgets.iter_mut().enumerate() {
            w.scale = w.scale.clamp(0.75, max_scale(i));
            w.opacity = w.opacity.clamp(0.2, 1.);
            w.x = w.x.clamp(0., 1.);
            w.y = w.y.clamp(0., 1.);
        }
        l
    }
    pub fn rect(&self, i: usize, (width, height): (f32, f32)) -> Rect {
        let item = self.widgets[i];
        let (w, h) = [
            (222., height * 0.635),
            (380., 130.),
            (384., 312.),
            (290., 140.),
            (290., 116.),
        ][i];
        let auto = (height / 740.).min(width / 1180.).clamp(0.72, 1.);
        let scale = item.scale * auto;
        let mut w = w * scale;
        let mut h = if i == APPS { h * item.scale } else { h * scale };
        if independent(i) {
            let (min_w, min_h) = limits(i);
            w = item.width.unwrap_or(w).max(min_w);
            h = item.height.unwrap_or(h).max(min_h);
        }
        if i == HERO {
            let ratio = if self.imported && self.hero_aspect > 0. {
                self.hero_aspect
            } else {
                384. / 312.
            };
            w = w.min(width).min(h.min(height) * ratio);
            h = w / ratio;
        }
        let w = w.min(width);
        let h = h.min(height);
        Rect {
            x: ((width - w) * item.x).round(),
            y: ((height - h) * item.y).round(),
            w,
            h,
        }
    }
    pub fn place(&mut self, i: usize, size: (f32, f32), x: f32, y: f32) -> (bool, bool) {
        let r = self.rect(i, size);
        let axis = |v: f32, range: f32| {
            let center = (v - range * 0.5).abs() < 8.;
            (
                if center {
                    0.5
                } else {
                    (v / range.max(1.)).clamp(0., 1.)
                },
                center,
            )
        };
        let (x, sx) = axis(x, size.0 - r.w);
        let (y, sy) = axis(y, size.1 - r.h);
        self.widgets[i].x = x;
        self.widgets[i].y = y;
        (sx, sy)
    }
}
#[test]
fn resize_axes_independently_and_load_legacy() {
    let mut l = Layout::default();
    let size = (1366., 768.);
    let legacy = serde_json::to_string(&l).unwrap();
    assert!(!legacy.contains("width"));
    l = serde_json::from_str(&legacy).unwrap();
    for i in [APPS, MUSIC, NOTE] {
        let r = l.rect(i, size);
        l.resize(i, size, r, 46., 0.);
        let wide = l.rect(i, size);
        assert_eq!((wide.w, wide.h), (r.w + 46., r.h));
        l.resize(i, size, wide, 0., 24.);
        let tall = l.rect(i, size);
        assert_eq!((tall.w, tall.h), (wide.w, r.h + 24.));
        assert!(tall.x + tall.w <= size.0 + 0.5 && tall.y + tall.h <= size.1 + 0.5);
    }
}
#[test]
fn spotify_tracks_frame_until_overridden() {
    let mut l = Layout::default();
    assert_eq!(l.music_color(), 0x0a0a0a);
    l.note_border = 0x18181b;
    assert_eq!(l.music_color(), l.note_border);
    l.spotify_fill = Some(0x060606);
    l.note_border = 0x101012;
    assert_eq!(l.music_color(), 0x060606);
}
#[test]
fn restart_after_two_saves() {
    let root = std::env::temp_dir().join(format!(
        "minimalistic-gpui-layout-test-{}",
        std::process::id()
    ));
    let path = root.join("desktop.json");
    let size = (1366., 768.);
    let mut initial = Layout::default();
    initial.write(&path).unwrap();
    for i in 0..NAMES.len() {
        initial.widgets[i].scale = 0.85 + i as f32 * 0.07;
        initial.widgets[i].opacity = 0.9;
        initial.place(i, size, 34. + i as f32 * 135., 80. + i as f32 * 45.);
    }
    for i in [APPS, MUSIC, NOTE] {
        initial.resize(i, size, initial.rect(i, size), 32., -12.);
    }
    initial.widgets[NOTE].visible = false;
    initial.note_border = 0x18181b;
    initial.spotify_fill = Some(0x222226);
    initial.note_fill = 0x18181b;
    initial.reverse = true;
    initial.imported = true;
    initial.detail = 175;
    initial.widgets[HERO].scale = 2.5;
    initial.fps = 24;
    initial.write(&path).unwrap();
    let loaded = Layout::read(&path);
    assert_eq!(
        serde_json::to_value(&initial).unwrap(),
        serde_json::to_value(&loaded).unwrap()
    );
    for size in [size, (1920., 1080.), (1024., 640.)] {
        for i in 0..NAMES.len() {
            let a = initial.rect(i, size);
            let b = loaded.rect(i, size);
            assert_eq!((a.x, a.y, a.w, a.h), (b.x, b.y, b.w, b.h));
        }
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn proportional_hero() {
    let mut l = Layout::default();
    l.imported = true;
    l.hero_aspect = 16. / 9.;
    let r = l.rect(HERO, (1366., 768.));
    assert_eq!((r.w, r.h), (384., 216.));
    for detail in [75, 100, 125, 150, 175, 200, 225, 250, 275, 300] {
        l.detail = detail;
        let same = l.rect(HERO, (1366., 768.));
        assert_eq!((r.x, r.y, r.w, r.h), (same.x, same.y, same.w, same.h));
    }
    l.widgets[HERO].scale = max_scale(HERO);
    let big = l.rect(HERO, (1366., 768.));
    assert_eq!((big.w, big.h), (960., 540.));
    assert_eq!(max_scale(CLOCK), 1.6);
    for ratio in [1., 9. / 16., 16. / 9., 2.4] {
        l.hero_aspect = ratio;
        for scale in [0.75, 1., 1.6, 2.5] {
            l.widgets[HERO].scale = scale;
            let r = l.rect(HERO, (1366., 768.));
            assert!((r.w / r.h - ratio).abs() < 0.001);
        }
    }
}
#[test]
fn desktop_positions() {
    let mut l = Layout::default();
    for size in [(1366., 768.), (1920., 1080.), (1024., 640.)] {
        for i in 0..5 {
            let r = l.rect(i, size);
            assert!(
                r.x >= 0. && r.y >= 0. && r.x + r.w <= size.0 + 0.5 && r.y + r.h <= size.1 + 0.5
            );
        }
        let c = l.rect(CLOCK, size);
        let h = l.rect(HERO, size);
        assert!(c.y + c.h <= h.y);
        let s = l.rect(MUSIC, size);
        let n = l.rect(NOTE, size);
        assert!(s.y + s.h <= n.y);
    }
    l.place(HERO, (1366., 768.), 491., 1000.);
    let b: Layout = serde_json::from_slice(&serde_json::to_vec(&l).unwrap()).unwrap();
    assert_eq!(b.widgets[HERO].x, 0.5);
    assert_eq!(b.widgets[HERO].y, 1.);
}
