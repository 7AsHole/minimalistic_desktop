use super::*;
const WIDTH: f32 = 280.;
impl Desktop {
    pub(super) fn start_edit(&mut self, p: Point) {
        self.scrub = None;
        self.writing = false;
        let e = self.edit.get_or_insert_with(|| Edit {
            before: self.layout.clone(),
            selected: HERO,
            drag: None,
            guides: (false, false),
            menu_drag: None,
            menu: p,
        });
        e.menu = p;
        self.status.clear();
    }
    pub(super) fn cancel(&mut self) {
        if let Some(e) = self.edit.take() {
            if self.import_state != ImportState::Idle {
                self.import_state = ImportState::Cancelled;
            }
            self.layout = e.before;
            self.pending = None;
            self.dirty = true;
            self.status.clear();
        }
    }
    fn done(&mut self) {
        if matches!(
            self.import_state,
            ImportState::Loading | ImportState::SaveWhenReady
        ) {
            self.import_state = ImportState::SaveWhenReady;
            return;
        }
        if !self.preview {
            if let Some(frames) = &self.pending {
                if frames.save(&file("desktop.ascii")).is_err() {
                    self.status = "Unable to save animation".into();
                    return;
                }
            }
            if self.layout.write(&file("desktop.json")).is_err() {
                self.status = "Unable to save layout".into();
                return;
            }
        }
        if let Some(frames) = self.pending.take() {
            self.custom = if self.preview {
                frames
            } else {
                hero::load_cache(&file("desktop.ascii")).unwrap_or(frames)
            };
        }
        self.edit = None;
        self.saved_until = Some(Instant::now() + Duration::from_millis(1500));
        self.status.clear();
    }
    pub(super) fn release(&mut self) {
        self.volume_drag = false;
        if let Some(e) = &mut self.edit {
            e.drag = None;
            e.menu_drag = None;
            e.guides = (false, false);
        }
    }
    pub(super) fn moving(&mut self, p: Point, cx: &mut Context<Self>) {
        if let Some(drag) = &mut self.scrub {
            drag.x = p.0;
            cx.notify();
            return;
        }
        if self.volume_drag {
            self.volume(p.1);
            return;
        }
        if let Some(edit) = &mut self.edit {
            if let Some((dx, dy)) = edit.menu_drag {
                edit.menu = (p.0 - dx, p.1 - dy);
                cx.notify();
                return;
            }
            if let Some((start, resize, r)) = edit.drag {
                let i = edit.selected;
                let dx = p.0 - start.0;
                let dy = p.1 - start.1;
                if resize && independent(i) {
                    self.layout.resize(i, self.size, r, dx, dy);
                } else if resize {
                    let mut base = self.layout.clone();
                    base.widgets[i].scale = 1.;
                    let ref_size = base.rect(i, self.size);
                    let factor = if dx.abs() > dy.abs() {
                        (r.w + dx) / ref_size.w
                    } else {
                        (r.h + dy) / ref_size.h
                    };
                    self.layout.widgets[i].scale = factor.clamp(0.75, max_scale(i));
                    self.layout.place(i, self.size, r.x, r.y);
                } else {
                    edit.guides = self.layout.place(i, self.size, r.x + dx, r.y + dy);
                }
                cx.notify();
            }
        }
    }
    fn import(&mut self, cx: &mut Context<Self>) {
        if self.import_state != ImportState::Idle {
            return;
        }
        self.import_state = ImportState::Loading;
        self.status.clear();
        let picker = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import artwork".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = match picker.await {
                Ok(Ok(Some(mut paths))) => {
                    if let Some(path) = paths.pop() {
                        Some(
                            cx.background_executor()
                                .spawn(async move { hero::import(&path) })
                                .await,
                        )
                    } else {
                        None
                    }
                }
                Ok(Ok(None)) => None,
                _ => Some(Err("Could not open the file picker".to_owned())),
            };
            let _ = this.update(cx, |d, cx| {
                let state = std::mem::replace(&mut d.import_state, ImportState::Idle);
                if state != ImportState::Cancelled && d.edit.is_some() {
                    match result {
                        Some(Ok(f)) => {
                            let count = f.len();
                            d.pending = Some(f);
                            d.layout.activate_import();
                            d.frame = 0;
                            d.dirty = true;
                            d.status = format!("{count} frames loaded · Done saves");
                            if state == ImportState::SaveWhenReady {
                                d.done();
                            }
                        }
                        Some(Err(s)) => d.status = s,
                        None => {}
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn action(&mut self, action: &str, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else { return };
        let i = edit.selected;
        let r = self.layout.rect(i, self.size);
        let l = &mut self.layout;
        let w = &mut l.widgets[i];
        match action {
            "Done" => self.done(),
            "Cancel" => self.cancel(),
            "Reset" => self.layout = Layout::default(),
            "Link" => l.spotify_fill = None,
            "Auto" => {
                w.height = None;
            }
            "Narrower" => l.resize(i, self.size, r, -16., 0.),
            "Wider" => l.resize(i, self.size, r, 16., 0.),
            "Shorter" => l.resize(i, self.size, r, 0., -16.),
            "Taller" => l.resize(i, self.size, r, 0., 16.),
            "Smaller" => w.scale = (w.scale - 0.1).max(0.75),
            "Larger" => w.scale = (w.scale + 0.1).min(max_scale(i)),
            "Dim" => w.opacity = (w.opacity - 0.1).max(0.2),
            "Bright" => w.opacity = (w.opacity + 0.1).min(1.),
            "Source" => {
                if !self.custom.is_empty() || self.pending.is_some() {
                    l.imported = !l.imported;
                    self.frame = 0;
                    self.status.clear();
                } else {
                    self.import(cx);
                }
            }
            "Import" => self.import(cx),
            "Color" => l.mono = !l.mono,
            "Density" => l.dense = !l.dense,
            "LessDetail" => l.detail = hero::detail_step(l.detail, -1),
            "MoreDetail" => l.detail = hero::detail_step(l.detail, 1),
            "FPS" => {
                l.fps = match l.fps {
                    8 => 12,
                    12 => 15,
                    15 => 20,
                    20 => 24,
                    24 => 30,
                    _ => 8,
                }
            }
            "Contrast" => {
                l.contrast = if l.contrast > 1.49 {
                    0.75
                } else {
                    l.contrast + 0.25
                }
            }
            "Direction" => l.reverse = !l.reverse,
            "Loop" => l.ping_pong = !l.ping_pong,
            "Power" => l.battery_saver = !l.battery_saver,
            "Covered" => l.auto_pause = !l.auto_pause,
            "Pause" => l.paused = !l.paused,
            _ => {}
        }
        self.dirty = true;
        cx.notify();
    }
    pub(super) fn menu(&self, cx: &mut Context<Self>) -> Div {
        let e = self.edit.as_ref().unwrap();
        let l = &self.layout;
        let i = e.selected;
        let item = l.widgets[i];
        let height = (if i == HERO {
            602_f32
        } else if i == NOTE {
            514.
        } else if i == MUSIC {
            484.
        } else if independent(i) {
            416.
        } else {
            382.
        })
        .min(self.size.1 - 16.);
        let x = e.menu.0.clamp(8., (self.size.0 - WIDTH - 8.).max(8.));
        let y = e.menu.1.clamp(8., (self.size.1 - height - 8.).max(8.));
        let btn = |label: String, act: &'static str, cx: &mut Context<Self>| {
            chip(label)
                .h(px(27.))
                .text_size(px(12.))
                .bg(rgb(if act == "Done" { 0x455b76 } else { 0x28282b }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |d, _, _, cx| d.action(act, cx)),
                )
        };
        let pair = |a: Div, b: Div| {
            div()
                .flex()
                .justify_between()
                .gap(px(6.))
                .child(a.flex_1())
                .child(b.flex_1())
        };
        let mut body = div().id("desktop-settings").flex_1().overflow_y_scroll();
        for (n, title) in NAMES.iter().enumerate() {
            body = body.child(
                div()
                    .flex()
                    .h(px(30.))
                    .px(px(6.))
                    .rounded(px(6.))
                    .items_center()
                    .justify_between()
                    .when(n == i, |v| v.bg(rgb(0x25303c)))
                    .child(div().flex_1().cursor_pointer().child(*title).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |d, _, _, cx| {
                            if let Some(e) = &mut d.edit {
                                e.selected = n;
                            }
                            cx.notify();
                        }),
                    ))
                    .child(
                        chip(if l.widgets[n].visible {
                            "Shown"
                        } else {
                            "Hidden"
                        })
                        .h(px(24.))
                        .text_size(px(11.))
                        .text_color(rgb(if l.widgets[n].visible { 0xc3d9ef } else { DIM }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |d, _, _, cx| {
                                let w = &mut d.layout.widgets[n];
                                w.visible = !w.visible;
                                cx.notify();
                            }),
                        ),
                    ),
            );
        }
        let row = |label: String, a, b, cx: &mut Context<Self>| {
            div()
                .flex()
                .items_center()
                .h(px(34.))
                .justify_between()
                .child(dim(label))
                .child(
                    div()
                        .flex()
                        .gap(px(4.))
                        .child(btn("−".into(), a, cx).w(px(32.)))
                        .child(btn("+".into(), b, cx).w(px(32.))),
                )
        };
        if independent(i) {
            let r = l.rect(i, self.size);
            body = body
                .child(row(
                    format!("Width  {:.0} px", r.w),
                    "Narrower",
                    "Wider",
                    cx,
                ))
                .child(row(
                    if i == NOTE {
                        item.height
                            .map(|h| format!("Min height  {h:.0} px"))
                            .unwrap_or_else(|| "Min height  Auto".into())
                    } else {
                        format!("Height  {:.0} px", r.h)
                    },
                    "Shorter",
                    "Taller",
                    cx,
                ));
        } else {
            body = body.child(row(
                format!("Size  {:.0}%", item.scale * 100.),
                "Smaller",
                "Larger",
                cx,
            ));
        }
        if i == HERO {
            let (cols, rows) = self.frames().display_grid(l.detail);
            body = body.child(
                row(
                    format!("Detail  {}%   ·   {cols}×{rows}", l.detail),
                    "LessDetail",
                    "MoreDetail",
                    cx,
                )
                .on_scroll(cx.listener(|d, e, _, cx| {
                    cx.stop_propagation();
                    let steps = d.wheel.steps("hero-detail", e);
                    let next = hero::detail_step(d.layout.detail, steps);
                    if next != d.layout.detail {
                        d.layout.detail = next;
                        d.dirty = true;
                        cx.notify();
                    }
                })),
            );
        }
        body = body.child(row(
            format!("Opacity  {:.0}%", item.opacity * 100.),
            "Dim",
            "Bright",
            cx,
        ));
        if matches!(i, NOTE | MUSIC) {
            let palette = [
                0x000000, 0x060606, 0x0a0a0a, 0x101012, 0x18181b, 0x222226, 0x303034,
            ];
            for (border, label) in [(true, "Frame"), (false, "Fill")] {
                if border && i == MUSIC {
                    continue;
                }
                let current = if i == MUSIC {
                    l.music_color()
                } else if border {
                    l.note_border
                } else {
                    l.note_fill
                };
                let mut swatches = div().flex().gap(px(4.));
                for color in palette {
                    swatches = swatches.child(
                        div()
                            .size(px(22.))
                            .rounded(px(5.))
                            .border_1()
                            .border_color(rgb(if current == color { 0xffffff } else { 0x4c4c51 }))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .bg(rgb(color))
                            .when(current == color, |v| {
                                v.child(
                                    div()
                                        .size(px(6.))
                                        .rounded_full()
                                        .bg(rgb(if color > 0x909090 { 0x101012 } else { WHITE })),
                                )
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |d, _, _, cx| {
                                    if i == MUSIC {
                                        d.layout.spotify_fill = Some(color);
                                    } else if border {
                                        d.layout.note_border = color;
                                    } else {
                                        d.layout.note_fill = color;
                                    }
                                    cx.notify();
                                }),
                            ),
                    );
                }
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .h(px(34.))
                        .child(dim(label))
                        .child(swatches),
                );
            }
            if i == MUSIC {
                let label = if l.spotify_fill.is_none() {
                    "✓  Match Notes frame"
                } else {
                    "Match Notes frame"
                };
                body = body.child(btn(label.into(), "Link", cx).mt(px(4.)));
            }
        }
        if i == NOTE {
            body = body.child(btn("Auto height  ·  20 lines max".into(), "Auto", cx).mt(px(4.)));
        }
        if i == HERO {
            let options = [
                (
                    if l.imported {
                        "Use jellyfish"
                    } else if self.pending.is_some() || !self.custom.is_empty() {
                        "Use import"
                    } else {
                        "Choose file…"
                    },
                    "Source",
                    if self.pending.is_some() || !self.custom.is_empty() {
                        "Replace file…"
                    } else {
                        "Import file…"
                    },
                    "Import",
                ),
                (
                    if l.mono { "Mono" } else { "Color" },
                    "Color",
                    if l.dense { "Dense" } else { "Light" },
                    "Density",
                ),
                (
                    &format!("{} FPS", l.fps),
                    "FPS",
                    &format!("Contrast  {:.2}", l.contrast),
                    "Contrast",
                ),
                (
                    if l.reverse { "Reverse" } else { "Forward" },
                    "Direction",
                    if l.ping_pong { "Ping-pong" } else { "Loop" },
                    "Loop",
                ),
                (
                    if l.battery_saver { "Eco on" } else { "Eco off" },
                    "Power",
                    if l.auto_pause {
                        "Auto-pause on"
                    } else {
                        "Auto-pause off"
                    },
                    "Covered",
                ),
            ];
            for (a, b, c, d) in options {
                body = body.child(pair(btn(a.into(), b, cx), btn(c.into(), d, cx)).mt(px(5.)));
            }
            body = body.child(
                btn(
                    if l.paused {
                        "Play".into()
                    } else {
                        "Pause".into()
                    },
                    "Pause",
                    cx,
                )
                .mt(px(5.)),
            );
        }
        at(x, y)
            .occlude()
            .on_mouse_move(cx.listener(Self::track_drag))
            .w(px(WIDTH))
            .h(px(height))
            .rounded(px(15.))
            .bg(rgb(0x161619))
            .border_1()
            .border_color(rgb(0x343439))
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Customize desktop")
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |d, e: &MouseDownEvent, _, cx| {
                            if let Some(edit) = &mut d.edit {
                                let p = xy(e.position);
                                edit.menu_drag = Some((p.0 - x, p.1 - y));
                                edit.drag = None;
                                cx.notify();
                            }
                        }),
                    ),
            )
            .child(dim(if self.import_state == ImportState::SaveWhenReady {
                "Saving after conversion…".into()
            } else if self.import_state != ImportState::Idle {
                "Converting…".into()
            } else if !self.status.is_empty() {
                self.status.clone()
            } else {
                "Drag to move   ·   Done saves changes".into()
            }))
            .child(body)
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(btn("Reset".into(), "Reset", cx))
                    .child(btn("Cancel".into(), "Cancel", cx))
                    .child(btn("Done".into(), "Done", cx)),
            )
    }
}
