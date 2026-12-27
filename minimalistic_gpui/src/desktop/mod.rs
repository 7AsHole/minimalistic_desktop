use super::*;
use gpui::{App, FocusHandle, KeyDownEvent};
use std::{
    collections::BTreeSet,
    sync::Arc,
    time::{Duration, Instant},
};
mod editor;
mod hero;
pub(super) mod layout;
mod native;
mod notes;
mod widgets;
use layout::*;
const SHORTCUT_IDLE: Duration = Duration::from_secs(10);
type Point = (f32, f32);
fn at(x: f32, y: f32) -> Div {
    div().absolute().left(px(x)).top(px(y))
}
fn xy(p: gpui::Point<gpui::Pixels>) -> Point {
    (p.x.into(), p.y.into())
}
fn dim(t: impl Into<SharedString>) -> Div {
    div()
        .text_color(rgb(0x98989f))
        .text_size(px(12.))
        .child(t.into())
}
const PANEL_RADIUS: f32 = 14.;
fn panel(fill: u32) -> Div {
    div()
        .size_full()
        .rounded(px(PANEL_RADIUS))
        .bg(rgb(fill))
        .overflow_hidden()
}
struct Edit {
    before: Layout,
    selected: usize,
    drag: Option<(Point, bool, Rect)>,
    guides: (bool, bool),
    menu_drag: Option<Point>,
    menu: Point,
}
struct Scrub {
    left: f32,
    width: f32,
    duration: u64,
    x: f32,
}
impl Scrub {
    fn position(&self, x: f32) -> u64 {
        let fraction = ((x - self.left) / self.width).clamp(0., 1.);
        (fraction as f64 * self.duration as f64).round() as u64
    }
}
#[test]
fn scrub_clamps_outside_resized_track() {
    let drag = Scrub {
        left: 125.,
        width: 310.,
        duration: 200,
        x: 280.,
    };
    assert_eq!(drag.position(0.), 0);
    assert_eq!(drag.position(drag.x), 100);
    assert_eq!(drag.position(600.), 200);
}
#[derive(Clone, Copy, PartialEq)]
enum ImportState {
    Idle,
    Loading,
    SaveWhenReady,
    Cancelled,
}
// GPUI always visits the window root. Cache the other widgets independently
// of the animation while preserving the original z-order.
const HERO_LAYER: usize = 1;
struct WidgetLayer {
    owner: gpui::WeakEntity<Desktop>,
    widgets: std::ops::Range<usize>,
}
impl Render for WidgetLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.owner
            .update(cx, |d, cx| d.widgets(self.widgets.clone(), window, cx))
            .unwrap_or_else(|_| div())
    }
}

struct Desktop {
    layers: [gpui::Entity<WidgetLayer>; 3],
    size: Point,
    focus: FocusHandle,
    preview: bool,
    layout: Layout,
    edit: Option<Edit>,
    status: String,
    saved_until: Option<Instant>,
    send: Sender<Command>,
    state: Snapshot,

