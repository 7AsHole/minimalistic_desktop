use super::*;
use crate::{output, wifi};

#[derive(Default)]
pub struct Picker {
    pub wifi: bool,
    pub(super) form: Option<crate::form::Form>,
    pub bluetooth: bool,
    inventory: Option<bluetooth::Inventory>,
    refresh: Option<gpui::Task<()>>,
    networks: Vec<wifi::Network>,
    note: String,
    pub(super) busy: bool,
    work: Option<gpui::Task<()>>,
}

enum Action {
    Bluetooth,
    Link(String, bool),

    Read(bool),
    Join(wifi::Network),
    New(wifi::Join),
    Play(String),
}
enum ResultRows {
    Nearby(bluetooth::Inventory),
    Wifi(Vec<wifi::Network>, String),
    Audio(Vec<output::Output>),
}
impl Bar {
    fn run_choice(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.details.picker.busy {
            return;
        }
        let p = &mut self.details.picker;
        p.refresh = None;
        p.busy = true;
        p.note = match &action {
            Action::Bluetooth => "Loading paired devices…",

            Action::Link(_, true) => "Connecting…",
            Action::Link(_, false) => "Disconnecting…",
            Action::Read(_) => "Looking for Wi-Fi…",
            Action::New(_) | Action::Join(_) => "Connecting…",
            Action::Play(_) => "Switching output…",
        }
        .into();
        let (tx, rx) = async_channel::bounded(1);
        winsys::spawn_com(move || {
            let response = match action {
                Action::Bluetooth => bluetooth::read().map(ResultRows::Nearby),

                Action::Link(id, connect) => bluetooth::change(&id, connect)
                    .and_then(|_| bluetooth::read())
                    .map(ResultRows::Nearby),
                Action::Read(scan) => {
                    wifi::saved(scan).map(|rows| ResultRows::Wifi(rows, String::new()))
                }
                Action::New(entry) => wifi::join(entry)
                    .map(|msg| ResultRows::Wifi(wifi::saved(false).unwrap_or_default(), msg)),
                Action::Join(n) => wifi::connect(&n)
                    .and_then(|_| wifi::saved(false))
                    .map(|rows| ResultRows::Wifi(rows, String::new())),
                Action::Play(id) => output::select(&id)
                    .and_then(|_| {
                        output::outputs().map_err(|_| "Could not confirm device".to_owned())
                    })
                    .map(ResultRows::Audio),
            };
            let _ = tx.send_blocking(response);
        });
        p.work = Some(cx.spawn(async move |this, cx| {
            if let Ok(result) = rx.recv().await {
                let _ = this.update(cx, |b, cx| {
                    let p = &mut b.details.picker;
                    p.busy = false;
                    p.note.clear();
                    match result {
                        Err(msg) => p.note = msg,
                        Ok(ResultRows::Nearby(info)) => {
                            b.details.devices.bluetooth = if info.enabled {
                                info.devices
                                    .iter()
                                    .find(|r| r.connected)
                                    .map(|r| r.name.clone())
                                    .unwrap_or_else(|| "On".into())
                            } else {
                                "Off".into()
                            };
                            p.inventory = Some(info);
                        }
                        Ok(ResultRows::Audio(rows)) => {
                            b.details.devices.outputs = rows;
                            let _ = b.send.send(Command::Expanded(false));
                        }
                        Ok(ResultRows::Wifi(rows, msg)) => {
                            p.note = msg;
                            if let Some(current) = rows.iter().find(|n| n.current) {
                                b.details.devices.network = current.name.clone();
                            }
                            p.networks = rows;
                        }
                    }
                    cx.notify();
                });
            }
        }));
        cx.notify();
    }
    pub fn show_wifi(&mut self, cx: &mut Context<Self>) {
        if self.details.picker.busy {
            return;
        }
        self.details.outputs = false;
        let opening = !self.details.picker.wifi;
        self.details.picker = Picker::default();
        self.details.picker.wifi = opening;
        if self.details.picker.wifi && self.details.devices.radios.wifi == State::On {
            self.run_choice(Action::Read(true), cx);
        }
        self.place();
        cx.notify();
    }
    pub(super) fn choices(&self, cx: &mut Context<Self>) -> Div {
        if self.details.picker.wifi && self.details.devices.radios.wifi != State::On {
            let mut view = card(126.).px(px(16.)).justify_between();
            if self.details.devices.radios.wifi == State::Off {
                view = view.child("Wi-Fi is off").child(
                    chip("Turn on").bg(rgb(0x373737)).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|b, _, _, cx| b.change_radio(Kind::Wifi, true, cx)),
                    ),
                );
            } else {
                view = view.child("Wi-Fi unavailable");
            }
            return view;
        }
        if self.details.picker.bluetooth {
            return self.bluetooth_choices(cx);
        }
        let d = &self.details;
        let p = &d.picker;
        let mut list = div()
            .id(if p.wifi { "networks" } else { "outputs" })
            .w_full()
            .h(px(90.))
            .overflow_y_scroll();
        let row = |name: &str, current: bool| {
            div()
                .flex()
                .h(px(30.))
                .items_center()
                .rounded(px(6.))
                .px(px(6.))
                .child(div().w(px(20.)).child(if current { "✓" } else { "" }))
                .child(
                    text(name.to_owned())
                        .w(px(if p.wifi { 176. } else { 276. }))
                        .text_color(rgb(if current { WHITE } else { 0xd0d0d0 })),
                )
        };
        if p.wifi {
            if p.networks.is_empty() && !p.busy && p.note.is_empty() {
                list = list.child(muted("No networks found"));
            }
            for network in &p.networks {
                let n = network.clone();
                let mut item = row(&n.name, n.current).child(
                    muted(if n.current {
                        "Connected".into()
                    } else {
                        n.signal
                            .map(|s| {
                                format!(
                                    "{}  {s}%",
                                    if n.known() {
                                        "Saved"
                                    } else {
                                        n.security.label()
                                    }
                                )
                            })
                            .unwrap_or_else(|| "Saved".into())
                    })
                    .w(px(104.))
                    .text_right(),
                );
                if !n.current && !p.busy && (n.known() || n.security != wifi::Security::Unsupported)
                {
                    item = item
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0x373737)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |b, _, _, cx| {
                                if n.known() {
                                    b.run_choice(Action::Join(n.clone()), cx)
                                } else {
                                    b.open_form(Some(n.clone()), cx)
                                }
                            }),
                        );
                }
                list = list.child(item);
            }
        } else {
            if d.devices.outputs.is_empty() {
                list = list.child(muted("No active outputs"));
            }
            for device in &d.devices.outputs {
                let id = device.id.clone();
                let mut item = row(&device.name, device.current);
                if !device.current && !p.busy {
                    item = item
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0x373737)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |b, _, _, cx| {
                                b.run_choice(Action::Play(id.clone()), cx)
                            }),
                        );
                }
                list = list.child(item);
            }
        }
        let footer = if p.wifi {
            let mut line = div().w_full().flex().items_center().justify_between();
            if p.busy {
                line = line.child(muted(p.note.clone()));
            } else {
                line = line.child(chip("Join manually").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|b, _, _, cx| b.open_form(None, cx)),
                ));
                if p.networks.is_empty() || p.networks.iter().any(|n| n.signal.is_none()) {
                    line = line.child(
                        self.settings(
                            div()
                                .px(px(5.))
                                .py(px(4.))
                                .rounded(px(5.))
                                .child("Location access"),
                            "ms-settings:privacy-location",
                            cx,
                        ),
                    );
                }
                line = line.child(chip("Refresh").on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|b, _, _, cx| b.run_choice(Action::Read(true), cx)),
                ));
            }
            line
        } else {
            muted(if p.note.is_empty() {
                "Choose a playback device".to_owned()
            } else {
                p.note.clone()
            })
        };
        let mut card = card(126.).flex_col().px(px(10.)).justify_center();
        let note = if p.note.is_empty() && p.networks.iter().any(|n| n.signal.is_none()) {
            "Saved only · Allow location for nearby Wi-Fi"
        } else {
            &p.note
        };
        if p.wifi && !p.busy && !note.is_empty() {
            card = card.child(muted(note.to_owned()).w_full().h(px(24.)));
            list = list.h(px(66.));
        }
        card.child(list).child(
            div()
                .w_full()
                .h(px(32.))
                .flex()
                .items_center()
                .child(footer),
        )
    }
}

