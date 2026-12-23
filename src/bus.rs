//! The system's services, over D-Bus.

use std::collections::HashMap;
use std::time::Duration;

use anyhow::Result;
use zbus::blocking::{connection::Builder, Connection};
use zbus::zvariant::{OwnedObjectPath, OwnedValue};

pub type Properties = HashMap<String, OwnedValue>;

/// Everything a service has, by path and then by interface.
pub struct Objects(HashMap<OwnedObjectPath, HashMap<String, Properties>>);

/// A connection on which no question waits longer than `patience`.
pub fn system(patience: Duration) -> Result<Connection> {
    Ok(Builder::system()?.method_timeout(patience).build()?)
}

/// The same to the person's own programs.
pub fn session(patience: Duration) -> Result<Connection> {
    Ok(Builder::session()?.method_timeout(patience).build()?)
}

/// All that one object says of itself.
pub fn properties(
    bus: &Connection,
    service: &str,
    path: &str,
    interface: &str,
) -> Result<Properties> {
    let asked = Some("org.freedesktop.DBus.Properties");
    let reply = bus.call_method(Some(service), path, asked, "GetAll", &interface)?;
    Ok(reply.body().deserialize()?)
}

impl Objects {
    /// Asks for all of it at once, at the path the service keeps its list on.
    pub fn read(bus: &Connection, service: &str, path: &str) -> Result<Self> {
        let manager = Some("org.freedesktop.DBus.ObjectManager");
        let reply = bus.call_method(Some(service), path, manager, "GetManagedObjects", &())?;
        Ok(Self(reply.body().deserialize()?))
    }

    pub fn get<T: TryFrom<OwnedValue>>(
        &self,
        path: &str,
        interface: &str,
        name: &str,
    ) -> Option<T> {
        let path = OwnedObjectPath::try_from(path).ok()?;
        property(self.0.get(&path)?.get(interface)?, name)
    }

    /// The paths that have an interface.
    pub fn with<'a>(&'a self, interface: &'a str) -> impl Iterator<Item = &'a str> {
        self.0
            .iter()
            .filter(move |(_, object)| object.contains_key(interface))
            .map(|(path, _)| path.as_str())
    }
}

pub fn property<T: TryFrom<OwnedValue>>(properties: &Properties, name: &str) -> Option<T> {
    T::try_from(properties.get(name)?.try_clone().ok()?).ok()
}
