//! A window that wants attention. Sway marks it urgent, which keeps a hidden bar on the screen
//! until someone goes there. Here the mark is taken off at once and a notification stays instead:
//! left click goes to the window, right click dismisses it.
//!
//! This is the one part that stays running, and keeps the list of the tray too (`watcher`). It
//! sleeps until Sway, the notification daemon or an app says something.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use anyhow::{Context, Result};
use swayipc::{Connection, Event, EventType, Node, WindowChange, WindowEvent};
use zbus::blocking::{Connection as Bus, Proxy};
use zbus::zvariant::Value;

use crate::{copies, tray, watcher};

const APP: &str = "dm-attention";
/// What follows the app's name in the notification's title.
pub const WANTS: &str = " wants attention";
const SERVICE: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";

/// The notification shown for each window.
#[derive(Clone, Default)]
struct Shown(Arc<Mutex<HashMap<i64, u32>>>);

impl Shown {
    fn with<T>(&self, change: impl FnOnce(&mut HashMap<i64, u32>) -> T) -> T {
        change(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn window(&self, notification: u32) -> Option<i64> {
        self.with(|shown| {
            shown
                .iter()
                .find(|(_, one)| **one == notification)
                .map(|(window, _)| *window)
        })
    }
}

/// "org.telegram.desktop" as "Telegram", "google-chrome" as "Google chrome".
pub fn app_name(id: &str) -> String {
    let parts: Vec<&str> = id.split('.').filter(|part| !part.is_empty()).collect();
    let name = match parts[..] {
        [.., name, "desktop" | "Desktop"] => name,
        [.., name] => name,
        [] => "A window",
    };
    let name = name.replace(['-', '_'], " ");
    let mut letters = name.chars();
    letters.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

fn name_of(window: &Node) -> String {
    let class = || window.window_properties.as_ref()?.class.clone();
    app_name(&window.app_id.clone().or_else(class).unwrap_or_default())
}

fn show(bus: &Bus, window: &Node, before: u32) -> Result<u32> {
    let title = window.name.as_deref().unwrap_or_default();
    let title = title
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let hints = HashMap::from([("urgency", Value::from(2u8))]);
    let summary = format!("{}{WANTS}", name_of(window));
    let actions = vec!["default", "Go there"];
    let reply = bus.call_method(
        Some(SERVICE),
        PATH,
        Some(SERVICE),
        "Notify",
        &(
            APP,
            before,
            "",
            summary.as_str(),
            title.as_str(),
            actions,
            hints,
            0i32,
        ),
    )?;
    Ok(reply.body().deserialize()?)
}

fn close(bus: &Bus, notification: u32) {
    // Already gone is as good as closed.
    let _ = bus.call_method(
        Some(SERVICE),
        PATH,
        Some(SERVICE),
        "CloseNotification",
        &notification,
    );
}

/// Goes to the window whose notification is clicked.
fn clicks(bus: &Bus, shown: &Shown) -> Result<()> {
    let proxy = Proxy::new(bus, SERVICE, PATH, SERVICE)?;
    for signal in proxy.receive_signal("ActionInvoked")? {
        let (notification, _): (u32, String) = signal.body().deserialize()?;
        if let Some(window) = shown.window(notification) {
            Connection::new()?.run_command(format!("[con_id={window}] focus"))?;
            close(bus, notification);
        }
    }
    Ok(())
}

/// Takes the urgent mark off a window, and shows its notification instead. One that was asked for
/// from the tray a moment ago is gone to.
fn calm(sway: &mut Connection, bus: &Bus, shown: &Shown, window: &Node) -> Result<()> {
    if window.pid.is_some_and(tray::wanted) {
        sway.run_command(format!("[con_id={}] focus", window.id))?;
        return Ok(());
    }
    sway.run_command(format!("[con_id={}] urgent disable", window.id))?;
    let before = shown
        .with(|shown| shown.get(&window.id).copied())
        .unwrap_or(0);
    match show(bus, window, before) {
        Ok(id) => {
            shown.with(|shown| shown.insert(window.id, id));
        },
        Err(error) => eprintln!("showing {}: {error:#}", name_of(window)),
    }
    Ok(())
}

pub fn watch() -> Result<()> {
    let bus = Bus::session().context("connecting to the message bus")?;
    let shown = Shown::default();
    let mut sway = Connection::new().context("connecting to Sway")?;
    let events = Connection::new()?.subscribe([EventType::Window])?;
    thread::spawn({
        let (bus, shown) = (bus.clone(), shown.clone());
        move || {
            let ended = clicks(&bus, &shown);
            eprintln!("the notification daemon's signals ended: {ended:?}");
            // systemd starts the watch again.
            std::process::exit(1);
        }
    });
    thread::spawn(|| match copies::watch() {
        Ok(()) => std::process::exit(1),
        Err(error) => eprintln!("keeping what is copied: {error:#}"),
    });
    watcher::watch()?;
    // Those that asked before the watch began.
    let tree = sway.get_tree()?;
    for window in tree.iter().filter(|node| node.urgent && node.pid.is_some()) {
        calm(&mut sway, &bus, &shown, window)?;
    }
    for event in events {
        let Event::Window(event) = event? else {
            continue;
        };
        let WindowEvent {
            change,
            container: window,
            ..
        } = *event;
        match change {
            WindowChange::Urgent if window.urgent => calm(&mut sway, &bus, &shown, &window)?,
            WindowChange::Focus | WindowChange::Close => {
                if let Some(id) = shown.with(|shown| shown.remove(&window.id)) {
                    close(&bus, id);
                }
            },
            _ => {},
        }
    }
    Ok(())
}
