#![windows_subsystem = "windows"]
#[allow(dead_code)]
mod apps;
mod autohide;
mod bluetooth;
mod desktop;
mod devices;
mod dock;
mod form;
mod host;
mod output;
mod panels;
mod playback;
mod preview;
mod radio;
mod wheel;
mod wifi;
mod winkey;
use panels::{Details, Panel};
#[allow(dead_code)]
mod media;
mod service;
mod start;
mod taskbar;
mod tasks;
mod tray_window;
mod updater;
#[allow(dead_code)]
mod winsys;

use gpui::{
    div, prelude::*, px, relative, rgb, size, Bounds, Context, Div, FontWeight, MouseButton,
    MouseDownEvent, MouseMoveEvent, SharedString, Window, WindowBounds, WindowKind, WindowOptions,
};
use service::{Command, Event, Snapshot, SPOTIFY};
use std::sync::mpsc::Sender;

const WIDTH: f32 = 684.;
const SURFACE_HEIGHT: f32 = BASE + 8. + 655.;
const BASE: f32 = dock::HEIGHT;
const LEFT: f32 = 182.;
const TRACK: f32 = 420.;
const DIM: u32 = 0xaaaaaa;
const WHITE: u32 = 0xf3f3f3;

const TOAST_W: f32 = 160.;
const TOAST_H: f32 = 42.;
const TOAST_SPACE: f32 = TOAST_H + 8.;

const UPDATE_W: f32 = 296.;
const UPDATE_H: f32 = 82.;
const UPDATE_SPACE: f32 = UPDATE_H + 8.;

struct MicToast {
    status: Option<bool>,
    // Replacing the toast drops its old expiry task, restarting the countdown.
    _expiry: gpui::Task<()>,
}

fn mic_label(status: Option<bool>) -> (&'static str, u32) {
    match status {
        Some(true) => ("Mic Muted", 0x686868),
        Some(false) => ("Mic Active", WHITE),
        None => ("Mic unavailable", DIM),
    }
}

// Animate the GPUI contents and native click region together. Panels stay anchored.
#[derive(Default)]
struct RevealSlide {
    shown: bool,
    started: Option<std::time::Instant>,
    from: f32,
}

impl RevealSlide {
    fn active(&self) -> bool {
        self.shown || self.started.is_some()
    }
    fn position(&self, now: std::time::Instant) -> f32 {
        let target = if self.shown { 0. } else { BASE - 1. };
        let Some(start) = self.started else {
            return target;
        };
        let t = (now.saturating_duration_since(start).as_secs_f32() / 0.16).min(1.);
        let eased = if self.shown {
            1. - (1. - t).powi(3)
        } else {
            t * t
        };
        self.from + (target - self.from) * eased
    }
    fn offset(&mut self, shown: bool, animate: bool, now: std::time::Instant) -> f32 {
        if shown != self.shown {
            // Reverse from the interpolated position if the pointer comes back.
            self.from = self.position(now);
            self.shown = shown;
            self.started = Some(now);
        }
        if !animate
            || self.started.is_some_and(|t| {
                now.saturating_duration_since(t) >= std::time::Duration::from_millis(160)
            })
        {
            self.started = None;
        }
        if self.active() {
            self.position(now)
        } else {
            0.
        }
    }
}

#[test]
fn hide_slides_and_can_reverse() {
    use std::time::{Duration, Instant};
    let t = Instant::now();
    let mut slide = RevealSlide::default();
    slide.offset(true, false, t);
    assert_eq!(slide.offset(false, true, t), 0.);
    let mid = t + Duration::from_millis(80);
    let y = slide.offset(false, true, mid);
    assert!(y > 0. && y < BASE && slide.active());
    assert_eq!(slide.offset(true, true, mid), y);
    assert!(slide.offset(true, true, mid + Duration::from_millis(40)) < y);
    slide.offset(false, true, t + Duration::from_millis(300));
    slide.offset(false, true, t + Duration::from_millis(460));
    assert!(!slide.active());
    slide.offset(true, true, t + Duration::from_millis(500));
    slide.offset(false, false, t + Duration::from_millis(505));
    assert!(!slide.active());
}
#[test]
fn reveal_stops_and_respects_reduced_motion() {
    use std::time::{Duration, Instant};
    let now = Instant::now();
    let mut anim = RevealSlide::default();
    assert_eq!(anim.offset(false, true, now), 0.);
    let initial = anim.offset(true, true, now);
    let mid = anim.offset(true, true, now + Duration::from_millis(80));
    assert!(mid > 0. && mid < initial);
    assert_eq!(
        anim.offset(true, true, now + Duration::from_millis(170)),
        0.
    );
    assert!(anim.started.is_none());
    anim.offset(false, true, now);
    assert_eq!(anim.offset(true, false, now), 0.);
    assert_eq!(anim.offset(true, true, now), 0.);
}

