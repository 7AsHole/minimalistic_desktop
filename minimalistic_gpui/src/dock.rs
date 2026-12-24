pub const LEFT: f32 = 400.;
pub const RIGHT: f32 = 256.;
pub const HEIGHT: f32 = 48.;
const GAP: f32 = 8.;
const PAD: f32 = 6.;

pub struct Layout {
    pub x: f32,
    pub width: f32,
    pub slot: f32,
}

impl Layout {
    // Adjacent hit areas share the same boundary even when slots are compressed.
    pub fn slot_left(&self, index: usize) -> f32 {
        PAD + index as f32 * self.slot
    }
    pub fn tile_width(&self) -> f32 {
        (self.slot - 6.).clamp(1., 34.)
    }
}
#[test]
fn contiguous_hover_targets() {
    for count in [4, 24, 40] {
        let d = layout(1366., count);
        for i in 0..count {
            assert!((d.slot_left(i) + d.slot - d.slot_left(i + 1)).abs() < 0.001);
            assert!(d.tile_width() <= d.slot);
        }
        assert!((d.slot_left(count) + PAD - d.width).abs() < 0.001);
    }
}
pub fn layout(width: f32, count: usize) -> Layout {
    let start = LEFT + GAP;
    let end = width - RIGHT - GAP;
    let count = count.max(1) as f32;
    let slot = ((end - start - 2. * PAD) / count).clamp(1., 40.);
    let span = count * slot + 2. * PAD;
    let x = ((width - span) / 2.).min(end - span).max(start);
    Layout {
        x,
        width: span,
        slot,
    }
}

pub fn label(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .take(2)
        .collect::<String>()
        .to_uppercase()
}

#[test]
fn labels() {
    for (name, expected) in [
        ("Brave", "BR"),
        ("Serein", "SE"),
        ("Spotify", "SP"),
        ("Visual Studio Code", "VI"),
        ("rustyfiles", "RU"),
    ] {
        assert_eq!(label(name), expected);
    }
}
#[test]
fn fits() {
    for width in [800., 1024., 1366., 1920.] {
        for count in 2..40 {
            let dock = layout(width, count);
            assert!(dock.x >= LEFT + GAP && dock.x + dock.width <= width - RIGHT - GAP + 0.01);
            assert!(dock.slot <= 40.);
        }
    }
}
