//! Focus and raise an existing Wayland toplevel by app_id.
//!
//! Uses wlr-foreign-toplevel-management (implemented by labwc) to activate a
//! window from the top bar, the launcher, the single-instance relays and the
//! Alt+1..5 keybindings. A plain GTK present() from a background process has
//! no valid xdg_activation serial, so the compositor ignores it; a taskbar
//! style activate request is the protocol-correct way to focus a window.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::time::Duration;

use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
    self as handle, ZwlrForeignToplevelHandleV1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
    self as manager, ZwlrForeignToplevelManagerV1,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Activate,
    Minimize,
}

thread_local! {
    static TARGET: RefCell<String> = const { RefCell::new(String::new()) };
    static ACTION: Cell<Action> = const { Cell::new(Action::Activate) };
    static SEAT: RefCell<Option<wl_seat::WlSeat>> = const { RefCell::new(None) };
    static INFO: RefCell<HashMap<u32, (String, String)>> = RefCell::new(HashMap::new());
    static DONE: Cell<bool> = const { Cell::new(false) };
}

#[derive(Default)]
struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _state: &mut Self,
        _registry: &wl_registry::WlRegistry,
        _event: wl_registry::Event,
        _data: &GlobalListContents,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _state: &mut Self,
        _seat: &wl_seat::WlSeat,
        _event: wl_seat::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
    fn event(
        _state: &mut Self,
        _manager: &ZwlrForeignToplevelManagerV1,
        event: manager::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        if let manager::Event::Toplevel { toplevel } = event {
            // Keep the proxy alive until the manager stops; the events for the
            // handle are dispatched through the () data below.
            let _ = toplevel;
        }
    }

    event_created_child!(State, ZwlrForeignToplevelManagerV1, [
        manager::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ())
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
    fn event(
        _state: &mut Self,
        proxy: &ZwlrForeignToplevelHandleV1,
        event: handle::Event,
        _data: &(),
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        let id = proxy.id().protocol_id();
        match event {
            handle::Event::AppId { app_id } => {
                INFO.with(|m| m.borrow_mut().entry(id).or_default().0 = app_id);
            }
            handle::Event::Title { title } => {
                INFO.with(|m| m.borrow_mut().entry(id).or_default().1 = title);
            }
            handle::Event::Done => {
                let app_id = INFO.with(|m| m.borrow().get(&id).map(|v| v.0.clone()).unwrap_or_default());
                let target = TARGET.with(|t| t.borrow().clone());
                if app_id != target || DONE.with(|d| d.get()) {
                    return;
                }
                let action = ACTION.with(|a| a.get());
                if action == Action::Minimize {
                    // Taskbar-style minimise through wlr-foreign-toplevel:
                    // GTK's iconify() is not reliable on Wayland.
                    proxy.set_minimized();
                    DONE.with(|d| d.set(true));
                } else {
                    // Activating a toplevel focuses, raises and unminimises it.
                    let with_seat = SEAT.with(|s| {
                        if let Some(seat) = s.borrow().as_ref() {
                            proxy.activate(seat);
                            true
                        } else {
                            false
                        }
                    });
                    if with_seat {
                        DONE.with(|d| d.set(true));
                    }
                }
            }
            handle::Event::Closed => {
                INFO.with(|m| m.borrow_mut().remove(&id));
            }
            _ => {}
        }
    }
}

/// Ask the compositor to focus and raise the toplevel with `app_id`.
/// Returns true when the request was sent to a matching window.
pub fn activate_app(app_id: &str) -> bool {
    request(app_id, Action::Activate)
}

/// Ask the compositor to minimise the toplevel with `app_id`.
pub fn minimize_app(app_id: &str) -> bool {
    request(app_id, Action::Minimize)
}

fn request(app_id: &str, action: Action) -> bool {
    if std::env::var("WAYLAND_DISPLAY").unwrap_or_default().is_empty() {
        return false;
    }
    let Ok(conn) = Connection::connect_to_env() else {
        return false;
    };
    let Ok((globals, mut queue)) = registry_queue_init::<State>(&conn) else {
        return false;
    };
    let qh = queue.handle();
    let Ok(manager): Result<ZwlrForeignToplevelManagerV1, _> = globals.bind(&qh, 1..=1, ()) else {
        return false;
    };
    let Ok(seat): Result<wl_seat::WlSeat, _> = globals.bind(&qh, 1..=1, ()) else {
        return false;
    };
    TARGET.with(|t| *t.borrow_mut() = app_id.to_string());
    ACTION.with(|a| a.set(action));
    SEAT.with(|s| *s.borrow_mut() = Some(seat));
    DONE.with(|d| d.set(false));
    INFO.with(|m| m.borrow_mut().clear());

    let mut state = State;
    let mut tries = 0;
    while tries < 30 && !DONE.with(|d| d.get()) {
        if queue.roundtrip(&mut state).is_err() {
            break;
        }
        tries += 1;
        std::thread::sleep(Duration::from_millis(30));
    }
    if DONE.with(|d| d.get()) {
        // Deliver the activate request before disconnecting.
        let _ = queue.roundtrip(&mut state);
    }
    manager.stop();
    let _ = conn.flush();
    SEAT.with(|s| *s.borrow_mut() = None);
    DONE.with(|d| d.get())
}

/// Focus and raise `app_id` a few times from a detached helper process.
///
/// Used when a window is shown or restored from the app itself: the toplevel
/// may still be mapping or unminimising, and a separate process calling
/// `rigel-shell activate` is independent of this GTK main loop.
pub fn focus_later(app_id: &str) {
    let script = format!(
        "for d in 0.05 0.20 0.45 0.85 1.40; do sleep $d; /usr/bin/rigel-shell activate '{}' >/dev/null 2>&1; done",
        app_id.replace('\'', "")
    );
    let _ = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}