struct Bar {
    slide: RevealSlide,
    task_visibility: Sender<bool>,
    volume_feedback: Option<gpui::Task<()>>,
    spotify_drag: Option<u32>,
    hover: Option<preview::Hover>,
    toast: Option<MicToast>,
    update: Option<updater::Status>,
    update_prompt: bool,
    items: Vec<tasks::Item>,
    icons: tasks::Icons,

    host: host::Host,
    state: Snapshot,
    send: Sender<Command>,
    panel: Panel,
    details: Details,
    radio_pending: Option<radio::Kind>,
    visible: bool,
    dragging: Option<String>,
    wheel: wheel::Wheel,
    warning: String,
}

fn percent(x: f32) -> u32 {
    ((x - LEFT) / TRACK * 100.).round().clamp(0., 100.) as u32
}

fn battery_level(pct: Option<u8>, plugged: bool) -> Div {
    let label = pct
        .map(|n| format!("{n}%"))
        .unwrap_or_else(|| "—".to_owned());
    let level = pct.unwrap_or(0) as f32 / 100.;
    let outline = div()
        .w(px(20.))
        .h(px(11.))
        .rounded(px(3.))
        .border_1()
        .border_color(rgb(DIM))
        .p(px(1.))
        .child(
            div()
                .h_full()
                .w(px(16. * level))
                .rounded(px(1.))
                .bg(rgb(WHITE)),
        );
    let mut row = div().flex().items_center().text_size(px(12.));
    if plugged {
        row = row.child(
            div()
                .font_family("Segoe UI Symbol")
                .text_size(px(13.))
                .mr(px(2.))
                .child("⚡"),
        );
    }
    row.child(outline)
        .child(div().w(px(2.)).h(px(5.)).bg(rgb(DIM)).mr(px(5.)))
        .child(label)
}

// The glyph describes the action available on the next click.
fn playback_action(playing: bool) -> (&'static str, &'static str) {
    if playing {
        ("\u{e769}", "pause")
    } else {
        ("\u{e768}", "play")
    }
}
#[test]
fn player_buttons_match_actions() {
    assert_eq!(playback_action(true), ("\u{e769}", "pause"));
    assert_eq!(playback_action(false), ("\u{e768}", "play"));
}
#[test]
#[ignore = "reads the active Spotify session without changing playback"]
fn native_spotify_indicator() {
    crate::winsys::com_init();
    let playing = crate::media::playback_state()
        .expect("Windows playback query failed")
        .expect("no Spotify session");
    let glyph = playback_action(playing).0;
    println!(
        "Playing {playing}. Action glyph {:x}",
        glyph.chars().next().unwrap() as u32
    );
    assert_eq!(glyph, if playing { "\u{e769}" } else { "\u{e768}" });
}

const MUSIC_SLIDER_X: f32 = 74.;
const MUSIC_SLIDER_WIDTH: f32 = 254.;
fn music_percent(x: f32) -> u32 {
    ((x - MUSIC_SLIDER_X) * 100. / MUSIC_SLIDER_WIDTH)
        .round()
        .clamp(0., 100.) as u32
}
#[test]
fn spotify_slider_clamps_and_round_trips() {
    assert_eq!(music_percent(-20.), 0);
    assert_eq!(music_percent(dock::LEFT), 100);
    for v in 0..=100 {
        assert_eq!(
            music_percent(MUSIC_SLIDER_X + MUSIC_SLIDER_WIDTH * v as f32 / 100.),
            v
        );
    }
}