    time: Option<(u64, u64)>,
    wheel: wheel::Wheel,
    seek_until: Option<Instant>,
    volume_drag: bool,
    scrub: Option<Scrub>,
    apps: Vec<apps::AppItem>,
    rows: Arc<Vec<(bool, apps::AppItem)>>,
    pins: BTreeSet<String>,
    filter: String,
    typed: Instant,
    scroll: gpui::UniformListScrollHandle,
    scroll_reset: Option<Instant>,
    note_collapsed: bool,
    note_view: notes::NoteView,
    note: String,
    cursor: usize,
    writing: bool,
    ocean_loading: bool,
    ocean: hero::Frames,
    custom: hero::Frames,
    pending: Option<hero::Frames>,
    frame: usize,
    image: Option<hero::Sprite>,
    dirty: bool,
    import_state: ImportState,
}
pub fn open(
    cx: &mut App,
    bounds: Bounds<gpui::Pixels>,
    send: Sender<Command>,
    updates: async_channel::Receiver<Snapshot>,
    preview: bool,
) {
    let options = WindowOptions {
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        ..Default::default()
    };
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            window.on_window_should_close(cx, |_, cx| {
                cx.quit();
                true
            });
            let id = native::place(window, preview);
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            let layout = if preview {
                Layout::default()
            } else {
                Layout::read(&file("desktop.json"))
            };
            let note = if preview {
                String::new()
            } else {
                std::fs::read_to_string(file("saved_note.txt"))
                    .unwrap_or_default()
                    .replace("\r\n", "\n")
            };
            let pins = std::fs::read(file("pins.json"))
                .ok()
                .and_then(|v| serde_json::from_slice(&v).ok())
                .unwrap_or_default();
            Desktop::watch(id, updates, preview, cx);
            let owner = cx.weak_entity();
            let layers = [0..HERO, HERO..HERO + 1, HERO + 1..NAMES.len()].map(|widgets| {
                cx.new(|_| WidgetLayer {
                    owner: owner.clone(),
                    widgets,
                })
            });
            // Ordinary desktop changes (layout, input, media) invalidate all layers.
            // An animation tick only notifies the middle layer.
            cx.observe_self(|d: &mut Desktop, cx| {
                for layer in &d.layers {
                    App::notify(cx, layer.entity_id());
                }
            })
            .detach();
            Desktop {
                layers,
                size: xy(bounds.origin),
                focus,
                preview,
                layout,
                edit: None,
                status: String::new(),
                saved_until: None,
                send,
                state: Snapshot::default(),

                time: None,
                wheel: wheel::Wheel::default(),
                seek_until: None,
                volume_drag: false,
                scrub: None,
                apps: vec![],
                rows: Arc::new(vec![]),
                pins,
                filter: String::new(),
                typed: Instant::now(),
                scroll: gpui::UniformListScrollHandle::new(),
                scroll_reset: None,
                note_collapsed: false,
                note_view: notes::NoteView::default(),
                cursor: note.len(),
                note,
                writing: false,
                ocean_loading: true,
                ocean: hero::Frames::default(),
                custom: hero::Frames::default(),
                pending: None,
                frame: 0,
                image: None,
                dirty: true,
                import_state: ImportState::Idle,
            }
        })
    })
    .detach_and_log_err(cx);
}
impl Desktop {
    fn watch(
        id: isize,
        updates: async_channel::Receiver<Snapshot>,
        preview: bool,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Ok(s) = updates.recv().await {
                if this
                    .update(cx, |d, cx| {
                        if d.state.player.track.as_ref().map(|t| (&t.0, &t.1))
                            != s.player.track.as_ref().map(|t| (&t.0, &t.1))
                        {
                            d.scrub = None;
                            d.seek_until = None;
                            d.time = None;
                        }
                        if !d.seek_until.is_some_and(|t| Instant::now() < t) {
                            d.time = s.player.time;
                        }
                        let redraw = (d.layout.widgets[MUSIC].visible
                            && (d.state.player != s.player
                                || d.state.spotify_volume() != s.spotify_volume()))
                            || (d.layout.widgets[CLOCK].visible && d.state.clock != s.clock);
                        d.state = s;
                        if redraw {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let list = cx
                .background_executor()
                .spawn(async { apps::get_all_apps() })
                .await;
            let _ = this.update(cx, |d, cx| {
                d.apps = list;
                d.index_apps();
                cx.notify();
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let custom = cx
                .background_executor()
                .spawn(async { hero::load_cache(&file("desktop.ascii")).unwrap_or_default() })
                .await;
            let _ = this.update(cx, |d, cx| {
                if d.custom.is_empty() {
                    d.custom = custom;
                }
                d.ocean_loading = false;
                d.dirty = true;
                cx.notify();
            });
        })
        .detach();
        cx.spawn(async move |this, cx| {
            let start = Instant::now();
            let mut visible = true;
            let mut probe = start;
            loop {
                let now = Instant::now();

                let Ok(ms) = this.update(cx, |d, cx| {
                    if preview && start.elapsed().as_secs() >= 14 {
                        cx.quit();
                        return 500;
                    }
                    if d.saved_until.is_some_and(|t| now >= t) {
                        d.saved_until = None;
                        cx.notify();
                    }
                    if d.scroll_reset.is_some_and(|deadline| now >= deadline) {
                        d.reset_shortcuts();
                        cx.notify();
                    }
                    if !d.filter.is_empty() && d.typed.elapsed() >= SHORTCUT_IDLE {
                        d.filter.clear();
                        d.index_apps();
                        cx.notify();
                    }
                    let l = &d.layout;
                    if !l.widgets[HERO].visible || l.paused || d.frames().len() < 2 {
                        return 300;
                    }
                    if l.auto_pause {
                        if now >= probe {
                            visible = !native::covered(id);
                            probe = now + Duration::from_millis(400);
                        }
                        if !visible {
                            return 300;
                        }
                    }
                    let fps = if l.battery_saver && matches!(d.state.battery, Some((_, false))) {
                        l.fps.min(8)
                    } else {
                        l.fps
                    };
                    d.frame = d.frame.wrapping_add(1);
                    d.dirty = true;
                    App::notify(cx, d.layers[HERO_LAYER].entity_id());
                    1000 / fps as u64
                }) else {
                    break;
                };
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
            }
        })
        .detach();
    }
    fn frames(&self) -> &hero::Frames {
        if self.layout.imported {
            if let Some(f) = &self.pending {
                return f;
            }
            if !self.custom.is_empty() {
                return &self.custom;
            }
        }
        &self.ocean
    }
    fn render_hero(&mut self, r: Rect, window: &mut Window) -> Div {
        if self.dirty && !self.frames().is_empty() {
            let l = &self.layout;
            let len = self.frames().len();
            let mut i = if l.ping_pong && len > 1 {
                let k = self.frame % (2 * len - 2);
                k.min(2 * len - 2 - k)
            } else {
                self.frame % len
            };
            if l.reverse {
                i = len - 1 - i;
            }
            let target = [r.w, r.h].map(|v| (v * window.scale_factor()).round() as usize);
            let next = hero::raster(
                self.frames(),
                i,
                l.mono,
                l.contrast,
                l.dense,
                l.detail,
                target,
            );
            if let Some(next) = next {
                if let Some(old) = self.image.replace(next) {
                    let _ = window.drop_image(old.image);
                }
            }
            self.dirty = false;
        }
        let mut v = div().size_full();
        if let Some(pic) = &self.image {
            let [x, y, w, h] = pic.bounds;
            v = v.child(
                gpui::img(pic.image.clone())
                    .object_fit(gpui::ObjectFit::Fill)
                    .absolute()
                    .left(relative(x))
                    .top(relative(y))
                    .w(relative(w))
                    .h(relative(h)),
            );
        }
        v
    }
    fn clock(&self, r: Rect) -> Div {
        let now = chrono::Local::now();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(
                div()
                    .font_family("Segoe UI")
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(r.h * 0.67))
                    .line_height(px(r.h * 0.77))
                    .child(now.format("%H:%M").to_string()),
            )
            .child(
                div()
                    .text_size(px(r.h * 0.14))
                    .text_color(rgb(0xb0b0b6))
                    .child(now.format("%A, %d %B %Y").to_string()),
            )
    }
}
impl Desktop {
    // GPUI occluding hitboxes prevent the underlying desktop from getting
    // pointer moves. Route moves from the menu and widget surfaces as well.
    fn track_drag(&mut self, e: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.note_view.drag.is_some() {
            if self.writing && e.pressed_button == Some(MouseButton::Left) {
                self.cursor = self.note_view.drag_to(xy(e.position), &self.note);
                cx.notify();
                return;
            }
            self.note_view.drag = None;
        }
        if e.pressed_button == Some(MouseButton::Left) {
            self.moving(xy(e.position), cx);
        } else if self.scrub.take().is_some() {
            cx.notify();
        }
    }
    fn drop_drag(&mut self, e: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.note_view.drag.take().is_some() && self.writing {
            self.cursor = self.note_view.drag_to(xy(e.position), &self.note);
            self.note_view.drag = None;
            cx.notify();
        }
        if self
            .edit
            .as_ref()
            .is_some_and(|edit| edit.drag.is_some() || edit.menu_drag.is_some())
        {
            self.moving(xy(e.position), cx);
            cx.notify();
        }
        if let Some(drag) = self.scrub.take() {
            self.seek(drag.position(xy(e.position).0), drag.duration, cx);
        }
        self.release();
    }
}
impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = window.viewport_size();
        self.size = (size.width.into(), size.height.into());
        // Keep the fallback while editing so Cancel and source previews stay instant.
        if self.edit.is_none()
            && self.layout.imported
            && !self.custom.is_empty()
            && !self.ocean.is_empty()
        {
            self.ocean = hero::Frames::default();
        }
        // Generate the built-in animation only when it will actually be displayed.
        if self.layout.widgets[HERO].visible && !self.ocean_loading && self.frames().is_empty() {
            self.ocean_loading = true;
            cx.spawn(async move |this, cx| {
                let ocean = cx
                    .background_executor()
                    .spawn(async { hero::generate() })
                    .await;
                let _ = this.update(cx, |d, cx| {
                    d.ocean = ocean;
                    d.ocean_loading = false;
                    d.dirty = true;
                    cx.notify();
                });
            })
            .detach();
        }
        self.layout.hero_aspect = self.frames().aspect;
        let mut root = div()
            .size_full()
            .bg(rgb(0))
            .text_color(rgb(WHITE))
            .font_family("Segoe UI")
            .text_size(px(13.))
            .overflow_hidden()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|d, e: &MouseDownEvent, w, cx| {
                    w.focus(&d.focus, cx);
                    d.start_edit(xy(e.position));
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|d, _, w, cx| {
                    w.focus(&d.focus, cx);
                    d.writing = false;
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(Self::track_drag))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::drop_drag))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::drop_drag));
        for layer in &self.layers {
            root = root.child(
                layer.clone().cached(
                    gpui::StyleRefinement::default()
                        .absolute()
                        .left(px(0.))
                        .top(px(0.))
                        .size_full(),
                ),
            );
        }
        if let Some(e) = &self.edit {
            if e.guides.0 {
                root = root.child(
                    at(self.size.0 / 2., 0.)
                        .w(px(1.))
                        .h_full()
                        .bg(rgb(0x477089)),
                );
            }
            if e.guides.1 {
                root = root.child(
                    at(0., self.size.1 / 2.)
                        .w_full()
                        .h(px(1.))
                        .bg(rgb(0x477089)),
                );
            }
            root = root.child(self.menu(cx));
        } else if !self.status.is_empty() || self.saved_until.is_some() {
            let message = if self.status.is_empty() {
                if self.preview {
                    "Preview only"
                } else {
                    "Layout saved"
                }
            } else {
                &self.status
            };
            root = root.child(
                at((self.size.0 - 170.) / 2., 24.)
                    .w(px(170.))
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(rgb(0x1b1c20))
                    .child(message.to_owned()),
            );
        }
        root
    }
}

