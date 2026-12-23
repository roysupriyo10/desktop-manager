//! The list of the apps in the tray. Apps look for whoever keeps it, tell it that they are there,
//! and stay out of the tray while nobody does. It is kept here, and not by the bar, so that it
//! outlives a reload of Sway.

use std::thread;

use anyhow::{Context, Result};
use zbus::blocking::connection::Builder;
use zbus::blocking::fdo::DBusProxy;
use zbus::blocking::Connection;
use zbus::fdo::RequestNameFlags;
use zbus::message::Header;
use zbus::object_server::SignalEmitter;

use crate::tray::{WATCHER, WATCHER_PATH};

const PATH: &str = "/StatusNotifierItem";

/// The address of an app that says it is there. It gives a name on the bus, or only the path on
/// which it answers.
pub fn address(said: &str, sender: &str) -> String {
    if said.starts_with('/') {
        format!("{sender}{said}")
    } else {
        format!("{said}{PATH}")
    }
}

/// The names that apps in a tray take, whoever they told.
pub fn is_app(name: &str) -> bool {
    let rest = name
        .strip_prefix("org.kde.")
        .or_else(|| name.strip_prefix("org.freedesktop."));
    rest.is_some_and(|rest| rest.starts_with("StatusNotifierItem-"))
}

#[derive(Default)]
struct Watcher {
    apps: Vec<String>,
}

impl Watcher {
    async fn add(&mut self, app: String, emitter: &SignalEmitter<'_>) -> zbus::Result<()> {
        if self.apps.contains(&app) {
            return Ok(());
        }
        self.apps.push(app.clone());
        Self::status_notifier_item_registered(emitter, &app).await?;
        self.registered_status_notifier_items_changed(emitter).await
    }

    /// Takes off what a name on the bus had there.
    async fn drop(&mut self, name: &str, emitter: &SignalEmitter<'_>) -> zbus::Result<()> {
        let its = |app: &String| app.split('/').next() == Some(name);
        let (gone, kept): (Vec<_>, Vec<_>) = self.apps.drain(..).partition(its);
        self.apps = kept;
        for app in &gone {
            Self::status_notifier_item_unregistered(emitter, app).await?;
        }
        if gone.is_empty() {
            return Ok(());
        }
        self.registered_status_notifier_items_changed(emitter).await
    }
}

#[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
impl Watcher {
    async fn register_status_notifier_item(
        &mut self,
        service: &str,
        #[zbus(header)] header: Header<'_>,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> zbus::fdo::Result<()> {
        let sender = header.sender().map(|sender| sender.as_str());
        let app = address(service, sender.unwrap_or_default());
        Ok(self.add(app, &emitter).await?)
    }

    /// Whoever shows the tray says so here. The bar and the menu always can.
    fn register_status_notifier_host(&self, _service: &str) {}

    #[zbus(property)]
    fn registered_status_notifier_items(&self) -> Vec<String> {
        self.apps.clone()
    }

    #[zbus(property)]
    fn is_status_notifier_host_registered(&self) -> bool {
        true
    }

    #[zbus(property)]
    fn protocol_version(&self) -> i32 {
        0
    }

    #[zbus(signal)]
    async fn status_notifier_item_registered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_item_unregistered(
        emitter: &SignalEmitter<'_>,
        service: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn status_notifier_host_registered(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

fn keep(bus: &Connection) -> Result<()> {
    let names = DBusProxy::new(bus)?;
    let changes = names.receive_name_owner_changed()?;
    let list = bus.object_server().interface::<_, Watcher>(WATCHER_PATH)?;
    let ours = bus.unique_name().context("no name on the bus")?.clone();
    // A bar with a tray of its own keeps the list for as long as it is there: then it is ours.
    bus.request_name_with_flags(WATCHER, RequestNameFlags::ReplaceExisting.into())?;
    for change in changes {
        let change = change.args()?;
        let (name, owner) = (change.name().as_str(), change.new_owner().as_ref());
        match owner {
            None => zbus::block_on(list.get_mut().drop(name, list.signal_emitter()))?,
            // Those that told whoever kept the list before, and may not tell again.
            Some(owner) if name == WATCHER && owner.as_str() == ours.as_str() => {
                for name in names.list_names()?.iter().filter(|name| is_app(name)) {
                    let app = address(name.as_str(), "");
                    zbus::block_on(list.get_mut().add(app, list.signal_emitter()))?;
                }
            },
            Some(_) => {},
        }
    }
    Ok(())
}

/// Keeps the list from now on, beside whatever else this process does.
pub fn watch() -> Result<()> {
    let bus = Builder::session()?
        .serve_at(WATCHER_PATH, Watcher::default())?
        .build()
        .context("connecting to the message bus")?;
    thread::spawn(move || {
        let ended = keep(&bus);
        eprintln!("the list of the tray ended: {ended:?}");
        // systemd starts the watch again.
        std::process::exit(1);
    });
    Ok(())
}