impl Bar {
    fn show_volume(&mut self, cx: &mut Context<Self>) {
        if self.state.spotify_volume().is_none() || self.spotify_drag.is_some() {
            return;
        }
        let delay = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(1500));
        self.volume_feedback = Some(cx.spawn(async move |this, cx| {
            delay.await;
            let _ = this.update(cx, |bar, cx| {
                bar.volume_feedback = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn drag_spotify(&mut self, x: f32, cx: &mut Context<Self>) {
        let value = music_percent(x);
        if self.spotify_drag != Some(value) {
            self.volume_feedback = None;
            self.spotify_drag = Some(value);
            let _ = self.send.send(Command::Set(SPOTIFY.into(), value));
            cx.notify();
        }
    }
    fn release_spotify(&mut self, cx: &mut Context<Self>) {
        if self.spotify_drag.take().is_some() {
            self.show_volume(cx);
        }
    }
    fn spotify_slider(&self, level: u32, cx: &mut Context<Self>) -> Div {
        let fill = MUSIC_SLIDER_WIDTH * level as f32 / 100.;
        div()
            .size_full()
            .flex()
            .items_center()
            .pl(px(MUSIC_SLIDER_X - 41.))
            .child(
                div()
                    .relative()
                    .w(px(MUSIC_SLIDER_WIDTH))
                    .h(px(32.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .w_full()
                            .h(px(4.))
                            .bg(rgb(0x414141))
                            .rounded_full()
                            .child(div().h_full().w(px(fill)).rounded_full().bg(rgb(WHITE))),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(fill - 5.))
                            .top(px(11.))
                            .size(px(10.))
                            .rounded_full()
                            .bg(rgb(WHITE)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|bar, e: &MouseDownEvent, _, cx| {
                            bar.drag_spotify(e.position.x.into(), cx)
                        }),
                    ),
            )
            .child(
                div()
                    .w(px(52.))
                    .text_right()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(format!("{level}%")),
            )
    }
    fn spotify_row(&self, cx: &mut Context<Self>) -> Div {
        let player = &self.state.player;
        let mut row = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .on_scroll(cx.listener(|bar, e, _, cx| {
                cx.stop_propagation();
                if bar.state.spotify_volume().is_none() || bar.spotify_drag.is_some() {
                    return;
                }
                let delta = bar.wheel.steps(SPOTIFY, e) * 2;
                if delta == 0 {
                    return;
                }
                let _ = bar.send.send(Command::Adjust(SPOTIFY.into(), delta));
                bar.show_volume(cx);
            }));
        if let Some(level) = self.spotify_drag.or_else(|| {
            self.volume_feedback
                .as_ref()
                .and_then(|_| self.state.spotify_volume())
        }) {
            return row.child(self.spotify_slider(level, cx));
        }
        let (title, artist, playing) =
            player
                .track
                .clone()
                .unwrap_or(("Spotify".into(), "No playback".into(), false));
        let cover = div()
            .size(px(32.))
            .flex_none()
            .rounded(px(5.))
            .overflow_hidden()
            .bg(rgb(0x252525))
            .flex()
            .items_center()
            .justify_center();
        let cover = if let Some(image) = &player.art {
            cover.child(
                gpui::img(image.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Cover),
            )
        } else {
            cover.text_color(rgb(DIM)).child("♫")
        };
        row = row
            .gap(px(10.))
            .pl(px(12.))
            .child(div().w(px(1.)).h(px(30.)).flex_none().bg(rgb(0x414141)))
            .child(cover.when(self.state.spotify_volume().is_some(), |v| {
                v.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|b, _, _, cx| b.show_volume(cx)),
                )
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_ellipsis()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .child(
                        div()
                            .text_ellipsis()
                            .text_size(px(11.))
                            .text_color(rgb(DIM))
                            .child(if self.warning.is_empty() {
                                artist
                            } else {
                                self.warning.clone()
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(3.))
                    .font_family("Segoe MDL2 Assets")
                    .text_size(px(15.))
                    .child(self.button("\u{e892}", Command::Playback("previous")))
                    .child(self.play_button(playing))
                    .child(self.button("\u{e893}", Command::Playback("next"))),
            );
        row
    }

    fn play_button(&self, playing: bool) -> Div {
        let (glyph, action) = playback_action(playing);
        self.button(glyph, Command::Playback(action))
    }
}
fn tray_button() -> Div {
    div()
        .w(px(24.))
        .h(px(32.))
        .flex_none()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x363636)))
        .child(
            gpui::canvas(
                |_, _, _| (),
                |bounds, _, window, _| {
                    let c = bounds.center();
                    let mut path = gpui::PathBuilder::stroke(px(1.5));
                    path.move_to(c + gpui::point(px(-4.), px(2.)));
                    path.line_to(c + gpui::point(px(0.), px(-2.)));
                    path.line_to(c + gpui::point(px(4.), px(2.)));
                    if let Ok(path) = path.build() {
                        window.paint_path(path, rgb(WHITE));
                    }
                },
            )
            .size_full(),
        )
}

fn start_button() -> Div {
    let pane = || div().size(px(7.)).bg(rgb(0xffffff));
    let row = || div().flex().gap(px(2.)).child(pane()).child(pane());
    div()
        .size(px(32.))
        .flex_none()
        .flex()
        .flex_col()
        .gap(px(2.))
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x363636)))
        .child(row())
        .child(row())
}

fn chip(label: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .h(px(32.))
        .px(px(8.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(0x363636)))
        .child(label.into())
}

impl Bar {
    fn show_mic(&mut self, status: Option<bool>, cx: &mut Context<Self>) {
        let timer = cx
            .background_executor()
            .timer(std::time::Duration::from_millis(2500));
        let expiry = cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |bar, cx| {
                bar.toast = None;
                bar.place();
                cx.notify();
            });
        });
        self.toast = Some(MicToast {
            status,
            _expiry: expiry,
        });
    }

    fn update_popup_visible(&self) -> bool {
        self.update_prompt && self.panel != Panel::Control && self.update.is_some()
    }

    fn apply_update(&mut self, release: updater::Release, cx: &mut Context<Self>) {
        self.update_prompt = false;
        let _ = self.send.send(Command::InstallUpdate(release));
        self.place();
        cx.notify();
    }

    fn handle_update(&mut self, status: updater::Status, cx: &mut Context<Self>) {
        match &status {
            updater::Status::Installing(_) => {
                taskbar::stop_guard();
                cx.quit();
                return;
            }
            updater::Status::Available(_) => {
                self.update_prompt = self.panel != Panel::Control;
            }
            updater::Status::Error(_, _) => {
                if self.panel != Panel::Control {
                    self.update_prompt = true;
                }
            }
            updater::Status::Downloading(_) => {}
        }
        self.update = Some(status);
        self.place();
        cx.notify();
    }

    fn update_popup_view(&self, x: f32, y: f32, cx: &mut Context<Self>) -> Option<Div> {
        let status = self.update.as_ref()?;
        let (title, subtitle, action): (SharedString, SharedString, Option<(&'static str, updater::Release)>) =
            match status {
                updater::Status::Available(r) => (
                    "Update available".into(),
                    format!("v{}", r.version).into(),
                    Some(("Update now", r.clone())),
                ),
                updater::Status::Downloading(r) => (
                    "Downloading update".into(),
                    format!("v{}…", r.version).into(),
                    None,
                ),
                updater::Status::Installing(v) => (
                    "Restarting to update".into(),
                    format!("v{v}…").into(),
                    None,
                ),
                updater::Status::Error(r, msg) => (
                    "Update failed".into(),
                    msg.clone().into(),
                    Some(("Retry", r.clone())),
                ),
            };
        let mut buttons = div().flex().items_center().gap(px(6.));
        if let Some((label, release)) = action {
            buttons = buttons.child(
                div()
                    .px(px(10.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .bg(rgb(0x4a9eff))
                    .hover(|s| s.bg(rgb(0x63adff)))
                    .text_color(rgb(0x0a0a0a))
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .child(label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |b, _, _, cx| b.apply_update(release.clone(), cx)),
                    ),
            );
        }
        buttons = buttons.child(
            div()
                .px(px(10.))
                .py(px(4.))
                .rounded(px(6.))
                .bg(rgb(0x282828))
                .hover(|s| s.bg(rgb(0x393939)))
                .text_color(rgb(WHITE))
                .text_size(px(12.))
                .cursor_pointer()
                .child("Later")
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|b, _, _, cx| {
                        b.update_prompt = false;
                        b.place();
                        cx.notify();
                    }),
                ),
        );
        Some(
            div()
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(UPDATE_W))
                .h(px(UPDATE_H))
                .px(px(12.))
                .py(px(10.))
                .bg(rgb(0x151515))
                .flex()
                .flex_col()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .flex_none()
                                .child(div().size(px(6.)).flex_none().rounded_full().bg(rgb(0x4a9eff)))
                                .child(
                                    div()
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title),
                                ),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .text_size(px(12.))
                                .text_color(rgb(DIM))
                                .text_ellipsis()
                                .child(subtitle),
                        ),
                )
                .child(div().flex().justify_end().child(buttons)),
        )
    }

    fn place(&mut self) {
        // The last animation frame hides the native surface once all islands have left.
        let hidden = !self.visible
            && !self.slide.active()
            && self.panel == Panel::Closed
            && self.toast.is_none()
            && !self.update_popup_visible();
        self.host.place(SURFACE_HEIGHT, hidden);
    }

    fn button(&self, label: impl Into<SharedString>, command: Command) -> Div {
        let tx = self.send.clone();
        chip(label).on_mouse_down(MouseButton::Left, move |_, _, _| {
            let _ = tx.send(command.clone());
        })
    }

    fn row(&self, key: &str, name: &str, value: u32, cx: &mut Context<Self>) -> Div {
        let key = key.to_owned();
        let channel = key.clone();
        div()
            .flex()
            .items_center()
            .h(px(42.))
            .flex_none()
            .pl(px(20.))
            .child(
                div()
                    .w(px(LEFT - 20.))
                    .text_ellipsis()
                    .child(name.to_owned()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .w(px(TRACK))
                    .h(px(32.))
                    .on_scroll(cx.listener(move |b, e, _, cx| {
                        cx.stop_propagation();
                        b.wheel.volume(&channel, e, &b.send);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, _| {
                            this.dragging = Some(key.clone());
                            let _ = this.send.send(Command::Set(
                                key.clone(),
                                percent(f32::from(e.position.x) - (this.host.width - WIDTH)),
                            ));
                        }),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(px(5.))
                            .rounded_full()
                            .bg(rgb(0x383838))
                            .child(
                                div()
                                    .h_full()
                                    .rounded_full()
                                    .bg(rgb(WHITE))
                                    .w(relative(value as f32 / 100.)),
                            ),
                    ),
            )
            .child(
                div()
                    .w(px(62.))
                    .text_right()
                    .text_color(rgb(DIM))
                    .child(format!("{value}%")),
            )
    }

    fn mixer(&self, cx: &mut Context<Self>) -> Div {
        let mut rows = div().id("channels").max_h(px(294.)).overflow_y_scroll();
        if let Some((level, muted)) = self.state.master {
            rows = rows.child(self.row(
                "",
                if muted { "Master · muted" } else { "Master" },
                level,
                cx,
            ));
        } else {
            rows = rows.child(div().pl(px(20.)).h(px(42.)).child("No output device"));
        }
        for (key, name, v) in &self.state.apps {
            rows = rows.child(self.row(key, name, *v, cx));
        }
        div()
            .bg(rgb(0x191919))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dragging = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dragging = None),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, _| {
                if e.pressed_button != Some(MouseButton::Left) {
                    this.dragging = None;
                } else if let Some(key) = &this.dragging {
                    let _ = this.send.send(Command::Set(
                        key.clone(),
                        percent(f32::from(e.position.x) - (this.host.width - WIDTH)),
                    ));
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(12.))
                    .h(px(48.))
                    .child(self.button("Mute output", Command::MasterMute))
                    .child(div().text_color(rgb(DIM)).child("VOLUME MIXER"))
                    .child(chip("Close  ×").on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.switch(Panel::Closed, cx)),
                    )),
            )
            .child(rows)
    }
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.host.width;
        let height = self.host.height;
        let top = height - BASE;
        let layout = dock::layout(width, self.items.len() + 2);
        let shown = self.visible || self.panel == Panel::Start;
        if shown != self.slide.shown {
            let _ = self.task_visibility.send(shown);
        }
        let was_active = self.slide.active();
        let offset = self
            .slide
            .offset(shown, !cx.reduce_motion(), std::time::Instant::now());
        if self.slide.started.is_some() {
            window.request_animation_frame();
        } else if was_active && !shown {
            self.volume_feedback = None;
            self.spotify_drag = None;
            self.place();
        }
        let mut shapes = vec![];
        if self.slide.active() {
            for (x, right) in [
                (0., dock::LEFT),
                (width - dock::RIGHT, width),
                (layout.x, layout.x + layout.width),
            ] {
                shapes.push([x, top + offset, right, height + offset, 28.]);
            }
        }
        let toast_x = width - TOAST_W - 12.;
        let mixer_y = if self.panel == Panel::Closed {
            top
        } else {
            top - 8. - self.panel_height()
        };
        let is_start = self.panel == Panel::Start;
        let panel_x = if is_start {
            0.
        } else {
            width - self.panel.width()
        };
        let toast_y = if is_start {
            top - TOAST_SPACE
        } else {
            mixer_y - TOAST_SPACE
        };
        if self.toast.is_some() {
            shapes.push([toast_x, toast_y, toast_x + TOAST_W, toast_y + TOAST_H, 24.]);
        }
        let update_x = width - UPDATE_W - 12.;
        let update_y = if self.toast.is_some() {
            toast_y - UPDATE_SPACE
        } else if is_start {
            top - UPDATE_SPACE
        } else {
            mixer_y - UPDATE_SPACE
        };
        if self.update_popup_visible() {
            shapes.push([
                update_x,
                update_y,
                update_x + UPDATE_W,
                update_y + UPDATE_H,
                24.,
            ]);
        }
        if self.panel != Panel::Closed {
            shapes.push([
                panel_x,
                mixer_y,
                panel_x + self.panel.width(),
                top - 8.,
                28.,
            ]);
        }
        let card = self.preview_card(&layout, top, window.scale_factor(), &mut shapes, cx);
        self.host.clip(&shapes);
        playback::set_ready(
            self.visible,
            self.state.player.track.is_some(),
            self.details.editing_wifi() || is_start,
        );
        let s = &self.state;

        let mic = match s.mic {
            Some(true) => "Mic off",
            Some(false) => "Mic on",
            None => "No mic",
        };
        let master = match s.master {
            Some((_, true)) => "Muted".into(),
            Some((v, false)) => format!("Vol {v}%"),
            None => "Audio".into(),
        };
        let mut root = div()
            .size_full()
            .on_mouse_move(cx.listener(|bar, e: &MouseMoveEvent, _, cx| {
                if bar.spotify_drag.is_some() {
                    if e.pressed_button == Some(MouseButton::Left) {
                        bar.drag_spotify(e.position.x.into(), cx);
                    } else {
                        bar.release_spotify(cx);
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|b, _, _, cx| b.release_spotify(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|b, _, _, cx| b.release_spotify(cx)),
            )
            .bg(rgb(0x101010))
            .text_color(rgb(WHITE))
            .font_family("Segoe UI")
            .text_size(px(13.))
            .flex()
            .flex_col()
            .justify_end();
        if let Some(card) = card {
            root = root.child(card);
        }
        if self.panel != Panel::Closed {
            root = root.child(
                self.panel_view(cx)
                    .absolute()
                    .top(px(mixer_y))
                    .left(px(panel_x))
                    .w(px(self.panel.width()))
                    .h(px(self.panel_height())),
            );
        }
        if let Some(toast) = &self.toast {
            let (label, color) = mic_label(toast.status);
            root = root.child(
                div()
                    .absolute()
                    .left(px(toast_x))
                    .top(px(toast_y))
                    .w(px(TOAST_W))
                    .h(px(TOAST_H))
                    .bg(rgb(0x0a0a0a))
                    .flex()
                    .items_center()
                    .pl(px(7.))
                    .gap(px(12.))
                    .child(div().w(px(4.)).h(px(28.)).rounded_full().bg(rgb(color)))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(label)),
            );
        }
        if self.update_popup_visible() {
            if let Some(popup) = self.update_popup_view(update_x, update_y, cx) {
                root = root.child(popup);
            }
        }
        root.child(
            div()
                .absolute()
                .bottom(px(-offset))
                .left(px(0.))
                .w(px(dock::LEFT))
                .h(px(48.))
                .flex_none()
                .flex()
                .items_center()
                .justify_between()
                .px(px(9.))
                .child(
                    start_button()
                        .when(is_start, |v| v.bg(rgb(0x393939)))
                        .id("start-menu")
                        .on_click(cx.listener(|bar, _, _, cx| bar.switch(Panel::Start, cx))),
                )
                .child(self.spotify_row(cx)),
        )
        .child(self.middle(&layout, offset))
        .child(
            div()
                .absolute()
                .bottom(px(-offset))
                .right(px(0.))
                .w(px(dock::RIGHT))
                .h(px(48.))
                .flex()
                .items_center()
                .justify_between()
                .px(px(6.))
                .when(
                    self.slide.active() && taskbar::overflow_button().is_some(),
                    |row| {
                        row.child(tray_button().id("hidden-tray-icons").on_click(cx.listener(
                            move |bar, _, _, cx| {
                                if bar.panel != Panel::Closed {
                                    bar.switch(Panel::Closed, cx);
                                }
                                let anchor = bar.host.screen(width - dock::RIGHT + 18., top - 8.);
                                taskbar::toggle_overflow(anchor, bar.host.screen(width, top).0);
                            },
                        )))
                    },
                )
                .child(self.button(mic, Command::Mic).px(px(5.)))
                .child(
                    chip(master)
                        .px(px(5.))
                        .on_scroll(cx.listener(|b, e, _, cx| {
                            cx.stop_propagation();
                            b.wheel.volume("", e, &b.send);
                        }))
                        .bg(rgb(if self.panel == Panel::Control {
                            0x393939
                        } else {
                            0x252525
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|b, _, _, cx| b.switch(Panel::Control, cx)),
                        ),
                )
                .when_some(s.battery, |bar, (pct, plugged)| {
                    bar.child(battery_level(pct, plugged))
                })
                .child(
                    chip(s.clock.clone())
                        .px(px(5.))
                        .font_family("Consolas")
                        .bg(rgb(if self.panel == Panel::Calendar {
                            0x393939
                        } else {
                            0x101010
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|b, _, _, cx| b.switch(Panel::Calendar, cx)),
                        ),
                ),
        )
    }
}

// Windows releases the last handle even if the process crashes.
fn claim_instance(name: windows::core::PCWSTR) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{FromRawHandle, OwnedHandle};
    use windows::Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS},
        System::Threading::CreateMutexW,
    };
    unsafe {
        let handle = CreateMutexW(None, false, name).ok()?;
        let exists = GetLastError() == ERROR_ALREADY_EXISTS;
        let guard = OwnedHandle::from_raw_handle(handle.0);
        (!exists).then_some(guard)
    }
}

