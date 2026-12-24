use super::*;
use gpui::Keystroke;
fn position(s: u64) -> String {
    format!("{}:{:02}", s / 60, s % 60)
}
pub(super) fn math(s: &str) -> Option<String> {
    let mut it = s
        .trim()
        .trim_end_matches('=')
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace())
        .peekable();
    let mut total = 0.;
    let mut term = 0.;
    let mut op = '+';
    let mut count = 0;
    loop {
        let mut num = String::new();
        while let Some(&c) = it.peek() {
            if !c.is_ascii_digit() && c != '.' {
                break;
            }
            num.push(c);
            it.next();
        }
        let v = num.parse::<f64>().ok()?;
        match op {
            '+' | '-' => {
                total += term;
                term = if op == '+' { v } else { -v }
            }
            '*' | 'x' | 'X' => term *= v,
            '/' if v != 0. => term /= v,
            _ => return None,
        }
        count += 1;
        if let Some(c) = it.next() {
            op = c;
        } else {
            break;
        }
    }
    let v = total + term;
    (count > 1 && v.is_finite()).then(|| {
        format!("{v:.8}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    })
}
fn typed(k: &Keystroke) -> Option<String> {
    if k.modifiers.control || k.modifiers.alt || k.modifiers.platform {
        return None;
    }
    if k.key == "space" {
        return Some(" ".into());
    }
    k.key_char
        .clone()
        .or_else(|| (k.key.chars().count() == 1).then(|| k.key.clone()))
        .filter(|s| !s.chars().any(char::is_control))
}
impl Desktop {
    pub(super) fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let k = &e.keystroke;
        if k.key == "escape" {
            self.scrub = None;
            self.note_view.drag = None;
            self.cancel();
            self.writing = false;
            self.filter.clear();
            self.index_apps();
            cx.notify();
            return;
        }
        if self.edit.is_some() {
            return;
        }
        if self.writing {
            self.note_view.follow = true;
            self.note_view.drag = None;
            let mut range = self.note_view.selection(self.cursor);
            let shift = k.modifiers.shift;
            let ctrl = k.modifiers.control;
            let input = match k.key.as_str() {
                "a" if ctrl => {
                    self.note_view.anchor = 0;
                    self.cursor = self.note.len();
                    None
                }
                "c" | "x" if ctrl => {
                    if !range.is_empty() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                            self.note[range.clone()].to_owned(),
                        ));
                        (k.key == "x").then(String::new)
                    } else {
                        None
                    }
                }
                "v" if ctrl => cx
                    .read_from_clipboard()
                    .and_then(|v| v.text())
                    .map(|s| s.replace("\r\n", "\n")),
                "up" | "down" | "left" | "right" | "home" | "end" => {
                    self.cursor = match k.key.as_str() {
                        "left" if !shift && !range.is_empty() => range.start,
                        "right" if !shift && !range.is_empty() => range.end,
                        "left" => self.note.floor_char_boundary(self.cursor.saturating_sub(1)),
                        "right" => self
                            .note
                            .ceil_char_boundary((self.cursor + 1).min(self.note.len())),
                        "home" => 0,
                        "end" => self.note.len(),
                        _ => self.note_view.vertical(
                            &self.note,
                            self.cursor,
                            if k.key == "up" { -1. } else { 1. },
                        ),
                    };
                    if !shift {
                        self.note_view.anchor = self.cursor;
                    }
                    None
                }
                "backspace" | "delete" => {
                    if range.is_empty() {
                        if k.key == "backspace" {
                            range.start =
                                self.note.floor_char_boundary(self.cursor.saturating_sub(1));
                        } else {
                            range.end = self
                                .note
                                .ceil_char_boundary((self.cursor + 1).min(self.note.len()));
                        }
                    }
                    Some(String::new())
                }
                "enter" => {
                    let mut line = "\n".to_owned();
                    if !shift && range.is_empty() {
                        if let Some(v) =
                            math(self.note[..self.cursor].rsplit('\n').next().unwrap_or(""))
                        {
                            line = format!(" = {v}\n");
                        }
                    }
                    Some(line)
                }
                _ => typed(k),
            };
            if let Some(s) = input {
                let changed = self.note[range.clone()] != s;
                self.cursor = self.note_view.replace(&mut self.note, range, &s);
                if changed
                    && !self.preview
                    && save(&file("saved_note.txt"), self.note.as_bytes()).is_err()
                {
                    self.status = "Could not save note".into();
                }
            }
        } else {
            let action = match k.key.as_str() {
                "space" => Some("toggle"),
                "," | "comma" => Some("previous"),
                "." | "period" => Some("next"),
                _ => None,
            };
            if let Some(a) = action {
                let _ = self.send.send(Command::Playback(a));
            } else if k.key == "backspace" {
                self.filter.clear();
                self.index_apps();
            } else if let Some(c) = typed(k)
                .and_then(|s| s.chars().next())
                .filter(|c| c.is_alphanumeric() && self.layout.widgets[APPS].visible)
            {
                self.filter = c.to_lowercase().collect();
                self.index_apps();
                self.typed = Instant::now();
            }
        }
        cx.notify();
    }
    // Rebuild the index only on a scan, filter or pin change. The ASCII
    // animation should never cause repeated shell lookups for pinned apps.
    pub(super) fn index_apps(&mut self) {
        self.reset_shortcuts();
        let pinned = apps::pinned_items(&self.pins.iter().cloned().collect(), &self.apps);
        let mut rows = Vec::new();
        for (is_pin, items) in [(true, &pinned), (false, &self.apps)] {
            for app in items {
                if !is_pin && self.pins.contains(&app.path) {
                    continue;
                }
                if !self.filter.is_empty() && !app.name.to_lowercase().starts_with(&self.filter) {
                    continue;
                }
                rows.push((is_pin, app.clone()));
            }
        }
        self.rows = Arc::new(rows);
    }
    pub(super) fn reset_shortcuts(&mut self) {
        self.scroll_reset = None;
        self.scroll
            .scroll_to_item_strict(0, gpui::ScrollStrategy::Top);
    }
    pub(super) fn shortcuts(&self, cx: &mut Context<Self>) -> Div {
        let col = div().size_full().flex().flex_col();
        if self.rows.is_empty() {
            return col.child(dim(if self.apps.is_empty() {
                "Loading apps…"
            } else {
                "No matches"
            }));
        }
        let rows = self.rows.clone();
        let this = cx.weak_entity();
        let list = gpui::uniform_list("shortcut-list", rows.len(), move |range, _, _| {
            range
                .map(|i| {
                    let (is_pin, app) = &rows[i];
                    let target = app.target.clone();
                    let path = app.path.clone();
                    let this = this.clone();
                    let mut row = div()
                        .w_full()
                        .flex()
                        .h(px(32.))
                        .items_center()
                        .px(px(10.))
                        .gap(px(8.))
                        .rounded(px(7.))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(0x19191b)));
                    if *is_pin {
                        row = row.child(
                            div()
                                .font_family("Segoe MDL2 Assets")
                                .text_size(px(12.))
                                .text_color(rgb(0x96969f))
                                .child("\u{e718}"),
                        );
                    }
                    if !is_pin && i > 0 && rows[i - 1].0 {
                        row = row.border_t_1().border_color(rgb(0x262628));
                    }
                    row.child(div().text_ellipsis().child(app.name.clone()))
                        .on_mouse_down(MouseButton::Left, move |_, _, _| {
                            let t = target.clone();
                            winsys::spawn_com(move || winsys::launch(&t));
                        })
                        .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                            cx.stop_propagation();
                            let _ = this.update(cx, |d, cx| {
                                if d.edit.is_some() {
                                    return;
                                }
                                let mut pins = d.pins.clone();
                                if !pins.remove(&path) {
                                    pins.insert(path.clone());
                                }
                                if d.preview
                                    || save(
                                        &file("pins.json"),
                                        &serde_json::to_vec_pretty(&pins).unwrap(),
                                    )
                                    .is_ok()
                                {
                                    d.pins = pins;
                                    d.index_apps();
                                } else {
                                    d.status = "Could not save pins".into();
                                }
                                cx.notify();
                            });
                        })
                })
                .collect()
        })
        .track_scroll(&self.scroll)
        .on_scroll(cx.listener(|d, _, _, _| {
            d.scroll_reset = Some(Instant::now() + SHORTCUT_IDLE);
        }))
        .w_full()
        .flex_1();
        col.child(list)
    }
    pub(super) fn seek(&mut self, position: u64, duration: u64, cx: &mut Context<Self>) {
        self.time = Some((position, duration));
        self.seek_until = Some(Instant::now() + Duration::from_millis(500));
        let _ = self
            .send
            .send(Command::Seek(position as f32 / duration as f32));
        cx.notify();
    }
    pub(super) fn volume(&self, y: f32) {
        let r = self.layout.rect(MUSIC, self.size);
        let pct = ((r.y + r.h * 0.86 - y) / (r.h * 0.62) * 100.)
            .round()
            .clamp(0., 100.) as u32;
        let _ = self.send.send(Command::Set(SPOTIFY.to_owned(), pct));
    }
    pub(super) fn music(&self, r: Rect, cx: &mut Context<Self>) -> Div {
        // Scale the controls to the limiting axis. Extra width goes to text
        // and the seek bar. Keep the volume slider against the right edge.
        let k = (r.w / 290.).min(r.h / 140.).min(1.5);
        let header_y = (r.h - 140. * k) * 0.35;
        let meta_width = r.w - 132. * k;
        let (title, artist, playing) = self
            .state
            .player
            .track
            .clone()
            .unwrap_or_else(|| ("Spotify".into(), "No playback".into(), false));
        let vol = self.state.apps.iter().find(|a| a.0 == SPOTIFY).map(|a| a.2);
        let mut art = at(12. * k, header_y + 12. * k)
            .size(px(60. * k))
            .rounded(px(8.))
            .overflow_hidden()
            .bg(rgb(0x212123))
            .flex()
            .items_center()
            .justify_center();
        art = if let Some(img) = &self.state.player.art {
            art.child(gpui::img(img.clone()).size_full())
        } else {
            art.child("♫")
        };
        let mut view = panel(self.layout.music_color())
            .child(art)
            .child(
                at(84. * k, header_y + 13. * k)
                    .w(px(meta_width))
                    .text_size(px(14. * k))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_ellipsis()
                    .child(title),
            )
            .child(
                at(84. * k, header_y + 34. * k)
                    .w(px(meta_width))
                    .text_size(px(12. * k))
                    .text_color(rgb(DIM))
                    .text_ellipsis()
                    .child(artist),
            );
        let mut actions = at(84. * k + (meta_width - 124. * k) * 0.5, header_y + 51. * k)
            .flex()
            .gap(px(5. * k))
            .font_family("Segoe MDL2 Assets")
            .text_size(px(15. * k));
        for (glyph, command) in [
            ("\u{e892}", "previous"),
            playback_action(playing),
            ("\u{e893}", "next"),
        ] {
            let send = self.send.clone();
            actions = actions.child(chip(glyph).w(px(38. * k)).h(px(30. * k)).on_mouse_down(
                MouseButton::Left,
                move |_, _, _| {
                    let _ = send.send(Command::Playback(command));
                },
            ));
        }
        let (pos, dur) = self
            .scrub
            .as_ref()
            .map(|drag| (drag.position(drag.x), drag.duration))
            .or(self.time)
            .unwrap_or_default();
        let width = r.w - 60. * k;
        let progress = width * (pos as f32 / dur.max(1) as f32).min(1.);
        let track = at(14. * k, r.h - 55. * k)
            .on_scroll(cx.listener(|d, e, _, cx| {
                if d.edit.is_some() || d.scrub.is_some() {
                    return;
                }
                cx.stop_propagation();
                let steps = d.wheel.steps("seek", e);
                if steps != 0 {
                    if let Some((pos, duration)) = d.time {
                        let goal = wheel::seek_position(pos, duration, steps);
                        if goal != pos && duration > 0 {
                            d.seek(goal, duration, cx);
                        }
                    }
                }
            }))
            .w(px(width))
            .h(px(18. * k))
            .flex()
            .items_center()
            .cursor_pointer()
            .child(
                div()
                    .w_full()
                    .h(px(3.))
                    .rounded_full()
                    .bg(rgb(0x353538))
                    .child(div().h_full().rounded_full().bg(rgb(WHITE)).w(px(progress))),
            )
            .when(self.scrub.is_some(), |track| {
                track.child(
                    at(progress - 4., 9. * k - 4.)
                        .size(px(8.))
                        .rounded_full()
                        .bg(rgb(WHITE)),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |d, e: &MouseDownEvent, _, cx| {
                    if dur > 0 && d.edit.is_none() {
                        d.scrub = Some(Scrub {
                            left: r.x + 14. * k,
                            width,
                            duration: dur,
                            x: xy(e.position).0,
                        });
                        cx.notify();
                    }
                }),
            );
        view = view
            .child(actions)
            .child(track)
            .child(
                at(14. * k, r.h - 34. * k)
                    .flex()
                    .w(px(width))
                    .justify_between()
                    .child(dim(position(pos)))
                    .child(dim(position(dur))),
            )
            .child(
                at(r.w - 43. * k, 10. * k)
                    .w(px(40. * k))
                    .flex()
                    .justify_center()
                    .child(dim(vol
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "—".into()))),
            );
        let mut slider = at(r.w - 36. * k, r.h * 0.24)
            .h(px(r.h * 0.62))
            .w(px(26. * k))
            .flex()
            .justify_center()
            .child(
                div()
                    .h_full()
                    .w(px(5. * k))
                    .rounded_full()
                    .bg(rgb(0x363639))
                    .flex()
                    .flex_col()
                    .justify_end()
                    .child(
                        div()
                            .w_full()
                            .h(relative(vol.unwrap_or(0) as f32 / 100.))
                            .rounded_full()
                            .bg(rgb(WHITE)),
                    ),
            );
        if vol.is_some() {
            slider = slider
                .cursor_pointer()
                .on_scroll(cx.listener(|d, e, _, cx| {
                    if d.edit.is_some() {
                        return;
                    }
                    cx.stop_propagation();
                    d.wheel.volume(SPOTIFY, e, &d.send);
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|d, e: &MouseDownEvent, _, _| {
                        d.volume_drag = true;
                        d.volume(xy(e.position).1);
                    }),
                );
        }
        view.child(slider)
    }
}
#[test]
fn note_calculation() {
    assert_eq!(math("4 + 3x2"), Some("10".into()));
    assert_eq!(math("4/0"), None);
    assert_eq!(math("next week"), None);
}
