use super::*;
use std::time::Duration;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Dwm::*,
};

const W: f32 = 248.;
const H: f32 = 170.;
const HEADER: f32 = 32.;
const INSET: f32 = 10.;
const CLOSE_W: f32 = 30.;
const CLOSE_H: f32 = 24.;

// The auto-hide worker and GPUI share the same physical hit area. Include
// the gap above the dock without intercepting clicks on the desktop there.
#[derive(Clone, Copy)]
struct Region {
    start: (i32, i32),
    end: (i32, i32),
}
impl Region {
    fn contains(self, (x, y): (i32, i32)) -> bool {
        (self.start.0..self.end.0).contains(&x) && (self.start.1..self.end.1).contains(&y)
    }
}
static REGION: std::sync::Mutex<Option<Region>> = std::sync::Mutex::new(None);
pub fn contains(cursor: (i32, i32)) -> bool {
    REGION.lock().unwrap().is_some_and(|r| r.contains(cursor))
}
impl Drop for Hover {
    fn drop(&mut self) {
        *REGION.lock().unwrap() = None;
    }
}
#[test]
fn preview_includes_gap_but_stops_before_dock() {
    let r = Region {
        start: (200, 300),
        end: (448, 478),
    };
    assert!(r.contains((447, 300)));
    assert!(r.contains((310, 469)));
    assert!(r.contains((310, 477)));
    assert!(!r.contains((310, 478)));
    assert!(!r.contains((448, 400)));
    assert!(!r.contains((300, 299)));
}

struct Thumbnail(isize);
impl Drop for Thumbnail {
    fn drop(&mut self) {
        unsafe {
            let _ = DwmUnregisterThumbnail(self.0);
        }
    }
}

fn fit(w: f32, h: f32) -> (f32, f32) {
    let factor = ((W - 20.) / w).min((H - 42.) / h);
    (w * factor, h * factor)
}
impl Thumbnail {
    fn attach(host: isize, source: isize) -> Option<Self> {
        unsafe {
            DwmRegisterThumbnail(HWND(host as _), HWND(source as _))
                .ok()
                .map(Self)
        }
    }
    fn place(&self, x: f32, y: f32, scale: f32) -> Option<()> {
        unsafe {
            let size = DwmQueryThumbnailSourceSize(self.0).ok()?;
            if size.cx <= 0 || size.cy <= 0 {
                return None;
            }
            let (w, h) = fit(size.cx as f32, size.cy as f32);
            let center_x = x + W / 2.;
            let center_y = y + 32. + (H - 42.) / 2.;
            let px = |v: f32| (v * scale).round() as i32;
            DwmUpdateThumbnailProperties(
                self.0,
                &DWM_THUMBNAIL_PROPERTIES {
                    dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                    rcDestination: RECT {
                        left: px(center_x - w / 2.),
                        right: px(center_x + w / 2.),
                        top: px(center_y - h / 2.),
                        bottom: px(center_y + h / 2.),
                    },
                    opacity: 255,
                    fVisible: true.into(),
                    ..Default::default()
                },
            )
            .ok()
        }
    }
}

pub struct Hover {
    index: usize,
    path: String,
    page: usize,
    visible: Vec<isize>,
    _delay: gpui::Task<()>,
    leave: Option<gpui::Task<()>>,
    ready: bool,
    thumbnails: std::collections::HashMap<isize, Option<Thumbnail>>,
}

fn slot(layout: &dock::Layout, count: usize, x: f32, y: f32) -> Option<usize> {
    let offset = x - layout.x - layout.slot_left(0);
    if !(0.0..BASE).contains(&y) || offset < 0. {
        return None;
    }
    let index = (offset / layout.slot).floor() as usize;
    (index < count).then_some(index)
}