#[test]
fn duplicate_launch_releases_only_its_own_handle() {
    let name = windows::core::HSTRING::from(format!(
        "Local\\MinimalisticDesktop.Test.{}",
        std::process::id()
    ));
    let key = windows::core::PCWSTR(name.as_ptr());
    let first = claim_instance(key).unwrap();
    assert!(claim_instance(key).is_none());
    assert!(claim_instance(key).is_none());
    drop(first);
    assert!(claim_instance(key).is_some());
}

fn main() {
    let Some(_instance) = claim_instance(windows::core::w!("Local\\MinimalisticDesktop.GPUI"))
    else {
        return;
    };
    gpui_platform::application().run(|cx| {
        let bounds = cx.primary_display().unwrap().bounds();
        let preview = std::env::args().any(|arg| arg == "--desktop-preview");
        let overlay = preview
            || !std::env::args().any(|arg| matches!(arg.as_str(), "--dock-only" | "--smoke-test"));
        // Only the latest desktop snapshot matters while the UI is busy.
        let (mirror, updates) = async_channel::bounded(1);

        let options = WindowOptions {
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            show: false,
            is_movable: false,
            is_minimizable: false,
            is_resizable: false,
            window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                gpui::point(px(8.), bounds.size.height - px(SURFACE_HEIGHT + 4.)),
                size(bounds.size.width - px(16.), px(SURFACE_HEIGHT)),
            ))),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| {
            cx.new(|cx| {
                let (task_visibility, visibility) = std::sync::mpsc::channel();
                let (send, events) = service::start(window.scale_factor(), visibility);
                if overlay {
                    let desktop_send = send.clone();
                    cx.defer(move |cx| desktop::open(cx, bounds, desktop_send, updates, preview));
                }
                cx.spawn(async move |this, cx| {
                    while let Ok(event) = events.recv().await {
                        if this
                            .update(cx, |bar: &mut Bar, cx| {
                                let background = matches!(
                                    &event,
                                    Event::Media(_) | Event::State(_) | Event::Tasks(..)
                                );
                                match event {
                                    Event::Tasks(items, icons) => {
                                        for (path, image) in &bar.icons {
                                            if !icons.contains_key(path) {
                                                if let Some(old) = image {
                                                    cx.drop_image(old.clone(), None);
                                                }
                                            }
                                        }
                                        bar.items = items;
                                        bar.icons = icons;
                                    }

                                    Event::MicStatus(status) => bar.show_mic(status, cx),
                                    Event::Update(status) => return bar.handle_update(status, cx),
                                    Event::Pointer(cursor) => return bar.hover_task(cursor, cx),
                                    Event::Reveal(visible) => bar.visible = visible,
                                    Event::Preview(panel) => return bar.switch(panel, cx),
                                    Event::Bluetooth => return bar.show_bluetooth(cx),
                                    Event::Wifi => return bar.show_wifi(cx),
                                    Event::Outputs => {
                                        bar.details.outputs = true;
                                    }
                                    Event::Exit => return cx.quit(),
                                    Event::Mixer => return bar.switch(Panel::Mixer, cx),
                                    Event::Warning(w) => bar.warning.push_str(&format!("{w}  ")),
                                    Event::Media(player) => {
                                        let art_changed = bar.state.player.art != player.art;
                                        if art_changed {
                                            if let Some(old) = bar.state.player.art.take() {
                                                cx.drop_image(old, None);
                                            }
                                        }
                                        let redraw =
                                            bar.state.player.track != player.track || art_changed;
                                        bar.state.player = player;
                                        if overlay {
                                            let _ = mirror.force_send(bar.state.clone());
                                        }
                                        if !redraw {
                                            return;
                                        }
                                    }
                                    Event::State(mut state) => {
                                        state.player = bar.state.player.clone();
                                        if bar.state == state {
                                            return;
                                        }
                                        if overlay && bar.state.desktop_changed(&state) {
                                            let _ = mirror.force_send(state.clone());
                                        }
                                        bar.state = state;
                                    }
                                }
                                // Keep the latest data for the next reveal without repainting a hidden surface.
                                if background && !bar.visible && bar.panel == Panel::Closed {
                                    return;
                                }
                                bar.place();
                                cx.notify();
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                })
                .detach();
                let mut bar = Bar {
                    slide: RevealSlide::default(),
                    task_visibility,
                    volume_feedback: None,
                    spotify_drag: None,
                    hover: None,
                    toast: None,
                    update: None,
                    update_prompt: false,
                    host: host::Host::new(window),
                    items: vec![],
                    icons: tasks::Icons::new(),

                    state: Snapshot::default(),
                    send,
                    panel: Panel::Closed,
                    details: Details::default(),
                    radio_pending: None,
                    visible: false,
                    dragging: None,
                    wheel: wheel::Wheel::default(),
                    warning: String::new(),
                };
                bar.place();
                taskbar::start_guard();
                bar
            })
        })
        .detach_and_log_err(cx);
    });
    taskbar::stop_guard();
}

