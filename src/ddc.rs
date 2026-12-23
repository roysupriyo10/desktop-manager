//! A monitor's own settings, over DDC/CI on the i2c bus of its cable.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{bail, Context, Result};

const ADDRESS: u8 = 0x37;
const HOST: u8 = 0x51;
const I2C_SLAVE: libc::c_ulong = 0x0703;
/// The standard's wait between a request and its answer, and after a change.
const WAIT: Duration = Duration::from_millis(50);
const TRIES: usize = 4;

pub const BRIGHTNESS: u8 = 0x10;

pub struct Monitor {
    bus: File,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Value {
    pub now: u16,
    pub max: u16,
}

fn checksum(start: u8, bytes: &[u8]) -> u8 {
    bytes.iter().fold(start, |sum, byte| sum ^ byte)
}

/// One message to the monitor, ready to write.
pub fn message(body: &[u8]) -> Vec<u8> {
    let mut bytes = vec![HOST, 0x80 | body.len() as u8];
    bytes.extend_from_slice(body);
    bytes.push(checksum(ADDRESS << 1, &bytes));
    bytes
}

/// The value in a monitor's answer about `feature`.
pub fn answer(feature: u8, bytes: &[u8]) -> Result<Value> {
    let [_, 0x88, 0x02, result, code, _, max_high, max_low, high, low, sum, ..] = *bytes else {
        bail!("the monitor's answer is not one");
    };
    if checksum(0x50, &bytes[..10]) != sum {
        bail!("the monitor's answer came damaged");
    }
    if result != 0 || code != feature {
        bail!("the monitor does not have setting {feature:#04x}");
    }
    Ok(Value {
        now: u16::from_be_bytes([high, low]),
        max: u16::from_be_bytes([max_high, max_low]),
    })
}

impl Monitor {
    /// The monitor on a connector, such as `HDMI-A-1`.
    pub fn on(connector: &str) -> Result<Self> {
        let bus = std::fs::read_dir("/sys/class/drm")?
            .flatten()
            .filter(|entry| {
                let name = entry.file_name();
                name.to_string_lossy()
                    .split_once('-')
                    .is_some_and(|(card, rest)| card.starts_with("card") && rest == connector)
            })
            .find_map(|entry| std::fs::read_link(entry.path().join("ddc")).ok())
            .and_then(|link| link.file_name().map(|name| Path::new("/dev").join(name)))
            .with_context(|| format!("{connector} has no control channel"))?;
        let bus = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&bus)
            .with_context(|| format!("opening {}", bus.display()))?;
        // SAFETY: the file is open for the whole call, and I2C_SLAVE takes a plain number.
        if unsafe { libc::ioctl(bus.as_raw_fd(), I2C_SLAVE, libc::c_ulong::from(ADDRESS)) } < 0 {
            return Err(std::io::Error::last_os_error()).context("choosing the monitor on its bus");
        }
        Ok(Self { bus })
    }

    /// Holds the bus until this monitor is dropped, or says that another press has it.
    pub fn try_lock(&self) -> bool {
        // SAFETY: as above; flock takes no pointers.
        unsafe { libc::flock(self.bus.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
    }

    fn ask(&mut self, feature: u8) -> Result<Value> {
        self.bus.write_all(&message(&[0x01, feature]))?;
        sleep(WAIT);
        let mut bytes = [0; 12];
        self.bus.read_exact(&mut bytes)?;
        answer(feature, &bytes)
    }

    /// Monitors miss a question now and then, so it is asked a few times.
    pub fn get(&mut self, feature: u8) -> Result<Value> {
        let mut last = None;
        for _ in 0..TRIES {
            match self.ask(feature) {
                Ok(value) => return Ok(value),
                Err(error) => last = Some(error),
            }
            sleep(WAIT);
        }
        Err(last.expect("at least one try")).context("reading the monitor")
    }

    pub fn set(&mut self, feature: u8, value: u16) -> Result<()> {
        let [high, low] = value.to_be_bytes();
        self.bus
            .write_all(&message(&[0x03, feature, high, low]))
            .context("changing the monitor")?;
        sleep(WAIT);
        Ok(())
    }
}
