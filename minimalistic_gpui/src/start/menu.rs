//! Start owns this menu and the matching app list for the lifetime of one panel.
use super::*;
use std::path::{Path, PathBuf};

const MENU_WIDTH: f32 = 224.;
const MENU_HEIGHT: f32 = 184.;
const MARGIN: f32 = 9.;

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Location,
    Pin,
    Admin,
    Remove,
}

const ACTIONS: [Action; 4] = [Action::Location, Action::Pin, Action::Admin, Action::Remove];

pub(super) struct AppMenu {
    index: usize,
    position: (f32, f32),
    selection: Option<usize>,
    file: Option<PathBuf>,
}

fn location(path: &str) -> Option<PathBuf> {
    let p = Path::new(path);
    if p.is_absolute() {
        return Some(p.into());
    }
    // Some entries are built-in commands. Virtual apps and settings URIs
    // have no Start Menu file to select.
    let name = match path {
        "control" => "control.exe",
        "devmgmt.msc" | "appwiz.cpl" => path,
        _ => return None,
    };
    Some(
        PathBuf::from(std::env::var_os("SystemRoot")?)
            .join("System32")
            .join(name),
    )
}

fn menu_position(x: f32, y: f32, height: f32) -> (f32, f32) {
    let left = if x + MENU_WIDTH + MARGIN > Panel::Start.width() {
        x - MENU_WIDTH
    } else {
        x
    };
    let top = if y + MENU_HEIGHT + MARGIN > height {
        y - MENU_HEIGHT
    } else {
        y
    };
    (
        left.clamp(MARGIN, Panel::Start.width() - MENU_WIDTH - MARGIN),
        top.clamp(MARGIN, height - MENU_HEIGHT - MARGIN),
    )
}

impl AppMenu {
    fn enabled(&self, action: Action) -> bool {
        match action {
            Action::Location => self.file.is_some(),
            Action::Pin | Action::Remove => true,
            Action::Admin => self
                .file
                .as_ref()
                .and_then(|p| p.extension())
                .is_some_and(|e| {
                    ["exe", "lnk", "msc"]
                        .iter()
                        .any(|ext| e.eq_ignore_ascii_case(ext))
                }),
        }
    }

    fn step(&mut self, down: bool) {
        let n = ACTIONS.len();
        let mut i = self.selection.unwrap_or(if down { n - 1 } else { 0 });
        for _ in 0..n {
            i = (i + if down { 1 } else { n - 1 }) % n;
            if self.enabled(ACTIONS[i]) {
                self.selection = Some(i);
                break;
            }
        }
    }
}

impl Start {
    fn set_hidden(&mut self, i: usize, hide: bool, destination: &Path) {
        let path = &self.apps[i].path;
        let mut next = self.hidden.clone();
        next.retain(|p| !p.eq_ignore_ascii_case(path));
        if hide {
            next.push(path.clone());
        }
        if save(destination, &serde_json::to_vec_pretty(&next).unwrap()).is_err() {
            self.error = Some("Could not save hidden apps");
            return;
        }
        self.error = None;
        self.hidden = next;
        let old = self.cursor;
        self.filter();
        if self.restoring && self.results.is_empty() {
            self.restoring = false;
            self.all = true;
            self.filter();
        } else {
            self.cursor = old.min(self.results.len().saturating_sub(1));
        }
    }
}

impl Bar {
    pub(super) fn activate_start_item(&mut self, i: usize, cx: &mut Context<Self>) {
        let h = self.panel_height();
        let s = &mut self.details.start;
        if s.restoring {
            s.set_hidden(i, false, &file("start-hidden.json"));
            s.refresh(h, cx);
        } else {
            let path = s.apps[i].path.clone();
            self.start_launch(path, cx);
        }
    }

    pub(super) fn open_app_menu(&mut self, i: usize, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let height = self.panel_height();
        let y: f32 = e.position.y.into();
        let panel_top = self.host.height - BASE - 8. - height;
        let s = &mut self.details.start;
        if let Some(f) = &s.field {
            f.focus_field(false);
        }
        s.error = None;
        if let Some(index) = s.results.iter().position(|&v| v == i) {
            s.cursor = index;
        }
        s.menu = Some(AppMenu {
            index: i,
            position: menu_position(e.position.x.into(), y - panel_top, height),
            selection: None,
            file: location(&s.apps[i].path),
        });
        cx.notify();
    }

