//! Unlocking with a finger. The reader is fprintd's, which knows the person's fingers and says
//! whether one of them touched it.

use std::thread;
use std::time::Duration;

use anyhow::{bail, Result};
use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::OwnedObjectPath;

const SERVICE: &str = "net.reactivated.Fprint";
const MANAGER: &str = "/net/reactivated/Fprint/Manager";
/// After so many wrong touches only the password opens the screen.
const TOUCHES: u32 = 5;
/// Between two attempts to reach the reader.
const SHORTEST: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(30);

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
        let error = match listen(&connect()?, &tell, &mut wrong, &mut heard) {
            Ok(()) => return Ok(()),
            // Once it has listened, a missing reader is one that has yet to come back.
            Err(error) if !known && !heard && absent(&error) => return Ok(()),
            Err(error) => error,
        };
        // Sleep ends it, and so does another program that has the reader. Both pass.
        eprintln!("fingerprint reader: {error:#}");
        tell(Finger::Off)?;
        if heard {
            (known, pause) = (true, SHORTEST);
        }
        thread::sleep(pause);
        pause = (pause * 2).min(LONGEST);
    }
}

/// Whether there is nothing to listen to: no fprintd, no reader, or no finger it knows.
fn absent(error: &anyhow::Error) -> bool {
    let Some(zbus::Error::MethodError(name, ..)) = error.downcast_ref() else {
        return false;
    };
    [
        "org.freedesktop.DBus.Error.ServiceUnknown",
        "net.reactivated.Fprint.Error.NoSuchDevice",
        "net.reactivated.Fprint.Error.NoEnrolledPrints",
    ]
    .contains(&name.as_str())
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
