//! Alt+S owns its search field and shell images only while the panel is open.
use super::*;
use apps::AppItem;
use desktop::layout::{file, save};
use form::{Form, Input};
mod data;
mod menu;
mod shell;
use data::Power;
use menu::AppMenu;
const PAGE: usize = 18;
struct Recent {
    name: String,
    path: String,
    age: String,
}
enum Update {
    Apps(Vec<AppItem>, Vec<String>, Vec<String>),
    Recent(Vec<Recent>),
    Icons(tasks::Icons),
}
#[derive(Default)]
pub struct Start {
    field: Option<Form>,
    input: Option<gpui::Task<()>>,
    worker: Option<gpui::Task<()>>,
    requests: Option<async_channel::Sender<Vec<String>>>,
    icons: tasks::Icons,
    apps: Vec<AppItem>,
    pins: Vec<String>,
    recent: Vec<Recent>,
    query: String,
    all: bool,
    cursor: usize,
    results: Vec<usize>,
    ready: bool,
    power: bool,
    confirm: Option<Power>,
    error: Option<&'static str>,
    menu: Option<AppMenu>,
    hidden: Vec<String>,
    restoring: bool,
}
impl Start {
    pub fn release(&mut self, cx: &mut Context<Bar>) {
        for image in self.icons.drain().filter_map(|(_, image)| image) {
            cx.drop_image(image, None);
        }
    }
    fn home(&self) -> bool {
        !self.all && !self.restoring && self.query.is_empty()
    }
    fn hidden(&self, path: &str) -> bool {
        self.hidden.iter().any(|p| p.eq_ignore_ascii_case(path))
    }
    fn filter(&mut self) {
        self.menu = None;
        self.cursor = 0;
        self.results = if self.home() {
            self.pins
                .iter()
                .filter(|p| !self.hidden(p))
                .filter_map(|p| {
                    self.apps
                        .iter()
                        .position(|a| a.path.eq_ignore_ascii_case(p))
                })
                .collect()
        } else {
            let mut indices: Vec<_> = self
                .apps
                .iter()
                .enumerate()
                .filter(|(_, a)| {
                    self.hidden(&a.path) == self.restoring
                        && a.name.to_lowercase().contains(&self.query)
                })
                .map(|(i, _)| i)
                .collect();
            if !self.query.is_empty() {
                indices
                    .sort_by_key(|&i| !self.apps[i].name.to_lowercase().starts_with(&self.query));
            }
            indices
        };
    }
    fn columns(&self) -> usize {
        if self.home() {
            6
        } else {
            2
        }
    }
    fn navigate(&mut self, key: u16, page_size: usize) {
        let cols = self.columns();
        let i = self.cursor;
        let next = match key {
            33 => i.saturating_sub(page_size),
            34 => (i + page_size).min(self.results.len().saturating_sub(1)),
            37 if i % cols > 0 => i - 1,
            39 if i % cols + 1 < cols => i + 1,
            38 if i >= cols => i - cols,
            40 => i + cols,
            _ => return,
        };
        if next < self.results.len() {
            self.cursor = next;
        }
    }
    fn count(&self, height: f32) -> usize {
        if self.home() {
            PAGE
        } else {
            2 * ((height - 126.) / 46.).floor().max(1.) as usize
        }
    }
    fn page(&self, n: usize) -> &[usize] {
        let first = self.cursor / n * n;
        &self.results[first..(first + n).min(self.results.len())]
    }
    fn refresh(&mut self, height: f32, cx: &mut Context<Bar>) {
        let mut paths: Vec<_> = self
            .page(self.count(height))
            .iter()
            .map(|&i| self.apps[i].path.clone())
            .collect();
        if self.home() {
            paths.extend(self.recent.iter().map(|a| a.path.clone()));
        }
        self.icons.retain(|p, image| {
            let keep = paths.contains(p);
            if !keep {
                if let Some(old) = image.take() {
                    cx.drop_image(old, None);
                }
            }
            keep
        });
        paths.retain(|p| !self.icons.contains_key(p));
        if let Some(tx) = &self.requests {
            let _ = tx.force_send(paths);
        }
        cx.notify();
    }
    fn toggle_pin(&mut self, i: usize) {
        let path = &self.apps[i].path;
        let mut pins = self.pins.clone();
        pins.retain(|p| !p.eq_ignore_ascii_case(path));
        if pins.len() == self.pins.len() {
            pins.push(path.clone());
        }
        self.error = save(
            &file("start-pins.json"),
            &serde_json::to_vec_pretty(&pins).unwrap(),
        )
        .err()
        .map(|_| "Could not save pins");
        if self.error.is_none() {
            self.pins = pins;
        }
        if self.home() {
            let old = self.cursor;
            self.filter();
            self.cursor = old.min(self.results.len().saturating_sub(1));
        }
    }
    fn icon(&self, path: &str, side: f32) -> Div {
        let base = div()
            .size(px(side))
            .flex_none()
            .flex()
            .items_center()
            .justify_center();
        if path.starts_with("ms-settings:") {
            return base
                .font_family("Segoe MDL2 Assets")
                .text_size(px(side * 0.85))
                .child("\u{e713}");
        }
        if let Some(Some(icon)) = self.icons.get(path) {
            base.child(gpui::img(icon.clone()).size(px(side)))
        } else {
            base.font_family("Segoe MDL2 Assets")
                .text_size(px(side * 0.7))
                .text_color(rgb(DIM))
                .child("\u{e71d}")
        }
    }
}
impl Bar {
    pub fn open_start_panel(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.details.start;
        let (tx, rx) = async_channel::unbounded();
        s.field = Form::search(&self.host, tx).ok();
        s.input = Some(cx.spawn(async move |this, cx| {
            while let Ok(key) = rx.recv().await {
                if this.update(cx, |b, cx| b.start_input(key, cx)).is_err() {
                    break;
                }
            }
        }));
        let (send, receive) = async_channel::bounded(2);
        let (requests, work) = async_channel::bounded::<Vec<String>>(1);
        s.requests = Some(requests);
        winsys::spawn_com(move || {
            let (apps, pins) = data::catalog();
            let hidden = std::fs::read(file("start-hidden.json"))
                .ok()
                .and_then(|buf| serde_json::from_slice::<Vec<String>>(&buf).ok())
                .unwrap_or_default();
            if send
                .send_blocking(Update::Apps(apps, pins, hidden))
                .is_err()
            {
                return;
            }
            if send.send_blocking(Update::Recent(data::recent())).is_err() {
                return;
            }
            while let Ok(paths) = work.recv_blocking() {
                let mut icons = tasks::Icons::new();
                for path in paths {
                    if work.is_closed() {
                        return;
                    }
                    if !work.is_empty() {
                        break;
                    }
                    icons.insert(path.clone(), tasks::icon(&path));
                }
                if !icons.is_empty() && send.send_blocking(Update::Icons(icons)).is_err() {
                    return;
                }
            }
        });
        s.worker = Some(cx.spawn(async move |this, cx| {
            while let Ok(update) = receive.recv().await {
                if this
                    .update(cx, |b, cx| {
                        let h = b.panel_height();
                        let s = &mut b.details.start;
                        match update {
                            Update::Apps(apps, pins, hidden) => {
                                s.hidden = hidden;
                                s.apps = apps;
                                s.pins = pins;
                                s.ready = true;
                                s.filter();
                            }
                            Update::Recent(items) => s.recent = items,
                            Update::Icons(batch) => {
                                for (path, icon) in batch {
                                    s.icons.entry(path).or_insert(icon);
                                }
                                // A page may have changed during extraction. Keep only current icons.
                            }
                        }
                        s.refresh(h, cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }
    fn start_launch(&mut self, path: String, cx: &mut Context<Self>) {
        self.switch(Panel::Closed, cx);
        winsys::spawn_com(move || winsys::launch(&path));
    }
    fn start_input(&mut self, key: Input, cx: &mut Context<Self>) {
        if self.details.start.menu.is_some() && !matches!(key, Input::Changed) {
            self.menu_key(key, cx);
            return;
        }
        let h = self.panel_height();
        let s = &mut self.details.start;
        let n = s.count(h);
        match key {
            Input::Navigate(27 | 8) if s.power => {
                s.power = false;
                s.confirm = None;
            }
            Input::Navigate(27) if !s.query.is_empty() => {
                if let Some(f) = &s.field {
                    f.clear_query();
                }
                s.query.clear();
                s.filter();
            }
            Input::Navigate(27 | 8) if s.all || s.restoring => {
                s.restoring = false;
                s.all = false;
                s.filter();
            }
            Input::Navigate(27) => return self.switch(Panel::Closed, cx),
            Input::Next => {
                s.all = s.home();
                s.restoring = false;
                s.query.clear();
                if let Some(f) = &s.field {
                    f.clear_query();
                }
                s.filter();
            }
            Input::Changed => {
                let query = s
                    .field
                    .as_ref()
                    .map_or_else(String::new, |f| f.query().to_lowercase());
                if query == s.query {
                    cx.notify();
                    return;
                }
                s.query = query;
                s.restoring = false;
                s.filter();
            }
            Input::Submit if !s.power => {
                if let Some(&i) = s.results.get(s.cursor) {
                    return self.activate_start_item(i, cx);
                }
            }
            Input::Navigate(k) if !s.power => s.navigate(k, n),
            _ => {}
        }
        s.refresh(h, cx);
    }
    fn start_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let h = self.panel_height();
        let s = &mut self.details.start;
        let n = s.count(h);
        if page * n < s.results.len() {
            s.cursor = page * n;
            s.refresh(h, cx);
        }
    }

    pub fn start_view(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.details.start;
        let h = self.panel_height();
        let n = s.count(h);
        let page = s.cursor / n;
        let pages = s.results.len().div_ceil(n);
        let name = std::env::var("USERNAME").unwrap_or_else(|_| "Account".into());
        let row = || div().flex().items_center();
        let button = || {
            row()
                .justify_center()
                .h(px(34.))
                .rounded(px(8.))
                .bg(rgb(0x202020))
                .cursor_pointer()
                .hover(|d| d.bg(rgb(0x373737)))
        };
        let symbol = |ch: &'static str| {
            button()
                .w(px(36.))
                .font_family("Segoe MDL2 Assets")
                .text_size(px(16.))
                .child(ch)
        };
        let heading = |t: &'static str| {
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(t)
        };
        let search = match &s.field {
            None => "Search unavailable".to_owned(),
            Some(f) if f.query().is_empty() => "Search apps".to_owned(),
            Some(f) => f.display(false).0,
        };
        let header = row()
            .h(px(68.))
            .px(px(26.))
            .gap(px(8.))
            .border_b_1()
            .border_color(rgb(0x303030))
            .child(
                row()
                    .w(px(157.))
                    .gap(px(10.))
                    .cursor_pointer()
                    .hover(|d| d.text_color(rgb(DIM)))
                    .child(
                        row()
                            .size(px(32.))
                            .justify_center()
                            .rounded_full()
                            .bg(rgb(0x323232))
                            .child(name.chars().take(1).collect::<String>().to_uppercase()),
                    )
                    .child(div().text_ellipsis().child(name))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|b, _, _, cx| {
                            b.start_launch("ms-settings:yourinfo".into(), cx)
                        }),
                    ),
            )
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .h(px(36.))
                    .px(px(15.))
                    .gap(px(10.))
                    .rounded_full()
                    .bg(rgb(0x212121))
                    .border_1()
                    .border_color(rgb(0x393939))
                    .cursor_text()
                    .child(div().font_family("Segoe MDL2 Assets").child("\u{e721}"))
                    .child(
                        div()
                            .text_color(rgb(if s.query.is_empty() { DIM } else { WHITE }))
                            .text_ellipsis()
                            .child(search),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|b, _, _, _| {
                            if let Some(f) = &b.details.start.field {
                                f.focus_field(false)
                            }
                        }),
                    ),
            )
            .child(symbol("\u{e713}").on_mouse_down(
                MouseButton::Left,
                cx.listener(|b, _, _, cx| b.start_launch("ms-settings:".into(), cx)),
            ))
            .child(symbol("\u{e7e8}").on_mouse_down(
                MouseButton::Left,
                cx.listener(|b, _, _, cx| {
                    let s = &mut b.details.start;
                    s.power = !s.power;
                    s.confirm = None;
                    cx.notify();
                }),
            ));
        let mut panel = div().bg(rgb(0x121212)).overflow_hidden().child(header);
        if s.power {
            let mut menu = div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .h(px(h - 68.));
            if let Some(p) = s.confirm {
                menu = menu
                    .child(heading("Save your work before continuing"))
                    .child(
                        row()
                            .gap(px(12.))
                            .child(button().w(px(120.)).child("Cancel").on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|b, _, _, cx| {
                                    b.details.start.confirm = None;
                                    cx.notify();
                                }),
                            ))
                            .child(button().w(px(120.)).child(p.name()).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |b, _, _, cx| {
                                    b.switch(Panel::Closed, cx);
                                    winsys::spawn_com(move || p.run());
                                }),
                            )),
                    );
            } else {
                for p in [
                    Power::Lock,
                    Power::Sleep,
                    Power::SignOut,
                    Power::Restart,
                    Power::Shutdown,
                ] {
                    menu = menu.child(button().w(px(225.)).child(p.name()).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |b, _, _, cx| {
                            b.details.start.confirm = Some(p);
                            cx.notify();
                        }),
                    ));
                }
            }
            return panel.child(menu);
        }
        let home = s.home();
        let title = if s.restoring {
            "Hidden apps"
        } else if home {
            "Pinned"
        } else if s.query.is_empty() {
            "All apps"
        } else {
            "Search results"
        };
        panel = panel.child(
            row()
                .px(px(28.))
                .justify_between()
                .h(px(54.))
                .child(heading(title))
                .child(self.app_hint(cx))
                .child(
                    button()
                        .h(px(28.))
                        .w(px(84.))
                        .text_size(px(12.))
                        .child(if home { "All apps  ›" } else { "‹  Back" })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|b, _, _, cx| {
                                if let Some(f) = &b.details.start.field {
                                    f.focus_field(false);
                                }
                                b.start_input(Input::Next, cx);
                            }),
                        ),
                ),
        );
        let recent_rows = if h >= 560. {
            3
        } else if h >= 465. {
            2
        } else if h >= 390. {
            1
        } else {
            0
        };
        let rec_height = if recent_rows == 0 {
            0.
        } else {
            52. + recent_rows as f32 * 49.
        };
        let tile_h = if home {
            ((h - 128. - rec_height) / 3.).min(94.)
        } else {
            46.
        };
        let cols = s.columns();
        let mut grid = div()
            .relative()
            .pl(px(26.))
            .h(px(tile_h * (n / cols) as f32))
            .on_scroll(cx.listener(move |b, e, _, cx| {
                let steps = b.wheel.steps("start-page", e);
                if steps != 0 {
                    b.start_page(page.saturating_add_signed(-steps.signum() as isize), cx);
                }
            }));
        if s.results.is_empty() {
            grid = grid.child(
                row()
                    .w(px(588.))
                    .h_full()
                    .justify_center()
                    .text_color(rgb(DIM))
                    .child(if !s.ready {
                        "Loading apps…"
                    } else if home {
                        "Open All apps and right-click an app to pin it."
                    } else {
                        "No matching apps"
                    }),
            );
        }
        for (r, chunk) in s.page(n).chunks(cols).enumerate() {
            let mut line = row().h(px(tile_h));
            for (c, &i) in chunk.iter().enumerate() {
                let app = &s.apps[i];
                let selected = page * n + r * cols + c == s.cursor;
                let mut tile = row()
                    .w(px(588. / cols as f32 - 4.))
                    .mx(px(2.))
                    .h(px(tile_h - 4.))
                    .rounded(px(9.))
                    .gap(px(7.))
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(0x303030)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |b, _, _, cx| {
                            b.activate_start_item(i, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |b, e: &MouseDownEvent, _, cx| {
                            b.open_app_menu(i, e, cx);
                        }),
                    );
                if selected {
                    tile = tile.bg(rgb(0x222222));
                }
                tile = if home {
                    tile.flex_col().justify_center().px(px(3.))
                } else {
                    tile.px(px(10.))
                };
                let size = if home {
                    (tile_h - 34.).clamp(16., 36.)
                } else {
                    26.
                };
                let label = div().text_size(px(12.)).child(app.name.clone());
                let label = if home && tile_h >= 80. {
                    label
                        .w(px(86.))
                        .h(px(30.))
                        .line_height(px(15.))
                        .text_center()
                        .line_clamp(2)
                        .overflow_hidden()
                } else {
                    label
                        .text_ellipsis()
                        .max_w(px(if home { 86. } else { 197. }))
                };
                tile = tile.child(s.icon(&app.path, size)).child(label);
                if !home && s.pins.iter().any(|p| p.eq_ignore_ascii_case(&app.path)) {
                    tile = tile.child(
                        div()
                            .ml_auto()
                            .font_family("Segoe MDL2 Assets")
                            .text_color(rgb(DIM))
                            .child("\u{e718}"),
                    );
                }
                line = line.child(tile);
            }
            grid = grid.child(line);
        }
        if pages > 1 {
            let mut dots = div()
                .absolute()
                .right(px(3.))
                .top(px(0.))
                .h_full()
                .flex()
                .flex_col()
                .justify_center();
            let first = page.saturating_sub(3).min(pages.saturating_sub(7));
            for p in first..(first + 7).min(pages) {
                dots = dots.child(
                    row()
                        .justify_center()
                        .size(px(18.))
                        .rounded_full()
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(0x333333)))
                        .child(
                            div()
                                .size(px(if p == page { 7. } else { 5. }))
                                .rounded_full()
                                .bg(rgb(if p == page { WHITE } else { 0x666666 })),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |b, _, _, cx| b.start_page(p, cx)),
                        ),
                );
            }
            grid = grid.child(dots);
        }
        panel = panel.child(grid);
        if home && !s.recent.is_empty() && recent_rows > 0 {
            let mut recent = div()
                .px(px(28.))
                .pt(px(12.))
                .child(row().h(px(32.)).child(heading("Recommended")));
            for pair in s.recent.chunks(2).take(recent_rows) {
                let mut line = row().h(px(49.));
                for item in pair {
                    let path = item.path.clone();
                    line = line.child(
                        row()
                            .w(px(292.))
                            .h(px(47.))
                            .gap(px(12.))
                            .px(px(8.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|d| d.bg(rgb(0x292929)))
                            .child(s.icon(&path, 30.))
                            .child(
                                div()
                                    .w(px(228.))
                                    .child(div().text_ellipsis().child(item.name.clone()))
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(rgb(DIM))
                                            .child(item.age.clone()),
                                    ),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |b, _, _, cx| b.start_launch(path.clone(), cx)),
                            ),
                    );
                }
                recent = recent.child(line);
            }
            panel = panel.child(recent);
        }
        if let Some(menu) = &s.menu {
            panel = panel.child(self.app_menu_view(menu, cx));
        }
        panel
    }
}
#[test]
fn arrows_follow_result_grid() {
    let mut s = Start {
        query: "pre".into(),
        results: (0..5).collect(),
        ..Default::default()
    };
    for (key, expected) in [
        (39, 1),
        (39, 1),
        (38, 1),
        (40, 3),
        (40, 3),
        (37, 2),
        (37, 2),
        (40, 4),
        (39, 4),
        (38, 2),
    ] {
        s.navigate(key, 4);
        assert_eq!(s.cursor, expected);
    }
}

#[test]
fn pages_and_search() {
    let mut s = Start::default();
    for i in 0..38 {
        let path = format!("App {i}");
        s.pins.push(path.clone());
        s.apps.push(AppItem {
            name: path.clone(),
            target: path.clone(),
            path,
        });
    }
    s.filter();
    assert_eq!(s.page(PAGE).len(), 18);
    s.cursor = 36;
    assert_eq!(s.page(PAGE), &[36, 37]);
    s.query = "app 2".into();
    s.filter();
    assert_eq!(s.cursor, 0);
    assert_eq!(s.results.len(), 11);
    assert_eq!(s.page(8)[0], 2);
    s.query = "none".into();
    s.filter();
    assert!(s.page(8).is_empty());
}