impl Desktop {
    fn widgets(
        &mut self,
        indices: std::ops::Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut root = div().size_full();
        for i in indices {
            let widget = self.layout.widgets[i];
            if !widget.visible {
                continue;
            }
            let mut r = self.layout.rect(i, self.size);

            if i == APPS && !self.filter.is_empty() && self.edit.is_none() {
                root = root.child(
                    at(r.x, (r.y - 36.).max(0.))
                        .w(px(40.))
                        .h(px(32.))
                        .rounded(px(8.))
                        .bg(rgb(0x303033))
                        .flex()
                        .items_center()
                        .justify_center()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(18.))
                        .child(self.filter.to_uppercase()),
                );
            }
            let body = match i {
                APPS => self.shortcuts(cx),
                CLOCK => self.clock(r),
                HERO => self.render_hero(r, window),
                MUSIC => self.music(r, cx),
                NOTE => self.notes(&mut r, window, cx),
                _ => unreachable!(),
            };
            let mut box_view = at(r.x, r.y)
                .w(px(r.w))
                .h(px(r.h))
                .child(div().size_full().opacity(widget.opacity).child(body));
            if let Some(e) = &self.edit {
                let active = i == e.selected;
                box_view = box_view.child(
                    div()
                        .absolute()
                        .top(px(0.))
                        .left(px(0.))
                        .size_full()
                        .occlude()
                        .on_mouse_move(cx.listener(Self::track_drag))
                        .rounded(px(if matches!(i, MUSIC | NOTE) {
                            PANEL_RADIUS
                        } else {
                            12.
                        }))
                        .when(i != NOTE, |v| {
                            v.border_1()
                                .border_color(rgb(if active { 0x86bafa } else { 0x47474a }))
                        })
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |d, e: &MouseDownEvent, _, cx| {
                                let p = xy(e.position);
                                if let Some(edit) = &mut d.edit {
                                    edit.selected = i;
                                    edit.menu_drag = None;
                                    edit.drag = Some((
                                        p,
                                        p.0 > r.x + r.w - 27. && p.1 > r.y + r.h - 27.,
                                        r,
                                    ));
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(5.))
                                .bottom(px(3.))
                                .text_color(rgb(0xa5acb7))
                                .child("◢"),
                        ),
                );
            }
            root = root.child(box_view);
        }
        root
    }
}