impl Bar {
    fn can_preview(&self) -> bool {
        self.visible && self.panel == Panel::Closed && self.toast.is_none()
    }
    pub fn hover_task(&mut self, cursor: (i32, i32), cx: &mut Context<Self>) {
        self.update_hover(cursor, true, cx)
    }
    fn update_hover(&mut self, cursor: (i32, i32), grace: bool, cx: &mut Context<Self>) {
        if !self.can_preview() {
            return;
        }
        let layout = dock::layout(self.host.width, self.items.len() + 2);
        let (x, y) = self.host.local(cursor);
        let target = slot(&layout, self.items.len(), x, y - self.host.height + BASE)
            .filter(|&i| !self.items[i].windows.is_empty());
        if let Some(h) = &mut self.hover {
            if target == Some(h.index) || (h.ready && contains(cursor)) {
                h.leave = None;
                return;
            }
            // Diagonal travel toward the close button can cross a neighboring slot.
            if h.ready && grace {
                if h.leave.is_none() {
                    let timer = cx.background_executor().timer(Duration::from_millis(140));
                    h.leave = Some(cx.spawn(async move |this, cx| {
                        timer.await;
                        let _ = this.update(cx, |bar, cx| {
                            bar.update_hover(winsys::cursor_pos(), false, cx)
                        });
                    }));
                }
                return;
            }
        }
        if self.hover.take().is_some_and(|h| h.ready) {
            cx.notify();
        }
        let Some(index) = target else {
            return;
        };
        // Dropping Hover cancels the timer and releases the native thumbnail.
        let timer = cx.background_executor().timer(Duration::from_millis(275));
        let delay = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |bar, cx| {
                if let Some(h) = &mut bar.hover {
                    if h.index == index {
                        h.ready = true;
                        cx.notify();
                    }
                }
            });
        });
        self.hover = Some(Hover {
            index,
            path: self.items[index].path.clone(),
            page: 0,
            visible: Vec::new(),
            _delay: delay,
            leave: None,
            ready: false,
            thumbnails: Default::default(),
        });
    }
    fn preview_action(&mut self, source: isize, close: bool, cx: &mut Context<Self>) {
        if !self
            .hover
            .as_ref()
            .is_some_and(|h| h.ready && h.visible.contains(&source))
        {
            return;
        }
        if close {
            // Wait for the scanner to confirm closure. Save prompts can cancel it.
            tasks::request_close(source);
        } else {
            self.hover = None;
            tasks::activate(source);
        }
        cx.notify();
    }

    pub fn preview_card(
        &mut self,
        layout: &dock::Layout,
        top: f32,
        scale: f32,
        shapes: &mut Vec<[f32; 5]>,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.can_preview()
            || self.hover.as_ref().is_some_and(|h| {
                !self
                    .items
                    .get(h.index)
                    .is_some_and(|app| app.path == h.path && !app.windows.is_empty())
            })
        {
            self.hover = None;
        }
        let h = self.hover.as_mut().filter(|h| h.ready)?;
        let app = &self.items[h.index];
        let grid = Grid::new(self.host.width, app.windows.len(), h.page);
        h.page = grid.page;
        let center = layout.x + layout.slot_left(h.index) + layout.slot / 2.;
        let x = (center - grid.width / 2.).clamp(0., (self.host.width - grid.width).max(0.));
        let y = top - grid.height - 8.;
        *REGION.lock().unwrap() = Some(Region {
            start: self.host.screen(x, y),
            end: self.host.screen(x + grid.width, top),
        });
        let mut group = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(grid.width))
            .h(px(grid.height));
        h.visible = app.windows[grid.range.clone()].to_vec();
        h.thumbnails.retain(|source, _| h.visible.contains(source));
        if grid.pages > 1 {
            shapes.push([x, y, x + grid.width, y + 32., 16.]);
            let mut nav = div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .w_full()
                .h(px(32.))
                .flex()
                .items_center()
                .justify_between();
            for (label, next) in [
                ("‹", (grid.page + grid.pages - 1) % grid.pages),
                ("›", (grid.page + 1) % grid.pages),
            ] {
                if label == "›" {
                    nav = nav.child(format!("{} / {}", grid.page + 1, grid.pages));
                }
                nav = nav.child(
                    div()
                        .id(label)
                        .w(px(44.))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0x333333)))
                        .text_size(px(20.))
                        .child(label)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |bar, _, _, cx| {
                                cx.stop_propagation();
                                if let Some(h) = &mut bar.hover {
                                    h.page = next;
                                    cx.notify();
                                }
                            }),
                        ),
                );
            }
            group = group.child(nav);
        }
        for (i, &source) in h.visible.iter().enumerate() {
            let (dx, dy) = grid.offset(i);
            shapes.push([x + dx, y + dy, x + dx + W, y + dy + H, 24.]);
            let thumb = h
                .thumbnails
                .entry(source)
                .or_insert_with(|| Thumbnail::attach(self.host.handle, source));
            let available = thumb
                .as_ref()
                .and_then(|t| t.place(x + dx, y + dy, scale))
                .is_some();
            let title = tasks::title(source);
            let title = if title.is_empty() {
                app.name.clone()
            } else {
                title
            };
            group = group.child(window_card(source, title, available, dx, dy));
        }
        // DWM draws the thumbnail, but the dock owns input. Resolve the
        // press against the same geometry used to place the native cards.
        // Avoid nested click handlers and waiting for a second hover frame.
        Some(
            group
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |bar, e: &MouseDownEvent, _, cx| {
                        let px: f32 = e.position.x.into();
                        let py: f32 = e.position.y.into();
                        let Some((index, close)) = grid.hit(px - x, py - y) else {
                            return;
                        };
                        let Some(source) = bar
                            .hover
                            .as_ref()
                            .and_then(|h| h.visible.get(index))
                            .copied()
                        else {
                            return;
                        };
                        cx.stop_propagation();
                        bar.preview_action(source, close, cx);
                    }),
                )
                .into_any_element(),
        )
    }
}

