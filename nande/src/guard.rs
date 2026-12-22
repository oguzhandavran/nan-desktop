//! A panic in a panel or a built-in app must not take the session down.
//! Panel code runs inside `catch`; a panic closes that panel and shows a
//! notification, and the session goes on.

use std::cell::Cell;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

use crate::state::Nan;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Launcher,
    Dashboard,
    Weather,
    Help,
    Calendar,
    Reminders,
    Kanban,
    Clocks,
    Net,
    Center,
    Clipboard,
    Power,
    Switcher,
    Files,
    Tasks,
    App,
    Displays,
    Overview,
    Settings,
    Editor,
    ImageView,
    Tray,
    Drop,
    Osk,
}

impl Panel {
    pub fn name(self) -> &'static str {
        match self {
            Panel::Launcher => "launcher",
            Panel::Dashboard => "dashboard",
            Panel::Weather => "weather",
            Panel::Help => "help",
            Panel::Calendar => "calendar",
            Panel::Reminders => "reminders",
            Panel::Kanban => "kanban",
            Panel::Clocks => "clocks",
            Panel::Net => "network panel",
            Panel::Center => "notification center",
            Panel::Clipboard => "clipboard",
            Panel::Power => "power menu",
            Panel::Switcher => "window switcher",
            Panel::Files => "file manager",
            Panel::Tasks => "task manager",
            Panel::App => "tool",
            Panel::Displays => "displays",
            Panel::Overview => "overview",
            Panel::Settings => "settings",
            Panel::Editor => "text editor",
            Panel::ImageView => "image viewer",
            Panel::Tray => "tray menu",
            Panel::Drop => "dropdown",
            Panel::Osk => "on-screen keyboard",
        }
    }
}

thread_local! {
    /// True while guarded code runs: the crash hook then logs but leaves no
    /// "crashed last time" marker, since the session survives.
    static CATCHING: Cell<bool> = const { Cell::new(false) };
}

pub fn catching() -> bool {
    CATCHING.with(Cell::get)
}

/// Panels that panicked while drawing (drawing only sees `&Nan`); the event
/// loop closes them.
static FAILED: Mutex<Vec<(Panel, String)>> = Mutex::new(Vec::new());

/// Run `f`; a panic comes back as its message.
pub fn catch<R>(f: impl FnOnce() -> R) -> Result<R, String> {
    let outer = CATCHING.with(|c| c.replace(true));
    let r = catch_unwind(AssertUnwindSafe(f));
    CATCHING.with(|c| c.set(outer));
    r.map_err(|e| message(&*e))
}

/// Draw a panel; a panic queues it to be closed.
pub fn draw(panel: Panel, f: impl FnOnce()) {
    let r = catch(|| {
        // dev aid: NANDE_DEBUG_PANIC=help makes that panel panic (debug builds)
        #[cfg(debug_assertions)]
        {
            static PANIC: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
            if PANIC.get_or_init(|| std::env::var("NANDE_DEBUG_PANIC").ok()).as_deref() == Some(panel.name()) {
                panic!("NANDE_DEBUG_PANIC {}", panel.name());
            }
        }
        f()
    });
    if let Err(msg) = r {
        if let Ok(mut v) = FAILED.lock() {
            if !v.iter().any(|(p, _)| *p == panel) {
                v.push((panel, msg));
            }
        }
    }
}

fn message(e: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = e.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown error".into()
    }
}

impl Nan {
    /// Close a panel that panicked and say so.
    pub fn panel_failed(&mut self, panel: Panel, msg: &str) {
        tracing::error!("{} panicked: {msg}", panel.name());
        self.close_panel(panel);
        let short: String = msg.lines().next().unwrap_or("").chars().take(160).collect();
        self.toast(
            &crate::i18n::tf("{} crashed and was closed", &[crate::i18n::t(panel.name())]),
            &format!("{short}\nlog: ~/.local/state/nande/crash.log"),
            true,
        );
    }

    /// Close panels that panicked while drawing. Called once per loop turn.
    pub fn close_failed_panels(&mut self) {
        let failed = match FAILED.lock() {
            Ok(mut v) => std::mem::take(&mut *v),
            Err(_) => return,
        };
        for (panel, msg) in failed {
            self.panel_failed(panel, &msg);
        }
    }

    /// Drop the panel's state as is: its own close code may panic again.
    fn close_panel(&mut self, panel: Panel) {
        match panel {
            Panel::Launcher => self.launcher = None,
            Panel::Dashboard => self.dashboard = false,
            Panel::Weather => self.weather_panel = false,
            Panel::Help => self.help = false,
            Panel::Calendar => self.calendar = None,
            Panel::Reminders => self.reminders = None,
            Panel::Kanban => self.kanban = None,
            Panel::Clocks => self.clock_panel = None,
            Panel::Net => self.net_panel = None,
            Panel::Center => self.center = None,
            Panel::Clipboard => self.clip_panel = None,
            Panel::Power => self.power = None,
            Panel::Switcher => self.switcher = None,
            Panel::Files => self.files = None,
            Panel::Tasks => self.tasks = None,
            Panel::App => self.app = None,
            Panel::Displays => self.displays = None,
            Panel::Overview => self.overview = None,
            Panel::Settings => self.settings = None,
            Panel::Editor => {
                // keep the unsaved text if the editor's state still allows it
                let tabs = std::mem::take(&mut self.editor_tabs);
                for mut e in self.editor.take().into_iter().chain(tabs) {
                    let _ = catch(move || e.write_recovery());
                }
            }
            Panel::ImageView => self.image_view = None,
            Panel::Tray => self.tray_menu = None,
            Panel::Drop => self.drop = None,
            Panel::Osk => self.osk = None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catch_returns_value_or_message() {
        assert_eq!(catch(|| 7), Ok(7));
        let e = catch(|| -> i32 { panic!("boom {}", 1) }).unwrap_err();
        assert_eq!(e, "boom 1");
        assert!(!catching());
    }

    #[test]
    fn draw_queues_a_panel_once() {
        draw(Panel::Help, || panic!("a"));
        draw(Panel::Help, || panic!("b"));
        let v = std::mem::take(&mut *FAILED.lock().unwrap());
        assert_eq!(v, vec![(Panel::Help, "a".to_string())]);
    }
}