impl Bar {
    pub fn show_bluetooth(&mut self, cx: &mut Context<Self>) {
        if self.details.picker.busy {
            return;
        }
        let opening = !self.details.picker.bluetooth;
        self.details.outputs = false;
        self.details.picker = Picker::default();
        if opening {
            self.details.picker.bluetooth = true;
            self.run_choice(Action::Bluetooth, cx);
        }
        self.place();
        cx.notify();
    }

    pub(super) fn refresh_bluetooth(&mut self, cx: &mut Context<Self>) {
        let p = &mut self.details.picker;
        if !p.bluetooth || p.busy || p.refresh.is_some() {
            return;
        }
        let (tx, rx) = async_channel::bounded(1);
        winsys::spawn_com(move || {
            let _ = tx.send_blocking(bluetooth::read());
        });
        p.refresh = Some(cx.spawn(async move |this, cx| {
            let result = rx.recv().await;
            let _ = this.update(cx, |b, cx| {
                let p = &mut b.details.picker;
                if let Ok(Ok(info)) = result {
                    p.inventory = Some(info);
                }
                p.refresh = None;
                cx.notify();
            });
        }));
    }

    fn bluetooth_choices(&self, cx: &mut Context<Self>) -> Div {
        let picker = &self.details.picker;
        let mut list = div()
            .id("bluetooth-devices")
            .w_full()
            .h(px(90.))
            .overflow_y_scroll();
        let mut footer = div()
            .h(px(32.))
            .w_full()
            .flex()
            .items_center()
            .justify_between();
        if let Some(info) = &picker.inventory {
            if !info.enabled {
                list = list.child(
                    div()
                        .h(px(88.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(6.))
                        .child(text("Bluetooth is off"))
                        .child(chip("Turn on").bg(rgb(0x373737)).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|b, _, _, cx| {
                                if b.details.picker.busy {
                                    return;
                                }
                                b.change_radio(Kind::Bluetooth, true, cx);
                            }),
                        )),
                );
            } else if info.devices.is_empty() {
                list = list.child(muted("No paired devices found").mt(px(12.)));
            } else {
                for device in &info.devices {
                    let connected = device.connected;
                    let mut item = div()
                        .h(px(30.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .child(div().w(px(20.)).child(if connected { "✓" } else { "" }))
                                .child(text(device.name.clone()).w(px(176.))),
                        );
                    if let Some(id) = device.endpoint.clone() {
                        let label = if connected { "Disconnect" } else { "Connect" };
                        let mut action = div()
                            .rounded(px(6.))
                            .h(px(26.))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .text_size(px(12.))
                            .child(label);
                        if !picker.busy {
                            action = action
                                .bg(rgb(0x303030))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0x484848)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |b, _, _, cx| {
                                        b.run_choice(Action::Link(id.clone(), !connected), cx);
                                    }),
                                );
                        } else {
                            action = action.text_color(rgb(DIM));
                        }
                        item = item.child(action);
                    } else {
                        item = item.child(muted(if connected { "Connected" } else { "Paired" }));
                    }
                    list = list.child(item);
                }
            }
        }
        let message = if picker.note.is_empty() {
            "Paired devices"
        } else {
            &picker.note
        };
        footer =
            footer.child(muted(message.to_owned()).w(px(if picker.busy { 308. } else { 238. })));
        if !picker.busy {
            footer = footer.child(chip("Refresh").on_mouse_down(
                MouseButton::Left,
                cx.listener(|b, _, _, cx| b.run_choice(Action::Bluetooth, cx)),
            ));
        }
        card(126.)
            .flex_col()
            .px(px(10.))
            .justify_center()
            .child(list)
            .child(footer)
    }
}
impl Bar {
    fn open_form(&mut self, n: Option<wifi::Network>, cx: &mut Context<Self>) {
        let p = &mut self.details.picker;
        let (tx, rx) = async_channel::unbounded();
        match crate::form::Form::new(&self.host, n, tx) {
            Ok(f) => {
                p.form = Some(f);
                p.note.clear();
                p.work = Some(cx.spawn(async move |this, cx| {
                    use crate::form::Input;
                    while let Ok(event) = rx.recv().await {
                        if this
                            .update(cx, |b, cx| {
                                let Some(f) = &b.details.picker.form else {
                                    return;
                                };
                                match event {
                                    Input::Changed => cx.notify(),
                                    Input::Navigate(_) => {}
                                    Input::Next => f.next(),
                                    Input::Submit => b.submit(cx),
                                }
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                }));
            }
            Err(_) => p.note = "Could not open Wi-Fi input".into(),
        }
        cx.notify();
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        let p = &mut self.details.picker;
        let Some(f) = p.form.as_mut() else { return };
        let entry = f.entry();
        if let Err(e) = entry.validate() {
            f.note = e;
            cx.notify();
            return;
        }
        p.form = None;
        self.run_choice(Action::New(entry), cx);
    }
    pub(super) fn join_view(&self, cx: &mut Context<Self>) -> Div {
        use wifi::Security::*;
        let f = self.details.picker.form.as_ref().unwrap();
        let at = |y: f32| div().absolute().left(px(18.)).top(px(y)).w(px(W - 36.));
        let field = |y| {
            at(y)
                .h(px(40.))
                .rounded(px(8.))
                .bg(rgb(0x282828))
                .px(px(10.))
                .flex()
                .items_center()
        };
        let input = |y, password: bool, cx: &mut Context<Self>| {
            let (value, focused) = f.display(password);
            let mut box_view = field(y).cursor_text().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |b, _, _, cx| {
                    if let Some(f) = &b.details.picker.form {
                        f.focus_field(password);
                        cx.notify();
                    }
                }),
            );
            if focused {
                box_view = box_view.border_1().border_color(rgb(0x919191));
            }
            box_view.child(text(value).w_full())
        };
        let mut name = field(94.);
        if let Some(n) = &f.network {
            name = name.child(text(n.name.clone()).w_full());
        } else {
            name = input(94., false, cx);
        }
        let mut choices = at(168.).flex().gap(px(6.));
        for s in [Wpa2, Wpa3, Open] {
            if f.network.is_some() && f.security != s {
                continue;
            }
            let mut button = chip(s.label()).w(px(104.)).bg(rgb(if f.security == s {
                0x484848
            } else {
                0x222222
            }));
            if f.network.is_none() {
                button = button.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |b, _, _, cx| {
                        if let Some(f) = &mut b.details.picker.form {
                            f.set_security(s);
                            cx.notify();
                        }
                    }),
                );
            }
            choices = choices.child(button);
        }
        let mut view = div()
            .size_full()
            .bg(rgb(0x151515))
            .child(at(14.).child(self.header("Join Wi-Fi", cx)))
            .child(at(68.).child(muted("Network name (SSID)")))
            .child(name)
            .child(at(144.).child(muted("Security")))
            .child(choices);
        if f.security == Open {
            view = view
                .child(at(230.).child(muted("Open network · Traffic may be visible to others.")));
        } else {
            view = view
                .child(at(218.).child(muted("Password")))
                .child(input(244., true, cx));
        }
        view.child(
            at(310.).child(
                chip(if f.remember {
                    "✓   Save network in Windows"
                } else {
                    "□   Save network in Windows"
                })
                .bg(rgb(0x252525))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|b, _, _, cx| {
                        if let Some(f) = &mut b.details.picker.form {
                            f.remember = !f.remember;
                            cx.notify();
                        }
                    }),
                ),
            ),
        )
        .child(
            at(358.).child(muted(
                if f.note.is_empty() {
                    if f.remember {
                        "Windows will save the profile after connecting."
                    } else {
                        "Connect once without saving a profile."
                    }
                } else {
                    f.note.as_str()
                }
                .to_owned(),
            )),
        )
        .child(
            at(442.)
                .flex()
                .justify_between()
                .child(chip("Back").w(px(100.)).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|b, _, _, cx| {
                        b.details.picker.form = None;
                        cx.notify();
                    }),
                ))
                .child(
                    chip("Connect")
                        .bg(rgb(0x454545))
                        .w(px(152.))
                        .on_mouse_down(MouseButton::Left, cx.listener(|b, _, _, cx| b.submit(cx))),
                ),
        )
    }
}
