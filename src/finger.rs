//! Unlocking with a finger. The reader is fprintd's, which knows the person's fingers and says
//! whether one of them touched it.

use std::thread;
use std::time::Duration;

use anyhow::{bail, Result};
use zbus::blocking::proxy::PropertyIterator;
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedFd, OwnedObjectPath};

const LOGIN: &str = "org.freedesktop.login1";
const SERVICE: &str = "net.reactivated.Fprint";
const MANAGER: &str = "/net/reactivated/Fprint/Manager";
/// After so many wrong touches only the password opens the screen.
const TOUCHES: u32 = 5;
/// Between two attempts to reach the reader.
const SHORTEST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(30);
/// What fprintd needs to switch the reader off once nobody has it any more.
const OFF: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finger {
    /// The reader waits for one.
    Awaited,
    Right,
    Wrong,
    /// The reader doesn't listen: only the password counts.
    Off,
}

/// Tells of every touch until the right one, or until there were too many wrong ones. Without a
/// reader, or a finger it knows, it returns at once.
///
/// Only the lock that a person can see has the reader: the other people who are logged in may be
/// locked too, behind it, and there is one reader for all.
///
/// Every attempt has a connection of its own, and only its end gives the reader back. fprintd's
/// `Release` takes half a second, and a program that ends meanwhile, as the lock does once it is
/// open, leaves fprintd stuck with a reader that nobody can have any more.
pub fn watch(
    connect: impl Fn() -> Result<Connection>,
    tell: impl Fn(Finger) -> Result<()>,
) -> Result<()> {
    let mut wrong = 0;
    let mut known = false;
    let mut pause = SHORTEST;
    loop {
        let mut heard = false;
        let bus = connect()?;
        let end = listen(&bus, &tell, &mut wrong, &mut heard);
        let _ = bus.close();
        let error = match end {
            Ok(()) => return Ok(()),
            // Once it has listened, a missing reader is one that has yet to come back.
            Err(error) if !known && !heard && absent(&error) => return Ok(()),
            Err(error) => error,
        };
        // Sleep ends it, and so does another program that has the reader. Both pass.
        eprintln!("fingerprint reader: {error:#}");
        tell(Finger::Off)?;
        known |= heard;
        if heard || is(&error, &["org.freedesktop.login1.OperationInProgress"]) {
            pause = SHORTEST;
        }
        thread::sleep(pause);
        pause = (pause * 2).min(LONGEST);
    }
}

/// Whether a service answered with one of these errors.
fn is(error: &anyhow::Error, names: &[&str]) -> bool {
    let Some(zbus::Error::MethodError(name, ..)) = error.downcast_ref() else {
        return false;
    };
    names.contains(&name.as_str())
}

/// Whether there is nothing to listen to: no fprintd, no reader, or no finger it knows.
fn absent(error: &anyhow::Error) -> bool {
    let names = [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "net.reactivated.Fprint.Error.NoSuchDevice",
        "net.reactivated.Fprint.Error.NoEnrolledPrints",
    ];
    is(error, &names)
}

/// Gives the reader back before the laptop sleeps, and holds the sleep until it is off: one that
/// still looks for a finger keeps the processor half awake all night. While the laptop is on its
/// way to sleep, as when that is what locked the screen, this fails until it is awake again.
fn yield_to_sleep(bus: &Connection) -> Result<()> {
    let path = "/org/freedesktop/login1";
    let login = Proxy::new(bus, LOGIN, path, "org.freedesktop.login1.Manager")?;
    let sleeps = login.receive_signal("PrepareForSleep")?;
    let why = "switching the fingerprint reader off";
    let held: OwnedFd = login.call("Inhibit", &("sleep", "dm", why, "delay"))?;
    let bus = bus.clone();
    thread::spawn(move || {
        // The end of the connection ends this too.
        for sleep in sleeps {
            if sleep.body().deserialize().unwrap_or(false) {
                let _ = bus.close();
                thread::sleep(OFF);
                break;
            }
        }
        drop(held);
    });
    Ok(())
}

/// Whether the session of this lock is the one on the screen: now first, and then each change.
/// None without a session to ask about, as on a machine without logind.
fn in_front(bus: &Connection) -> Option<PropertyIterator<'static, bool>> {
    let path = "/org/freedesktop/login1";
    let login = Proxy::new(bus, LOGIN, path, "org.freedesktop.login1.Manager").ok()?;
    let session: OwnedObjectPath = login.call("GetSession", &"auto").ok()?;
    let session = Proxy::new(bus, LOGIN, session, "org.freedesktop.login1.Session").ok()?;
    session.get_property::<bool>("Active").ok()?;
    Some(session.receive_property_changed("Active"))
}

/// Waits until the lock can be seen, and gives the reader back once it no longer is.
fn yield_to_others(bus: &Connection) -> Result<()> {
    let Some(mut fronts) = in_front(bus) else {
        return Ok(());
    };
    loop {
        match fronts.next() {
            Some(front) if front.get()? => break,
            Some(_) => {},
            None => bail!("the bus is gone"),
        }
    }
    let bus = bus.clone();
    thread::spawn(move || {
        // The end of the connection ends this too.
        for front in fronts {
            if !front.get().unwrap_or(false) {
                let _ = bus.close();
                break;
            }
        }
    });
    Ok(())
}

fn listen(
    bus: &Connection,
    tell: &impl Fn(Finger) -> Result<()>,
    wrong: &mut u32,
    heard: &mut bool,
) -> Result<()> {
    let manager = Proxy::new(bus, SERVICE, MANAGER, "net.reactivated.Fprint.Manager")?;
    let path: OwnedObjectPath = manager.call("GetDefaultDevice", &())?;
    let reader = Proxy::new(bus, SERVICE, path, "net.reactivated.Fprint.Device")?;
    yield_to_others(bus)?;
    yield_to_sleep(bus)?;
    // No name stands for whoever asks.
    reader.call::<_, _, ()>("Claim", &"")?;
    touches(&reader, tell, wrong, heard)
}

fn touches(
    reader: &Proxy,
    tell: &impl Fn(Finger) -> Result<()>,
    wrong: &mut u32,
    heard: &mut bool,
) -> Result<()> {
    let mut news = reader.receive_signal("VerifyStatus")?;
    reader.call::<_, _, ()>("VerifyStart", &"any")?;
    *heard = true;
    tell(Finger::Awaited)?;
    loop {
        let said = loop {
            let Some(news) = news.next() else {
                bail!("the bus is gone");
            };
            // What isn't done is only a touch that was too short or off the middle.
            let (said, done): (String, bool) = news.body().deserialize()?;
            if done {
                break said;
            }
        };
        match said.as_str() {
            "verify-match" => return tell(Finger::Right),
            "verify-no-match" => *wrong += 1,
            _ => bail!("it says {said}"),
        }
        reader.call::<_, _, ()>("VerifyStop", &())?;
        if *wrong >= TOUCHES {
            return tell(Finger::Off);
        }
        tell(Finger::Wrong)?;
        reader.call::<_, _, ()>("VerifyStart", &"any")?;
    }
}
