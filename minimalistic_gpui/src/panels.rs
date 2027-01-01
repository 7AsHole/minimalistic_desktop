use super::*;
use crate::radio::{Kind, State};
#[path = "picker.rs"]
mod picker;
use chrono::{Datelike, Local, Months, NaiveDate};
use std::time::Duration;

// Start can lose the foreground before the first timer tick. A native
// Start takeover wins immediately. Allow a brief activation delay for games.
fn dismiss_start(had_focus: bool, focused: bool, native_visible: bool, age: Duration) -> bool {
    let settled = age >= Duration::from_millis(240);
    if focused {
        // Native Start can still be animating away when our search box opens.
        native_visible && settled
    } else {
        had_focus || native_visible || settled
    }
}

#[test]
fn start_focus_races() {
    let early = Duration::from_millis(60);
    let late = Duration::from_millis(300);
    assert!(dismiss_start(false, false, true, early));
    assert!(!dismiss_start(false, false, false, early));
    assert!(dismiss_start(false, false, false, late));
    assert!(dismiss_start(true, false, false, early));
    assert!(!dismiss_start(false, true, true, early));
    assert!(dismiss_start(true, true, true, late));
    assert!(!dismiss_start(true, true, false, late));
}

pub const W: f32 = 360.;
const SURFACE: u32 = 0x202020;
// WMI is slow. Serialize writes and send only the last level of a wheel burst.
fn queue_brightness(value: u32) {
    use std::sync::{mpsc, OnceLock};
    static WORKER: OnceLock<mpsc::Sender<u32>> = OnceLock::new();
    let tx = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            while let Ok(mut latest) = rx.recv() {
                while let Ok(next) = rx.recv_timeout(Duration::from_millis(140)) {
                    latest = next;
                }
                winsys::set_brightness(latest);
            }
        });
        tx
    });
    let _ = tx.send(value);
}
const TRACK_START: f32 = 64.;
const TRACK_LENGTH: f32 = 228.;

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Panel {
    #[default]
    Closed,
    Mixer,
    Control,
    Calendar,
    Start,
}
impl Panel {
    pub fn next(self, requested: Self) -> Self {
        if self == requested {
            Self::Closed
        } else {
            requested
        }
    }
    pub fn width(self) -> f32 {
        if self == Self::Start {
            642.
        } else if self == Self::Mixer {
            WIDTH
        } else {
            W
        }
    }
}