const GAP: f32 = 6.;
struct Grid {
    columns: usize,
    page: usize,
    pages: usize,
    width: f32,
    height: f32,
    range: std::ops::Range<usize>,
}
impl Grid {
    fn new(width: f32, count: usize, page: usize) -> Self {
        let capacity = (((width + GAP) / (W + GAP)).floor() as usize).max(1);
        let pages = count.div_ceil(capacity * 2);
        let page = page.min(pages - 1);
        let start = page * capacity * 2;
        let range = start..(start + capacity * 2).min(count);
        let rows = range.len().div_ceil(capacity);
        let columns = range.len().div_ceil(rows);
        Self {
            columns,
            page,
            pages,
            width: columns as f32 * (W + GAP) - GAP,
            height: rows as f32 * (H + GAP) - GAP + if pages > 1 { 32. + GAP } else { 0. },
            range,
        }
    }
    // Return a page-local index. Empty cells, navigation and gutters
    // must never pick a neighboring window.
    fn hit(&self, x: f32, y: f32) -> Option<(usize, bool)> {
        for i in 0..self.range.len() {
            let (left, top) = self.offset(i);
            let (dx, dy) = (x - left, y - top);
            if (0.0..W).contains(&dx) && (0.0..H).contains(&dy) {
                let close_top = (HEADER - CLOSE_H) / 2.;
                let close = (W - INSET - CLOSE_W..W - INSET).contains(&dx)
                    && (close_top..close_top + CLOSE_H).contains(&dy);
                return Some((i, close));
            }
        }
        None
    }
    fn offset(&self, index: usize) -> (f32, f32) {
        let row = index / self.columns;
        let col = index % self.columns;
        let in_row = (self.range.len() - row * self.columns).min(self.columns);
        let left = (self.columns - in_row) as f32 * (W + GAP) / 2.;
        (
            left + col as f32 * (W + GAP),
            row as f32 * (H + GAP) + if self.pages > 1 { 32. + GAP } else { 0. },
        )
    }
}

fn close_mark() -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        |bounds, _, window, _| {
            let center = bounds.center();
            let mut path = gpui::PathBuilder::stroke(px(1.35));
            for sign in [-1., 1.] {
                let delta = gpui::point(px(4.), px(sign * 4.));
                path.move_to(center - delta);
                path.line_to(center + delta);
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(WHITE));
            }
        },
    )
    .size_full()
}

fn window_card(source: isize, title: String, available: bool, x: f32, y: f32) -> gpui::AnyElement {
    div()
        .id(("window-preview", source as usize))
        .cursor_pointer()
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(W))
        .h(px(H))
        .flex()
        .flex_col()
        .px(px(INSET))
        .overflow_hidden()
        .child(
            div()
                .h(px(HEADER))
                .flex_none()
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(title),
                )
                .child(
                    div()
                        .id(("preview-close", source as usize))
                        .w(px(CLOSE_W))
                        .h(px(CLOSE_H))
                        .flex_none()
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(rgb(0x444444)))
                        .child(close_mark()),
                ),
        )
        .when(!available, |card| {
            card.child(
                div()
                    .flex_1()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(DIM))
                    .child("Preview unavailable"),
            )
        })
        .into_any_element()
}