    pub(super) fn menu_key(&mut self, key: Input, cx: &mut Context<Self>) {
        let Some(menu) = &mut self.details.start.menu else {
            return;
        };
        match key {
            Input::Navigate(k @ (38 | 40)) => menu.step(k == 40),
            Input::Submit => {
                if let Some(index) = menu.selection {
                    return self.app_action(ACTIONS[index], cx);
                }
            }
            _ => self.details.start.menu = None,
        }
        cx.notify();
    }

    fn app_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let height = self.panel_height();
        let s = &mut self.details.start;
        let Some(menu) = s.menu.take() else { return };
        if !menu.enabled(action) {
            s.menu = Some(menu);
            return;
        }
        match action {
            Action::Pin => s.toggle_pin(menu.index),
            Action::Remove => s.set_hidden(menu.index, !s.restoring, &file("start-hidden.json")),
            Action::Location | Action::Admin => {
                let Some(path) = menu.file else { return };
                self.switch(Panel::Closed, cx);
                std::thread::spawn(move || super::shell::perform(&path, action == Action::Admin));
                return;
            }
        }
        s.refresh(height, cx);
    }

    pub(super) fn app_hint(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.details.start;
        let hint = div().text_color(rgb(DIM)).text_size(px(11.));
        if let Some(msg) = s.error {
            return hint.child(msg);
        }
        if s.restoring {
            return hint.child("Click an app to restore it");
        }
        if s.hidden.is_empty() {
            return hint.child("Right-click for options");
        }
        hint.px(px(10.))
            .py(px(6.))
            .rounded(px(7.))
            .bg(rgb(0x212121))
            .cursor_pointer()
            .hover(|d| d.bg(rgb(0x303030)).text_color(rgb(WHITE)))
            .child("Hidden apps")
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|b, _, _, cx| {
                    let h = b.panel_height();
                    let s = &mut b.details.start;
                    if let Some(f) = &s.field {
                        f.clear_query();
                        f.focus_field(false);
                    }
                    s.query.clear();
                    s.all = false;
                    s.restoring = true;
                    s.filter();
                    s.refresh(h, cx);
                }),
            )
    }

    pub(super) fn app_menu_view(&self, menu: &AppMenu, cx: &mut Context<Self>) -> Div {
        let s = &self.details.start;
        let app = &s.apps[menu.index];
        let pinned = s.pins.iter().any(|p| p.eq_ignore_ascii_case(&app.path));
        let mut card = div()
            .absolute()
            .left(px(menu.position.0))
            .top(px(menu.position.1))
            .w(px(MENU_WIDTH))
            .h(px(MENU_HEIGHT))
            .p(px(5.))
            .rounded(px(11.))
            .border_1()
            .border_color(rgb(0x424242))
            .bg(rgb(0x1c1c1c))
            .shadow_md()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(32.))
                    .px(px(9.))
                    .gap(px(9.))
                    .child(s.icon(&app.path, 18.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(0xbababa))
                            .text_ellipsis()
                            .child(app.name.clone()),
                    ),
            )
            .child(div().mx(px(6.)).my(px(3.)).h(px(1.)).bg(rgb(0x343434)));
        for (i, action) in ACTIONS.iter().copied().enumerate() {
            let (glyph, label) = match action {
                Action::Location => ("\u{e8b7}", "Open file location"),
                Action::Pin if pinned => ("\u{e77a}", "Unpin from Start"),
                Action::Pin => ("\u{e718}", "Pin to Start"),
                Action::Admin => ("\u{ea18}", "Run as administrator"),
                Action::Remove if s.restoring => ("\u{e7a7}", "Restore to Start"),
                Action::Remove => ("\u{e74d}", "Delete from Start"),
            };
            let row = div()
                .flex()
                .items_center()
                .gap(px(11.))
                .px(px(10.))
                .h(px(33.))
                .rounded(px(6.))
                .text_size(px(13.))
                .child(
                    div()
                        .w(px(16.))
                        .font_family("Segoe MDL2 Assets")
                        .text_size(px(15.))
                        .child(glyph),
                )
                .child(label);
            card = card.child(if menu.enabled(action) {
                row.cursor_pointer()
                    .when(menu.selection == Some(i), |r| r.bg(rgb(0x363636)))
                    .hover(|r| r.bg(rgb(0x343434)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |b, _, _, cx| {
                            cx.stop_propagation();
                            b.app_action(action, cx);
                        }),
                    )
            } else {
                row.text_color(rgb(0x858585))
            });
        }
        let mut overlay = div()
            .absolute()
            .left(px(0.))
            .top(px(0.))
            .size_full()
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation());
        for button in [MouseButton::Left, MouseButton::Right] {
            overlay = overlay.on_mouse_down(
                button,
                cx.listener(|b, _, _, cx| {
                    cx.stop_propagation();
                    b.details.start.menu = None;
                    cx.notify();
                }),
            );
        }
        overlay.child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_stays_inside_start_even_at_bottom_right() {
        for height in [280., 655.] {
            for (x, y) in [(0., 0.), (630., height - 1.), (410., 140.)] {
                let (x, y) = menu_position(x, y, height);
                assert!(x >= MARGIN && x + MENU_WIDTH <= Panel::Start.width() - MARGIN);
                assert!(y >= MARGIN && y + MENU_HEIGHT <= height - MARGIN);
            }
        }
    }

    #[test]
    fn actions_follow_the_kind_of_start_entry() {
        let mut menu = AppMenu {
            index: 0,
            position: (0., 0.),
            selection: None,
            file: None,
        };
        for path in ["ms-settings:", r"shell:AppsFolder\Test!App"] {
            menu.file = location(path);
            assert!(!menu.enabled(Action::Location));
            assert!(!menu.enabled(Action::Admin));
            assert!(menu.enabled(Action::Pin) && menu.enabled(Action::Remove));
        }
        menu.step(true);
        assert_eq!(menu.selection, Some(1));
        menu.step(true);
        assert_eq!(menu.selection, Some(3));
        menu.step(false);
        assert_eq!(menu.selection, Some(1));
        for path in [r"C:\Programs\Game.exe", r"C:\Programs\App.LNK"] {
            menu.file = location(path);
            assert!(ACTIONS.iter().all(|a| menu.enabled(*a)));
        }
        menu.file = location(r"C:\Programs\Website.url");
        assert!(menu.enabled(Action::Location) && !menu.enabled(Action::Admin));
    }

    #[test]
    fn removal_is_reversible_and_preserves_pins_and_files() {
        let root = std::env::temp_dir().join(format!("md-hidden-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let hidden = root.join("start-hidden.json");
        let program = root.join("Example.exe");
        std::fs::write(&program, b"test fixture").unwrap();
        let path = program.to_string_lossy().into_owned();
        let mut s = Start::default();
        s.apps.push(AppItem {
            name: "Example".into(),
            target: path.clone(),
            path: path.clone(),
        });
        s.pins.push(path);
        s.filter();
        assert_eq!(s.results, [0]);
        s.set_hidden(0, true, &hidden);
        assert!(s.error.is_none() && s.results.is_empty());
        s.hidden = serde_json::from_slice(&std::fs::read(&hidden).unwrap()).unwrap();
        s.all = true;
        s.filter();
        assert!(s.results.is_empty());
        s.query = "exam".into();
        s.filter();
        assert!(s.results.is_empty());
        s.query.clear();
        s.restoring = true;
        s.filter();
        assert_eq!(s.results, [0]);
        s.set_hidden(0, false, &hidden);
        assert!(!s.restoring && s.hidden.is_empty());
        s.all = false;
        s.filter();
        assert_eq!(s.results, [0]);
        assert_eq!(std::fs::read(&program).unwrap(), b"test fixture");
        std::fs::remove_file(hidden).unwrap();
        std::fs::remove_file(program).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    #[ignore = "supply MD_TEST_APP and MD_TEST_QUERY for a live Windows catalog check"]
    fn real_program_search() {
        winsys::com_init();
        let expected = std::env::var("MD_TEST_APP").unwrap();
        let (apps, pins) = data::catalog();
        let mut s = Start {
            apps,
            pins,
            query: std::env::var("MD_TEST_QUERY").unwrap().to_lowercase(),
            ..Start::default()
        };
        s.filter();
        let i = *s
            .results
            .iter()
            .find(|&&i| s.apps[i].path.eq_ignore_ascii_case(&expected))
            .expect("program missing from Start search");
        let path = location(&s.apps[i].path).unwrap();
        assert!(path.is_file());
        println!("Found {} with a selectable file in search", s.apps[i].name);
    }
}