#[derive(Default)]
pub struct Details {
    pub start: start::Start,
    radio_error: Option<(Kind, &'static str)>,
    devices: devices::Devices,

    brightness: Option<u32>,
    light_ready: bool,
    pub outputs: bool,
    picker: picker::Picker,
    selected: Option<NaiveDate>,
    worker: Option<gpui::Task<()>>,
    watch: Option<gpui::Task<()>>,
    drag: Option<bool>,
}

impl Details {
    pub fn editing_wifi(&self) -> bool {
        self.picker.form.is_some()
    }
}
fn card(h: f32) -> Div {
    div()
        .w_full()
        .h(px(h))
        .flex_none()
        .rounded(px(12.))
        .bg(rgb(SURFACE))
        .flex()
        .items_center()
}
fn text(s: impl Into<SharedString>) -> Div {
    div().text_ellipsis().child(s.into())
}
fn muted(s: impl Into<SharedString>) -> Div {
    text(s).text_size(px(12.)).text_color(rgb(DIM))
}
fn icon(s: &'static str) -> Div {
    div()
        .font_family("Segoe MDL2 Assets")
        .text_size(px(17.))
        .child(s)
}
fn month_start(d: NaiveDate) -> NaiveDate {
    d.with_day(1).unwrap()
}
fn dates(d: NaiveDate) -> [Option<NaiveDate>; 42] {
    let first = month_start(d);
    let skip = first.weekday().num_days_from_monday() as usize;
    std::array::from_fn(|i| first.with_day((i + 1).saturating_sub(skip) as u32))
}
fn level(x: f32) -> u32 {
    ((x - TRACK_START) * 100. / TRACK_LENGTH)
        .round()
        .clamp(0., 100.) as u32
}

impl Bar {
    pub fn panel_height(&self) -> f32 {
        match self.panel {
            Panel::Closed => 0.,
            Panel::Start => self.host.available.clamp(280., 655.),
            Panel::Mixer => 48. + 42. * (self.state.apps.len() + 1).min(7) as f32,
            Panel::Calendar => 438.,
            Panel::Control => {
                368. + if self.details.outputs
                    || self.details.picker.wifi
                    || self.details.picker.bluetooth
                {
                    132.
                } else {
                    0.
                } + if self.update.is_some() { 48. } else { 0. }
            }
        }
    }
    pub fn switch(&mut self, requested: Panel, cx: &mut Context<Self>) {
        let was_mixer = self.panel == Panel::Mixer;
        self.panel = self.panel.next(requested);
        self.dragging = None;

        self.details.start.release(cx);
        self.details = Details::default();
        if was_mixer != (self.panel == Panel::Mixer) {
            let _ = self
                .send
                .send(Command::Expanded(self.panel == Panel::Mixer));
        }
        if self.panel == Panel::Control {
            self.update_prompt = false;
            let rx = devices::watch();
            self.details.worker = Some(cx.spawn(async move |this, cx| {
                while let Ok(update) = rx.recv().await {
                    if this
                        .update(cx, |bar, cx| {
                            match update {
                                devices::Update::Devices(d) => {
                                    if d.radios.sampled >= bar.details.devices.radios.sampled {
                                        bar.details.devices = d;
                                    }
                                    bar.refresh_bluetooth(cx);
                                }
                                devices::Update::Brightness(value) => {
                                    bar.details.brightness = value;
                                    bar.details.light_ready = true;
                                }
                            }
                            cx.notify();
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        self.place();
        if self.panel == Panel::Start {
            self.open_start_panel(cx);
        }
        if self.panel != Panel::Closed {
            let hwnd = self.host.handle;
            let smoke = std::env::args().any(|s| s == "--smoke-test");
            let calendar = self.panel == Panel::Calendar;
            let start = self.panel == Panel::Start;
            // Capture activation synchronously. A quick Ctrl+Esc can move focus
            // to Windows Search before our first timer tick or Start animation.
            let has_focus = move || {
                start
                    && unsafe {
                        windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow().0 as isize
                            == hwnd
                    }
            };
            let mut had_focus = has_focus();
            self.details.watch = Some(cx.spawn(async move |this, cx| {
                let mut last = Local::now().timestamp();
                let mut pressed = false;
                let opened = std::time::Instant::now();
                let mut native_start = taskbar::StartMenu::default();

                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(60))
                        .await;
                    let (click, escape, outside) = host::dismiss_input(hwnd);
                    let focused = has_focus();
                    let dismiss = !smoke
                        && ((!start && escape)
                            || (click && !pressed && outside)
                            || (start
                                && dismiss_start(
                                    had_focus,
                                    focused,
                                    native_start.visible(),
                                    opened.elapsed(),
                                )));
                    had_focus = focused;
                    pressed = click;
                    let now = Local::now().timestamp();
                    if dismiss || (calendar && last != now) {
                        last = now;
                        if this
                            .update(cx, |bar, cx| {
                                if dismiss {
                                    bar.switch(Panel::Closed, cx);
                                } else {
                                    cx.notify();
                                }
                            })
                            .is_err()
                            || dismiss
                        {
                            break;
                        }
                    }
                }
            }));
        }

        cx.notify();
    }
    fn settings(&self, view: Div, target: &'static str, cx: &mut Context<Self>) -> Div {
        view.cursor_pointer()
            .hover(|s| s.bg(rgb(0x303030)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.switch(Panel::Closed, cx);
                    winsys::spawn_com(move || winsys::launch(target));
                }),
            )
    }
    fn header(&self, title: impl Into<SharedString>, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(36.))
            .px(px(4.))
            .child(
                text(title)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.)),
            )
            .child(chip("×").text_size(px(18.)).on_mouse_down(
                MouseButton::Left,
                cx.listener(|b, _, _, cx| b.switch(Panel::Closed, cx)),
            ))
    }
    fn calendar(&self, cx: &mut Context<Self>) -> Div {
        let now = Local::now();
        let today = now.date_naive();
        let selected = self.details.selected.unwrap_or(today);
        let step = |forward: bool, cx: &mut Context<Self>| {
            chip(if forward { "›" } else { "‹" })
                .w(px(34.))
                .text_size(px(21.))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |b, _, _, cx| {
                        let date = b
                            .details
                            .selected
                            .unwrap_or_else(|| Local::now().date_naive());
                        b.details.selected = if forward {
                            date.checked_add_months(Months::new(1))
                        } else {
                            date.checked_sub_months(Months::new(1))
                        }
                        .or(Some(date));
                        cx.notify();
                    }),
                )
        };
        let mut grid = div().flex().flex_col().w_full();
        let mut days = div().flex().h(px(26.));
        for day in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"] {
            days = days.child(muted(day).w(px(48.)).text_center());
        }
        grid = grid.child(days);
        for week in dates(selected).chunks(7) {
            let mut row = div().flex().h(px(37.));
            for &date in week {
                let mut cell = div().w(px(48.)).flex().items_center().justify_center();
                if let Some(d) = date {
                    let mut circle = div()
                        .size(px(33.))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(d.day().to_string())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |b, _, _, cx| {
                                b.details.selected = Some(d);
                                cx.notify();
                            }),
                        );
                    if d == selected {
                        circle = circle
                            .bg(rgb(WHITE))
                            .text_color(rgb(0x141414))
                            .font_weight(FontWeight::SEMIBOLD);
                    } else {
                        circle = circle.hover(|s| s.bg(rgb(0x373737)));
                        if d == today {
                            circle = circle.border_1().border_color(rgb(DIM));
                        }
                    }
                    cell = cell.child(circle);
                }
                row = row.child(cell);
            }
            grid = grid.child(row);
        }
        div()
            .size_full()
            .p(px(12.))
            .bg(rgb(0x151515))
            .flex()
            .flex_col()
            .justify_between()
            .child(self.header(selected.format("%A, %d %B %Y").to_string(), cx))
            .child(
                div()
                    .flex()
                    .h(px(36.))
                    .items_center()
                    .justify_between()
                    .child(step(false, cx))
                    .child(
                        text(selected.format("%B %Y").to_string())
                            .font_weight(FontWeight::SEMIBOLD),
                    )
                    .child(step(true, cx)),
            )
            .child(grid)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.))
                    .h(px(42.))
                    .child(
                        text(now.format("%H:%M:%S").to_string())
                            .font_family("Consolas")
                            .text_size(px(22.)),
                    )
                    .child(chip("Today").bg(rgb(SURFACE)).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|b, _, _, cx| {
                            b.details.selected = None;
                            cx.notify();
                        }),
                    )),
            )
            .child(self.settings(
                card(36.).justify_center().child("Date and time settings"),
                "ms-settings:dateandtime",
                cx,
            ))
    }

    fn set_level(&mut self, light: bool, x: f32, cx: &mut Context<Self>) {
        let value = level(x - self.host.width + W);
        if light {
            self.details.brightness = Some(value);
        } else {
            if let Some((v, _)) = &mut self.state.master {
                *v = value;
            }
            let _ = self.send.send(Command::Set(String::new(), value));
        }
        cx.notify();
    }
    fn finish_drag(&mut self) {
        if self.details.drag.take() == Some(true) {
            if let Some(v) = self.details.brightness {
                queue_brightness(v);
            }
        }
    }
    fn slider(&self, light: bool, value: u32, cx: &mut Context<Self>) -> Div {
        let muted = self.state.master.is_some_and(|(_, m)| m);
        let mut symbol = div()
            .w(px(42.))
            .h(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .child(icon(if light {
                "\u{e706}"
            } else if muted {
                "\u{e74f}"
            } else {
                "\u{e767}"
            }));
        if !light {
            let tx = self.send.clone();
            symbol = symbol
                .cursor_pointer()
                .hover(|s| s.bg(rgb(0x383838)))
                .on_mouse_down(MouseButton::Left, move |_, _, _| {
                    let _ = tx.send(Command::MasterMute);
                });
        }
        div()
            .flex()
            .items_center()
            .w_full()
            .pl(px(10.))
            .h(px(36.))
            .child(symbol)
            .child(
                div()
                    .w(px(TRACK_LENGTH))
                    .h(px(32.))
                    .on_scroll(cx.listener(move |b, e, _, cx| {
                        cx.stop_propagation();
                        if light {
                            let delta = b.wheel.steps("brightness", e) * 5;
                            if let Some(current) = b.details.brightness {
                                let new = wheel::shifted(current, delta);
                                if current != new {
                                    b.details.brightness = Some(new);
                                    queue_brightness(new);
                                    cx.notify();
                                }
                            }
                        } else {
                            b.wheel.volume("", e, &b.send);
                        }
                    }))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |b, e: &MouseDownEvent, _, cx| {
                            b.details.drag = Some(light);
                            b.set_level(light, e.position.x.into(), cx);
                        }),
                    )
                    .child(
                        div()
                            .rounded_full()
                            .w_full()
                            .h(px(5.))
                            .bg(rgb(0x484848))
                            .child(
                                div()
                                    .rounded_full()
                                    .h_full()
                                    .w(relative(value as f32 / 100.))
                                    .bg(rgb(if !light && muted { DIM } else { WHITE })),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-4.))
                                    .left(px((TRACK_LENGTH - 13.) * value as f32 / 100.))
                                    .size(px(13.))
                                    .rounded_full()
                                    .bg(rgb(WHITE)),
                            ),
                    ),
            )
            .child(muted_text(value))
    }
    pub(super) fn change_radio(&mut self, kind: Kind, target: bool, cx: &mut Context<Self>) {
        if self.radio_pending.is_some()
            || self.details.picker.busy
            || self.details.devices.radios.get(kind).target() != Some(target)
        {
            return;
        }
        // The first access request may need a Windows consent prompt on the UI thread.
        let Ok(access) = windows::Devices::Radios::Radio::RequestAccessAsync() else {
            self.details.radio_error = Some((kind, "Access denied"));
            cx.notify();
            return;
        };
        self.radio_pending = Some(kind);
        self.details.radio_error = None;
        if (kind == Kind::Wifi && self.details.picker.wifi)
            || (kind == Kind::Bluetooth && self.details.picker.bluetooth)
        {
            self.details.picker = picker::Picker::default();
            self.place();
        }
        let (tx, rx) = async_channel::bounded(1);
        winsys::spawn_com(move || {
            let result = radio::set(access, kind, target);
            let _ = tx.send_blocking((result, radio::read()));
        });
        cx.spawn(async move |this, cx| {
            let response = rx.recv().await;
            let _ = this.update(cx, |bar, cx| {
                bar.radio_pending = None;
                if bar.panel != Panel::Control {
                    return;
                }
                match response {
                    Ok((result, snapshot)) => {
                        bar.details.devices.radios = snapshot;
                        if let Err(error) = result {
                            bar.details.radio_error = Some((kind, error));
                        } else if kind == Kind::Wifi {
                            bar.details.devices.network = "On".into();
                        } else {
                            bar.details.devices.bluetooth = "On".into();
                        }
                    }
                    Err(_) => bar.details.radio_error = Some((kind, "Try again")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn radio_tile(&self, kind: Kind, cx: &mut Context<Self>) -> Div {
        let d = &self.details;
        let wifi = kind == Kind::Wifi;
        let state = d.devices.radios.get(kind);
        let pending = self.radio_pending == Some(kind);
        let label = if pending {
            "Switching…"
        } else if let Some((_, msg)) = d.radio_error.filter(|(k, _)| *k == kind) {
            msg
        } else {
            match state {
                State::Loading => "Checking…",
                State::Unavailable => "Unavailable",
                State::Blocked => "Disabled",
                State::Off => "Off",
                State::On if wifi => &d.devices.network,
                State::On => &d.devices.bluetooth,
            }
        };
        let open = div()
            .flex()
            .items_center()
            .w(px(118.))
            .h_full()
            .pl(px(10.))
            .gap(px(7.))
            .rounded(px(10.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0x303030)))
            .child(icon(if wifi { "\u{e701}" } else { "\u{e702}" }))
            .child(
                div()
                    .w(px(80.))
                    .child(text(kind.name()).font_weight(FontWeight::SEMIBOLD))
                    .child(muted(label.to_owned())),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |b, _, _, cx| {
                    if b.radio_pending.is_some() {
                        return;
                    }
                    if wifi {
                        b.show_wifi(cx);
                    } else {
                        b.show_bluetooth(cx);
                    }
                }),
            );
        let on = state == State::On;
        let enabled = state.target().is_some() && self.radio_pending.is_none() && !d.picker.busy;
        let mut track = div()
            .w(px(34.))
            .h(px(20.))
            .rounded_full()
            .flex()
            .items_center()
            .px(px(3.))
            .bg(rgb(if pending {
                0x777777
            } else if on {
                WHITE
            } else {
                0x505050
            }));
        if on {
            track = track.justify_end();
        }
        let knob = div()
            .size(px(14.))
            .rounded_full()
            .bg(rgb(if on { 0x151515 } else { WHITE }));
        let mut switch = div()
            .w(px(46.))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .child(track.child(knob));
        if enabled {
            switch = switch.cursor_pointer().hover(|s| s.bg(rgb(0x353535)));
        } else {
            switch = switch.opacity(0.55);
        }
        card(58.)
            .w(px(164.))
            .child(open)
            .child(
                switch
                    .id(kind.name())
                    .on_click(cx.listener(move |b, _, _, cx| {
                        if enabled {
                            b.change_radio(kind, !on, cx);
                        }
                    })),
            )
    }
    fn control(&self, cx: &mut Context<Self>) -> Div {
        if self.details.picker.form.is_some() {
            return self.join_view(cx);
        }
        let d = &self.details;
        let (title, artist, playing) = self.state.player.track.clone().unwrap_or((
            "Spotify".into(),
            "No playback".into(),
            false,
        ));
        let mut art = div()
            .size(px(46.))
            .rounded(px(7.))
            .overflow_hidden()
            .bg(rgb(0x313131))
            .flex()
            .items_center()
            .justify_center();
        if let Some(pic) = &self.state.player.art {
            art = art.child(gpui::img(pic.clone()).size_full());
        } else {
            art = art.child(icon("\u{e8d6}"));
        }
        let mut body = div()
            .size_full()
            .p(px(12.))
            .bg(rgb(0x151515))
            .flex()
            .flex_col()
            .justify_between()
            .on_mouse_up(MouseButton::Left, cx.listener(|b, _, _, _| b.finish_drag()))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|b, _, _, _| b.finish_drag()))
            .on_mouse_move(cx.listener(|b, e: &MouseMoveEvent, _, cx| {
                if let Some(light) = b.details.drag {
                    if e.pressed_button == Some(MouseButton::Left) {
                        b.set_level(light, e.position.x.into(), cx);
                    } else {
                        b.finish_drag();
                    }
                }
            }))
            .child(self.header("Control centre", cx))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(self.radio_tile(Kind::Wifi, cx))
                    .child(self.radio_tile(Kind::Bluetooth, cx)),
            );
        if d.picker.wifi || d.picker.bluetooth {
            body = body.child(self.choices(cx));
        }
        body = body.child(
            card(68.)
                .px(px(10.))
                .gap(px(10.))
                .child(art)
                .child(
                    div()
                        .w(px(150.))
                        .child(text(title).font_weight(FontWeight::SEMIBOLD))
                        .child(muted(artist)),
                )
                .child(
                    div()
                        .flex()
                        .font_family("Segoe MDL2 Assets")
                        .child(self.button("\u{e892}", Command::Playback("previous")))
                        .child(self.play_button(playing))
                        .child(self.button("\u{e893}", Command::Playback("next"))),
                ),
        );
        if d.outputs {
            body = body.child(self.choices(cx));
        }
        let default = d
            .devices
            .outputs
            .iter()
            .find(|o| o.current)
            .map(|o| o.name.as_str())
            .unwrap_or("Audio outputs");
        let mut audio = card(76.).flex_col().justify_center();
        if let Some((volume, _)) = self.state.master {
            audio = audio.child(self.slider(false, volume, cx));
        } else {
            audio = audio.child(muted("No audio device"));
        }
        body = body.child(
            audio.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .h(px(30.))
                    .w_full()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x303030)))
                    .child(muted(default.to_owned()).w(px(278.)))
                    .child(icon(if d.outputs { "\u{e70d}" } else { "\u{e70e}" }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|b, _, _, cx| {
                            if b.details.picker.busy {
                                return;
                            }
                            b.details.picker = picker::Picker::default();
                            b.details.outputs = !b.details.outputs;
                            b.place();
                            cx.notify();
                        }),
                    ),
            ),
        );
        let light = if let Some(v) = d.brightness {
            card(48.).child(self.slider(true, v, cx))
        } else {
            self.settings(
                card(48.)
                    .px(px(18.))
                    .gap(px(14.))
                    .child(icon("\u{e706}"))
                    .child(muted(if d.light_ready {
                        "Brightness · Display settings"
                    } else {
                        "Checking brightness…"
                    })),
                "ms-settings:display",
                cx,
            )
        };
        let mut body = body.child(light);
        if let Some(status) = &self.update {
            let (label, action): (SharedString, Option<(&'static str, updater::Release)>) =
                match status {
                    updater::Status::Available(r) => (
                        format!("Update available · v{}", r.version).into(),
                        Some(("Update", r.clone())),
                    ),
                    updater::Status::Downloading(r) => {
                        (format!("Downloading v{}…", r.version).into(), None)
                    }
                    updater::Status::Installing(v) => {
                        (format!("Restarting to v{v}…").into(), None)
                    }
                    updater::Status::Error(r, msg) => {
                        (msg.clone().into(), Some(("Retry", r.clone())))
                    }
                };
            let mut row = card(40.)
                .px(px(12.))
                .justify_between()
                .gap(px(8.))
                .child(muted(label).text_color(rgb(WHITE)).min_w_0());
            if let Some((btn, release)) = action {
                row = row.child(
                    div()
                        .px(px(10.))
                        .py(px(4.))
                        .flex_none()
                        .rounded(px(6.))
                        .bg(rgb(0x4a9eff))
                        .hover(|s| s.bg(rgb(0x63adff)))
                        .text_color(rgb(0x0a0a0a))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .child(btn)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |b, _, _, cx| b.apply_update(release.clone(), cx)),
                        ),
                );
            }
            body = body.child(row);
        }
        body.child(
            div()
                .h(px(32.))
                .flex()
                .items_center()
                .justify_between()
                .child(chip("Volume mixer").text_color(rgb(DIM)).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|b, _, _, cx| b.switch(Panel::Mixer, cx)),
                ))
                .child(
                    chip("Quit app")
                        .id("quit-app")
                        .text_color(rgb(DIM))
                        .on_click(|_, _, cx| {
                            taskbar::stop_guard();
                            cx.quit();
                        }),
                )
                .child(
                    self.settings(
                        div()
                            .rounded(px(6.))
                            .p(px(8.))
                            .child("\u{e713}")
                            .font_family("Segoe MDL2 Assets")
                            .text_size(px(16.)),
                        "ms-settings:",
                        cx,
                    ),
                ),
        )
    }
    pub fn panel_view(&self, cx: &mut Context<Self>) -> Div {
        match self.panel {
            Panel::Control => self.control(cx),
            Panel::Calendar => self.calendar(cx),
            Panel::Mixer => self.mixer(cx),
            Panel::Start => self.start_view(cx),
            Panel::Closed => div(),
        }
    }
}
fn muted_text(value: u32) -> Div {
    muted(format!("{value}%")).w(px(46.)).text_right()
}

#[test]
fn calendar_months() {
    for (y, m, count, start) in [
        (2024, 2, 29, 3),
        (2025, 2, 28, 5),
        (2026, 3, 31, 6),
        (2026, 6, 30, 0),
    ] {
        let grid = dates(NaiveDate::from_ymd_opt(y, m, 14).unwrap());
        assert_eq!(grid.iter().flatten().count(), count);
        assert_eq!(grid[start].unwrap().day(), 1);
        assert_eq!(grid[start + count - 1].unwrap().day(), count as u32);
    }
}
#[test]
fn switches_and_slider() {
    assert_eq!(Panel::Calendar.next(Panel::Mixer), Panel::Mixer);
    assert_eq!(Panel::Control.next(Panel::Control), Panel::Closed);
    assert_eq!(level(TRACK_START), 0);
    assert_eq!(level(TRACK_START + TRACK_LENGTH / 2.), 50);
    assert_eq!(level(TRACK_START + TRACK_LENGTH), 100);
}