#[test]
fn preview_body_and_close_target_the_displayed_window() {
    for count in [1, 2, 3, 5, 12, 19] {
        for page in 0..Grid::new(800., count, 0).pages {
            let grid = Grid::new(800., count, page);
            for i in 0..grid.range.len() {
                let (x, y) = grid.offset(i);
                assert_eq!(grid.hit(x + W / 2., y + H / 2.), Some((i, false)));
                assert_eq!(grid.hit(x + 21., y + 16.), Some((i, false)));
                assert_eq!(grid.hit(x + W - 25., y + 16.), Some((i, true)));
                assert_eq!(grid.hit(x + W - 25., y + 36.), Some((i, false)));
                assert_eq!(grid.hit(x + W + 1., y + 16.), None);
            }
            if grid.pages > 1 {
                assert_eq!(grid.hit(10., 10.), None);
            }
        }
    }
}

#[test]
fn grouped_windows_fit_and_every_page_is_reachable() {
    for width in [684., 1024., 1350., 1904.] {
        for count in 1..60 {
            let last = Grid::new(width, count, usize::MAX);
            assert_eq!(last.page, last.pages - 1);
            let mut seen = Vec::new();
            for page in 0..last.pages {
                let g = Grid::new(width, count, page);
                assert!(g.width <= width && g.height <= SURFACE_HEIGHT - BASE - 8.);
                for (i, id) in g.range.clone().enumerate() {
                    let (x, y) = g.offset(i);
                    assert!(x >= 0. && x + W <= g.width && y >= 0. && y + H <= g.height);
                    seen.push(id);
                }
            }
            assert_eq!(seen, (0..count).collect::<Vec<_>>());
        }
    }
}

#[test]
fn only_app_slots_preview() {
    let l = dock::layout(1200., 8);
    let x = l.x + l.slot_left(0);
    assert_eq!(slot(&l, 6, x - 1., 20.), None);
    assert_eq!(slot(&l, 6, x, 0.), Some(0));
    assert_eq!(slot(&l, 6, x + l.slot * 5.5, 20.), Some(5));
    assert_eq!(slot(&l, 6, x + l.slot * 6., 20.), None);
    assert_eq!(slot(&l, 6, x, -1.), None);
    assert_eq!(slot(&l, 6, x, BASE), None);
}
#[test]
fn preview_preserves_aspect_ratio() {
    assert_eq!(fit(100., 200.), (64., 128.));
    assert_eq!(fit(400., 100.), (228., 57.));
}

#[test]
#[ignore = "requires interactive Windows desktop composition"]
fn native_preview_normal_and_minimized() {
    use windows::{core::w, Win32::UI::WindowsAndMessaging::*};
    unsafe {
        let window = || {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                w!("STATIC"),
                w!("Preview test"),
                WS_POPUP,
                0,
                0,
                300,
                200,
                None,
                None,
                None,
                None,
            )
            .unwrap()
        };
        let source = window();
        let host = window();
        let sibling = window();
        let _ = ShowWindow(sibling, SW_SHOWNOACTIVATE);
        SetWindowPos(host, None, 0, 0, 520, 200, SWP_NOACTIVATE | SWP_NOZORDER).unwrap();
        SetWindowTextW(sibling, w!("Second window")).unwrap();
        assert_eq!(tasks::title(sibling.0 as isize), "Second window");
        let other = Thumbnail::attach(host.0 as isize, sibling.0 as isize).unwrap();
        other.place(W + GAP, 0., 1.).unwrap();
        let _ = ShowWindow(source, SW_SHOWNOACTIVATE);
        let _ = ShowWindow(host, SW_SHOWNOACTIVATE);
        for state in [SW_SHOWNOACTIVATE, SW_SHOWMINNOACTIVE] {
            let _ = ShowWindow(source, state);
            DwmFlush().unwrap();
            let thumb = Thumbnail::attach(host.0 as isize, source.0 as isize).unwrap();
            thumb.place(0., 0., 1.).unwrap();
            DwmFlush().unwrap();
        }
        assert!(IsIconic(source).as_bool());
        tasks::activate(source.0 as isize);
        let mut msg = MSG::default();
        for _ in 0..50 {
            while PeekMessageW(&mut msg, source, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&msg);
            }
            if !IsIconic(source).as_bool() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!IsIconic(source).as_bool());
        tasks::request_close(source.0 as isize);
        assert!(PeekMessageW(&mut msg, source, WM_CLOSE, WM_CLOSE, PM_REMOVE).as_bool());
        DispatchMessageW(&msg);
        assert!(!IsWindow(source).as_bool());
        assert!(IsWindow(host).as_bool());
        assert!(IsWindow(sibling).as_bool());
        other.place(0., 0., 1.).unwrap();
        drop(other);
        DestroyWindow(sibling).unwrap();
        DestroyWindow(host).unwrap();
    }
}
