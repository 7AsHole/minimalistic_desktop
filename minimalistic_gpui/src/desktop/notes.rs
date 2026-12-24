use super::*;
use gpui::{point, TextRun, WrappedLine};
use std::rc::Rc;

const BUTTON_RADIUS: f32 = 7.;
const INSET: f32 = 6.;
const BUTTON: f32 = 32.;
const FOLD_SECONDS: f32 = 0.16;
const LINE: f32 = 20.;
const PAD: f32 = 14.;
const MAX_LINES: f32 = 20.;
pub(super) const MAX_HEIGHT: f32 = MAX_LINES * LINE + 2. * PAD;

struct Paragraph {
    line: WrappedLine,
    start: usize,
    top: f32,
    bottom: f32,
}

// Use the same shaped glyphs to measure, paint, and hit-test the note.
#[derive(Default)]
pub(super) struct NoteView {
    paragraphs: Rc<Vec<Paragraph>>,
    width: f32,
    height: f32,
    offset: f32,
    pub follow: bool,
    pub anchor: usize,
    pub drag: Option<Point>,
    origin: Point,
    viewport: f32,
    scroll_tick: Option<Instant>,
    fold_start: Option<(Instant, f32)>,
    folded: f32,
}
// Keep the top right stationary, including when the expanded note is
// pushed upward by the bottom edge of the display.
fn folded_rect(full: Rect, folded: f32) -> Rect {
    let width = (full.w - BUTTON) * (1. - folded) + BUTTON;
    Rect {
        x: full.x + full.w - width,
        y: full.y,
        w: width,
        h: (full.h - BUTTON) * (1. - folded) + BUTTON,
    }
}