#[test]
fn slider_range() {
    assert_eq!(percent(LEFT - 1.), 0);
    assert_eq!(percent(LEFT + TRACK / 2.), 50);
    assert_eq!(percent(LEFT + TRACK + 1.), 100);
}

impl Bar {
    fn middle(&self, layout: &dock::Layout, offset: f32) -> impl IntoElement {
        let mut strip = div()
            .id("dock")
            .absolute()
            .bottom(px(-offset))
            .left(px(layout.x))
            .w(px(layout.width))
            .h(px(BASE));
        let side = layout.tile_width();
        for i in 0..self.items.len() + 2 {
            let x = layout.slot_left(i);
            // The parent handles clicks and hover across the whole slot. Keep
            // the visible tile inset so moving between icons never hits a gap.
            let mut button = div()
                .absolute()
                .left(px(x))
                .bottom(px(0.))
                .w(px(layout.slot))
                .h(px(BASE))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .group("dock-slot")
                .child(
                    div()
                        .absolute()
                        .left(px((layout.slot - side) / 2.))
                        .top(px(7.))
                        .w(px(side))
                        .h(px(34.))
                        .rounded(px(9.))
                        .group_hover("dock-slot", |s| s.bg(rgb(0x292929))),
                );
            if let Some(app) = self.items.get(i) {
                let item = app.clone();
                let another = item.clone();
                button = button
                    .on_mouse_down(MouseButton::Left, move |_, _, _| tasks::click(&item, false))
                    .on_mouse_down(MouseButton::Middle, move |_, _, _| {
                        tasks::click(&another, true)
                    });
                if let Some(Some(icon)) = self.icons.get(&app.path) {
                    button = button.child(gpui::img(icon.clone()).size(px(22_f32.min(side))));
                } else {
                    button = button
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_size(px(12_f32.min(side * 0.65)))
                        .child(dock::label(&app.name));
                }
                if app.hwnd != 0 {
                    let w = side.min(if app.active { 16. } else { 6. });
                    button = button.child(
                        div()
                            .absolute()
                            .bottom(px(3.))
                            .left(px((layout.slot - w) / 2.))
                            .h(px(2.))
                            .w(px(w))
                            .rounded_full()
                            .bg(rgb(if app.active { WHITE } else { DIM })),
                    );
                }
            } else {
                let bin = i == self.items.len();
                if bin && i > 0 {
                    strip = strip.child(
                        div()
                            .absolute()
                            .bottom(px(13.))
                            .left(px(x))
                            .w(px(1.))
                            .h(px(22.))
                            .bg(rgb(0x444444)),
                    );
                }
                button = button
                    .font_family("Segoe MDL2 Assets")
                    .text_size(px(17_f32.min(side * 0.65)))
                    .text_color(rgb(0xdadada))
                    .child(if bin { "\u{e74d}" } else { "\u{e896}" })
                    .on_mouse_down(MouseButton::Left, move |_, _, _| {
                        winsys::spawn_com(move || {
                            winsys::launch(if bin {
                                "shell:RecycleBinFolder"
                            } else {
                                "shell:Downloads"
                            })
                        })
                    });
            }
            strip = strip.child(button);
        }
        strip
    }
}