impl NoteView {
    pub fn selection(&self, cursor: usize) -> std::ops::Range<usize> {
        self.anchor.min(cursor)..self.anchor.max(cursor)
    }
    pub fn replace(
        &mut self,
        text: &mut String,
        range: std::ops::Range<usize>,
        input: &str,
    ) -> usize {
        self.anchor = range.start + input.len();
        text.replace_range(range, input);
        self.invalidate();
        self.anchor
    }
    pub fn drag_to(&mut self, pos: Point, text: &str) -> usize {
        self.drag = Some(pos);
        self.follow = false;
        self.hit(
            pos.0 - self.origin.0,
            (pos.1 - self.origin.1).clamp(0., self.viewport - 0.1) + self.offset,
            text,
        )
    }
    // Highlight only visible rows. Hit-testing both edges also handles soft wraps.
    fn highlight(&self, mut area: Div, text: &str, range: std::ops::Range<usize>) -> Div {
        let mut top = (self.offset / LINE).floor() * LINE;
        while top < (self.offset + self.viewport).min(self.height) {
            let start = self.hit(-1., top + LINE / 2., text);
            let end = self.hit(self.width + 1., top + LINE / 2., text);
            if range.start <= end && range.end > start {
                let left = if range.start <= start {
                    0.
                } else {
                    self.caret(range.start).0
                };
                let right = if range.end > end {
                    self.caret(end).0 + 5.
                } else {
                    self.caret(range.end).0
                };
                if right > left {
                    area = area.child(
                        at(left, top - self.offset)
                            .w(px(right - left))
                            .h(px(LINE))
                            .bg(rgb(0x555560)),
                    );
                }
            }
            top += LINE;
        }
        area
    }
    fn fold(&mut self, collapsed: bool, window: &Window) -> f32 {
        let target = if collapsed { 1. } else { 0. };
        if let Some((start, from)) = self.fold_start {
            let t = (start.elapsed().as_secs_f32() / FOLD_SECONDS).min(1.);
            if t < 1. && target != from {
                self.folded = from + (target - from) * t * t * (3. - 2. * t);
                window.request_animation_frame();
                return self.folded;
            }
            self.fold_start = None;
        }
        self.folded = target;
        target
    }
    pub fn invalidate(&mut self) {
        self.width = 0.;
        self.follow = true;
    }
    fn measure(&mut self, text: &str, width: f32, window: &Window) {
        if self.width == width {
            return;
        }
        let run = TextRun {
            len: text.len(),
            font: gpui::font("Segoe UI"),
            color: rgb(0xd3d3d7).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let lines = window
            .text_system()
            .shape_text(
                text.to_owned().into(),
                px(13.),
                &[run],
                Some(px(width - 2.)),
                None,
            )
            .unwrap_or_default();
        let mut start = 0;
        let mut top = 0.;
        let mut paragraphs = Vec::with_capacity(lines.len());
        for line in lines {
            let bottom = top + f32::from(line.size(px(LINE)).height);
            let end = start + line.len();
            paragraphs.push(Paragraph {
                line,
                start,
                top,
                bottom,
            });
            start = end + 1;
            top = bottom;
        }
        self.paragraphs = Rc::new(paragraphs);
        self.height = top.max(LINE);
        self.width = width;
        self.follow = true;
    }
    fn caret(&self, index: usize) -> Point {
        let Some(p) = self.paragraphs.iter().rev().find(|p| p.start <= index) else {
            return (0., 0.);
        };
        let pos = p
            .line
            .position_for_index(index - p.start, px(LINE))
            .unwrap_or_default();
        (f32::from(pos.x), p.top + f32::from(pos.y))
    }
    fn hit(&self, x: f32, y: f32, text: &str) -> usize {
        let Some(p) = self.paragraphs.iter().find(|p| p.bottom > y) else {
            return text.len();
        };
        let local = point(px(x), px((y - p.top).max(0.)));
        let index = p
            .line
            .closest_index_for_position(local, px(LINE))
            .unwrap_or_else(|i| i);
        text.floor_char_boundary((p.start + index).min(text.len()))
    }
    pub fn vertical(&self, text: &str, index: usize, direction: f32) -> usize {
        let (x, y) = self.caret(index);
        self.hit(x, y + LINE * (direction + 0.5), text)
    }
}

fn note_height(content: f32, minimum: f32, available: f32) -> f32 {
    (content.min(MAX_LINES * LINE) + 2. * PAD)
        .max(minimum)
        .min(available)
}
fn follow(offset: f32, caret: f32, viewport: f32) -> f32 {
    offset.min(caret).max(caret + LINE - viewport).max(0.)
}
impl Desktop {
    pub(super) fn notes(&mut self, r: &mut Rect, window: &Window, cx: &mut Context<Self>) -> Div {
        let toggle = chip("⋯")
            .size(px(BUTTON))
            .absolute()
            .top(px(0.))
            .right(px(0.))
            .text_size(px(19.))
            .rounded(px(BUTTON_RADIUS))
            .text_color(rgb(0xcdcdd2))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|d, _, _, cx| {
                    cx.stop_propagation();
                    if d.edit.is_none() {
                        d.note_view.fold_start = Some((Instant::now(), d.note_view.folded));
                        d.note_collapsed = !d.note_collapsed;
                        d.writing = false;
                        cx.notify();
                    }
                }),
            );
        let width = r.w - PAD - BUTTON - 9.;
        let view = &mut self.note_view;
        view.measure(&self.note, width, window);
        let result = if self.writing && view.anchor == self.cursor {
            widgets::math(self.note[..self.cursor].rsplit('\n').next().unwrap_or(""))
        } else {
            None
        };
        let footer = if result.is_some() { LINE } else { 0. };
        if self.edit.is_none() {
            let minimum = if self.layout.widgets[NOTE].height.is_some() {
                r.h.min(MAX_LINES * LINE + 2. * PAD)
            } else {
                56.
            };
            r.h = note_height(view.height + footer, minimum, self.size.1);
            r.y = r.y.min(self.size.1 - r.h);
        }
        let rect = *r;
        let folded = view.fold(self.note_collapsed && self.edit.is_none(), window);
        *r = folded_rect(rect, folded);
        let radius = PANEL_RADIUS + (BUTTON_RADIUS - PANEL_RADIUS) * folded;
        let mut frame = panel(self.layout.note_border).rounded(px(radius));
        if folded >= 1. {
            return frame.child(toggle);
        }
        // Inset the writing surface and leave a narrow rail for the toggle.
        if r.w > BUTTON + INSET {
            frame = frame.child(
                at(INSET, INSET)
                    .w(px(r.w - BUTTON - INSET - 2.))
                    .h(px(r.h - 2. * INSET))
                    .rounded(px(PANEL_RADIUS - INSET))
                    .bg(rgb(self.layout.note_fill)),
            );
        }
        let viewport = (rect.h - 2. * PAD - footer).max(LINE);
        let max_scroll = (view.height - viewport).max(0.);
        view.origin = (rect.x + PAD, rect.y + PAD);
        view.viewport = viewport;
        if !self.writing {
            view.drag = None;
        }
        if let Some(pos) = view.drag {
            let dy = pos.1 - view.origin.1;
            let speed = dy - dy.clamp(0., viewport);
            if speed != 0.
                && ((speed < 0. && view.offset > 0.) || (speed > 0. && view.offset < max_scroll))
            {
                let now = Instant::now();
                let dt = view
                    .scroll_tick
                    .replace(now)
                    .map_or(0., |t| now.duration_since(t).as_secs_f32().min(0.05));
                view.offset = (view.offset
                    + speed.signum() * (speed.abs() * 10.).clamp(80., 600.) * dt)
                    .clamp(0., max_scroll);
                self.cursor = view.drag_to(pos, &self.note);
                window.request_animation_frame();
            } else {
                view.scroll_tick = None;
            }
        } else {
            view.scroll_tick = None;
        }
        let (x, y) = view.caret(self.cursor);
        if self.writing && view.follow {
            view.offset = follow(view.offset, y, viewport);
            view.follow = false;
        }
        view.offset = view.offset.clamp(0., max_scroll);
        let offset = view.offset;
        let paragraphs = view.paragraphs.clone();
        let mut area = at(PAD, PAD).w(px(width)).h(px(viewport)).overflow_hidden();
        if self.writing && view.anchor != self.cursor {
            area = view.highlight(area, &self.note, view.selection(self.cursor));
        }
        if self.note.is_empty() && !self.writing {
            area = area.child(dim("Write a note…"));
        } else {
            area = area.child(
                gpui::canvas(
                    |_, _, _| (),
                    move |bounds, _, window, cx| {
                        for p in paragraphs
                            .iter()
                            .skip_while(|p| p.bottom <= offset)
                            .take_while(|p| p.top < offset + viewport)
                        {
                            if p.line.len() == 0 {
                                continue;
                            }
                            let origin = bounds.origin + point(px(0.), px(p.top - offset));
                            let _ = p.line.paint(
                                origin,
                                px(LINE),
                                gpui::TextAlign::Left,
                                None,
                                window,
                                cx,
                            );
                        }
                    },
                )
                .size_full(),
            );
        }
        if self.writing {
            area = area.child(
                at(x.min(width - 1.), y - offset + 2.)
                    .w(px(1.))
                    .h(px(LINE - 4.))
                    .bg(rgb(WHITE)),
            );
        }
        let mut body = frame
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |d, e: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    if d.edit.is_some() || folded > 0. {
                        return;
                    }
                    w.focus(&d.focus, cx);
                    let (x, y) = xy(e.position);
                    d.cursor =
                        d.note_view
                            .hit(x - rect.x - PAD, y - rect.y - PAD + offset, &d.note);
                    if !d.writing || !e.modifiers.shift {
                        d.note_view.anchor = d.cursor;
                    }
                    d.note_view.drag = Some((x, y));
                    d.writing = true;
                    d.note_view.follow = true;
                    if !d.filter.is_empty() {
                        d.filter.clear();
                        d.index_apps();
                    }
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |d, e: &gpui::ScrollEvent, _, cx| {
                if d.edit.is_some() || folded > 0. {
                    return;
                }
                let dy = f32::from(e.delta.pixel_delta(px(LINE)).y);
                d.note_view.offset = (d.note_view.offset - dy).clamp(0., max_scroll);
                d.note_view.follow = false;
                if let Some(pos) = d.note_view.drag {
                    d.cursor = d.note_view.drag_to(pos, &d.note);
                }
                cx.notify();
            }))
            .child(area.opacity((1. - folded * 3.).max(0.)))
            .child(toggle);
        if let Some(result) = result {
            body = body.child(at(PAD, PAD + viewport).child(dim(format!("= {result}"))));
        }
        body
    }
}
#[test]
fn selection_replaces_in_either_direction() {
    let mut text = "aé\n🌙z".to_owned();
    let mut view = NoteView::default();
    view.anchor = text.len() - 1;
    let range = view.selection(1);
    assert_eq!(&text[range.clone()], "é\n🌙");
    let cursor = view.replace(&mut text, range, "猫");
    assert_eq!(text, "a猫z");
    assert!(view.selection(cursor).is_empty());
    view.anchor = 1;
    let cursor = view.replace(&mut text, view.selection(cursor), "");
    assert_eq!(text, "az");
    assert_eq!(cursor, 1);
}
#[test]
fn note_toggle_stays_anchored() {
    let full = Rect {
        x: 1049.,
        y: 271.,
        w: 290.,
        h: 116.,
    };
    for t in [0., 0.1, 0.5, 0.9, 1.] {
        let r = folded_rect(full, t);
        assert_eq!(r.x + r.w, full.x + full.w);
        assert_eq!(r.y, full.y);
    }
    let small = folded_rect(full, 1.);
    assert_eq!((small.w, small.h), (BUTTON, BUTTON));
}
#[test]
fn grows_then_scrolls() {
    assert_eq!(note_height(LINE, 56., 768.), 56.);
    assert_eq!(note_height(4. * LINE, 56., 768.), 108.);
    assert_eq!(note_height(99. * LINE, 56., 768.), 428.);
    assert_eq!(note_height(LINE, 180., 768.), 180.);
    assert_eq!(follow(0., 400., 400.), 20.);
    assert_eq!(follow(120., 40., 400.), 40.);
    assert_eq!(follow(120., 180., 400.), 120.);
}
