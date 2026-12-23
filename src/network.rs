//! Wi-Fi, DNS and the VPN. NetworkManager holds the connections, and is asked over D-Bus; the VPN
//! is the `vpn` command's.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use zbus::blocking::{Connection, MessageIterator, Proxy};
use zbus::message::Type;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::MatchRule;

use crate::addresses::{self, Address};
use crate::bus::{self, property, Objects, Properties};
use crate::run::{output, Turn};

const SERVICE: &str = "org.freedesktop.NetworkManager";
const ROOT: &str = "/org/freedesktop/NetworkManager";
const DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const SAVED: &str = "org.freedesktop.NetworkManager.Settings.Connection";
/// The path that stands for none.
const NONE: &str = "/";
/// What turning the VPN on or off takes its turn at.
const VPN: &str = "vpn";

/// The DNS servers to pick from, by name.
pub const RESOLVERS: [(&str, [&str; 4]); 2] = [
    (
        "Cloudflare",
        [
            "1.1.1.1",
            "1.0.0.1",
            "2606:4700:4700::1111",
            "2606:4700:4700::1001",
        ],
    ),
    (
        "Google",
        [
            "8.8.8.8",
            "8.8.4.4",
            "2001:4860:4860::8888",
            "2001:4860:4860::8844",
        ],
    ),
];

/// What a network asks of who joins it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    Open,
    /// Open, and encrypted all the same.
    Owe,
    Password,
    /// WPA3 alone, whose passwords may be of any length.
    Wpa3,
    /// A person's own login, or a lock too old to use.
    Other,
}

impl Lock {
    /// Reads what an access point says of itself: its flags, and those of WPA and RSN together.
    pub fn read(flags: u32, keys: u32) -> Self {
        const PRIVACY: u32 = 0x1;
        // The first that fits: one network can offer several.
        const KEYS: [(u32, Lock); 4] = [
            (0x100, Lock::Password),
            (0x400, Lock::Wpa3),
            (0x200 | 0x2000, Lock::Other),
            (0x800, Lock::Owe),
        ];
        let old = [Lock::Open, Lock::Other][(flags & PRIVACY) as usize];
        let offered = KEYS.iter().find(|(bits, _)| keys & bits != 0);
        offered.map_or(old, |(_, lock)| *lock)
    }

    pub fn wants_password(self) -> bool {
        matches!(self, Lock::Password | Lock::Wpa3)
    }

    /// Whether a password could be the right one.
    pub fn fits(self, password: &str) -> bool {
        match self {
            Lock::Password => (8..=64).contains(&password.len()),
            _ => !password.is_empty(),
        }
    }

    fn key(self) -> Option<&'static str> {
        match self {
            Lock::Password => Some("wpa-psk"),
            Lock::Wpa3 => Some("sae"),
            Lock::Owe => Some("owe"),
            Lock::Open | Lock::Other => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wifi {
    pub ssid: Vec<u8>,
    /// In percent.
    pub strength: u8,
    pub lock: Lock,
    pub saved: bool,
    pub current: bool,
}

impl Wifi {
    pub fn name(&self) -> String {
        name(&self.ssid)
    }
}

fn name(ssid: &[u8]) -> String {
    String::from_utf8_lossy(ssid).into_owned()
}

/// The connection in use.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Link {
    pub name: String,
    /// The DNS servers a person set for it. None: those the network names.
    pub dns: Vec<String>,
    /// The DNS servers in use.
    pub servers: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Vpn {
    /// Its account has to be entered once.
    New,
    Off,
    TurningOn,
    On,
    TurningOff,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Network {
    pub link: Option<Link>,
    /// Whether Wi-Fi is switched on. Nothing without a Wi-Fi card.
    pub radio: Option<bool>,
    pub nearby: Vec<Wifi>,
    pub vpn: Option<Vpn>,
    /// This machine's own, on every interface.
    pub addresses: Vec<Address>,
}

/// One line for each network with a name: the one in use, those saved, and then the strongest.
pub fn tidy(mut seen: Vec<Wifi>) -> Vec<Wifi> {
    seen.retain(|wifi| wifi.ssid.iter().any(|byte| *byte != 0));
    seen.sort_by_key(|wifi| {
        (
            !wifi.current,
            !wifi.saved,
            Reverse(wifi.strength),
            wifi.name(),
        )
    });
    let mut kept: Vec<Wifi> = Vec::new();
    for wifi in seen {
        if !kept.iter().any(|other| other.ssid == wifi.ssid) {
            kept.push(wifi);
        }
    }
    kept
}

/// Reads "9.9.9.9 149.112.112.112", with spaces or commas.
pub fn addresses(text: &str) -> Option<Vec<IpAddr>> {
    let parts = text.split([' ', ',']).filter(|part| !part.is_empty());
    let addresses: Option<Vec<IpAddr>> = parts.map(|part| part.parse().ok()).collect();
    addresses.filter(|addresses| !addresses.is_empty())
}

/// "Cloudflare", or the addresses themselves, or "automatic" for none.
pub fn resolver(servers: &[String]) -> String {
    if servers.is_empty() {
        return "automatic".into();
    }
    RESOLVERS
        .iter()
        .find(|(_, addresses)| {
            addresses.len() == servers.len()
                && servers.iter().all(|one| addresses.contains(&one.as_str()))
        })
        .map_or_else(|| servers.join(", "), |(name, _)| name.to_string())
}

struct Manager {
    bus: Connection,
    objects: Objects,
}

type Settings = HashMap<String, Properties>;

impl Manager {
    fn connect(patience: Duration) -> Result<Self> {
        let bus = bus::system(patience)?;
        let objects = Objects::read(&bus, SERVICE, "/org/freedesktop")?;
        Ok(Self { bus, objects })
    }

    fn proxy(&self, path: &str, interface: &'static str) -> Result<Proxy<'static>> {
        Ok(Proxy::new(&self.bus, SERVICE, path.to_string(), interface)?)
    }

    /// The Wi-Fi card.
    fn card(&self) -> Option<&str> {
        self.objects.with(WIRELESS).min()
    }

    fn paths(&self, path: &str, interface: &str, name: &str) -> Vec<OwnedObjectPath> {
        self.objects.get(path, interface, name).unwrap_or_default()
    }

    /// The connection that traffic goes over.
    fn primary(&self) -> Option<OwnedObjectPath> {
        let path: OwnedObjectPath = self.objects.get(ROOT, SERVICE, "PrimaryConnection")?;
        (path.as_str() != NONE).then_some(path)
    }

    fn settings(&self, saved: &str) -> Result<Settings> {
        Ok(self.proxy(saved, SAVED)?.call("GetSettings", &())?)
    }

    fn link(&self) -> Option<Link> {
        let active = self.primary()?;
        let active = active.as_str();
        let saved: OwnedObjectPath = self.objects.get(active, ACTIVE, "Connection")?;
        let addresses: Option<OwnedObjectPath> = self.objects.get(active, ACTIVE, "Ip4Config");
        let servers: Option<Vec<Properties>> = addresses.and_then(|path| {
            let interface = "org.freedesktop.NetworkManager.IP4Config";
            self.objects.get(path.as_str(), interface, "NameserverData")
        });
        Some(Link {
            name: self.objects.get(active, ACTIVE, "Id")?,
            dns: self.settings(saved.as_str()).map_or(vec![], |it| dns(&it)),
            servers: servers
                .unwrap_or_default()
                .iter()
                .filter_map(|server| property(server, "address"))
                .collect(),
        })
    }

    /// The saved connections of the networks in reach, each with its network's name.
    fn saved(&self, card: &str) -> Vec<(Vec<u8>, OwnedObjectPath)> {
        self.paths(card, DEVICE, "AvailableConnections")
            .into_iter()
            .filter_map(|path| {
                let settings = self.settings(path.as_str()).ok()?;
                let ssid = property(settings.get("802-11-wireless")?, "ssid")?;
                Some((ssid, path))
            })
            .collect()
    }

    fn nearby(&self, card: &str) -> Vec<Wifi> {
        let saved = self.saved(card);
        let ssid = |point: &str| self.objects.get::<Vec<u8>>(point, POINT, "Ssid");
        let current: Option<OwnedObjectPath> =
            self.objects.get(card, WIRELESS, "ActiveAccessPoint");
        let current = current.and_then(|point| ssid(point.as_str()));
        let points = self.paths(card, WIRELESS, "AccessPoints");
        let seen = points.iter().filter_map(|point| {
            let point = point.as_str();
            let flags = |name| self.objects.get::<u32>(point, POINT, name).unwrap_or(0);
            let ssid = ssid(point)?;
            Some(Wifi {
                strength: self.objects.get(point, POINT, "Strength")?,
                lock: Lock::read(flags("Flags"), flags("WpaFlags") | flags("RsnFlags")),
                saved: saved.iter().any(|(saved, _)| *saved == ssid),
                current: current.as_ref() == Some(&ssid),
                ssid,
            })
        });
        tidy(seen.collect())
    }

    fn network(&self) -> Network {
        let card = self.card();
        let radio = card.and_then(|_| self.objects.get(ROOT, SERVICE, "WirelessEnabled"));
        Network {
            link: self.link(),
            radio,
            nearby: card.map(|card| self.nearby(card)).unwrap_or_default(),
            vpn: vpn(),
            addresses: addresses::list().unwrap_or_default(),
        }
    }
}

/// The DNS servers a connection was given by a person.
fn dns(settings: &Settings) -> Vec<String> {
    ["ipv4", "ipv6"]
        .iter()
        .filter_map(|part| property::<Vec<String>>(settings.get(*part)?, "dns-data"))
        .flatten()
        .collect()
}

fn read() -> Result<Network> {
    Manager::connect(Duration::from_millis(400)).map(|manager| manager.network())
}

/// How the network is. Without NetworkManager, what is known all the same.
pub fn now() -> Network {
    read().unwrap_or_else(|_| Network {
        vpn: vpn(),
        addresses: addresses::list().unwrap_or_default(),
        ..Network::default()
    })
}

/// Has the card look around, and returns once it has.
pub fn look() -> Result<()> {
    let manager = Manager::connect(Duration::from_secs(5))?;
    let card = manager.card().context("no Wi-Fi card")?;
    let card = manager.proxy(card, WIRELESS)?;
    let mut looks = card.receive_property_changed::<i64>("LastScan");
    // The first is the last look there was.
    looks.next();
    // Refused when it has only just looked.
    card.call::<_, _, ()>("RequestScan", &(HashMap::<&str, Value>::new(),))?;
    looks.next();
    Ok(())
}

/// Tells `heard` how the network is each time that is no longer `last`, until it returns false.
pub fn watch(mut last: Network, heard: impl Fn(Network) -> bool) -> Result<()> {
    let bus = bus::system(Duration::from_secs(5))?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(SERVICE)?
        .build();
    let signals = MessageIterator::for_match_rule(rule, &bus, None)?;
    let (tell, told) = mpsc::channel();
    thread::spawn(move || signals.map_while(|_| tell.send(()).ok()).for_each(drop));
    loop {
        let network = read()?;
        if network != last {
            last = network.clone();
            if !heard(network) {
                return Ok(());
            }
        }
        // The turning of the VPN is no news of NetworkManager's, so that is looked at.
        let turning = matches!(last.vpn, Some(Vpn::TurningOn | Vpn::TurningOff));
        let patience = Duration::from_millis(if turning { 300 } else { 60_000 });
        if told.recv_timeout(patience) == Err(RecvTimeoutError::Disconnected) {
            return Ok(());
        }
        // Changes come in bursts, which are read once.
        thread::sleep(Duration::from_millis(80));
        told.try_iter().for_each(drop);
    }
}

const WRONG: &str = "wrong password";

/// Why a card gave up, in NetworkManager's numbers.
fn why(reason: u32) -> String {
    match reason {
        7 => WRONG.into(),
        5 | 15..=17 => "joined, but it gave no address".into(),
        53 => "out of reach".into(),
        _ => format!("it did not answer (reason {reason})"),
    }
}

/// Waits for a card that was told to connect. What it does before that, such as leaving the last
/// network, does not count.
fn settle(states: &Receiver<(u32, u32)>, patience: Duration) -> Result<(), String> {
    let end = Instant::now() + patience;
    let mut begun = false;
    while let Ok((state, reason)) = states.recv_timeout(end - Instant::now().min(end)) {
        match state {
            40..=90 => begun = true,
            100 if begun => return Ok(()),
            120 => return Err(why(reason)),
            ..=30 if begun => return Err("stopped".into()),
            _ => {},
        }
    }
    Err("it took too long".into())
}

fn text(value: &str) -> Result<OwnedValue> {
    Ok(Value::from(value).try_into()?)
}

/// A new connection. What is left out, NetworkManager fills in.
fn new(ssid: &[u8], lock: Lock, password: Option<&str>) -> Result<Settings> {
    let mut settings = Settings::from([
        (
            "connection".into(),
            Properties::from([("id".into(), text(&name(ssid))?)]),
        ),
        (
            "802-11-wireless".into(),
            Properties::from([("ssid".into(), Value::from(ssid.to_vec()).try_into()?)]),
        ),
    ]);
    if let Some(key) = lock.key() {
        let mut security = Properties::from([("key-mgmt".into(), text(key)?)]);
        if let Some(password) = password {
            security.insert("psk".into(), text(password)?);
        }
        settings.insert("802-11-wireless-security".into(), security);
    }
    Ok(settings)
}

/// Connects to a network in reach, and returns once it is connected. Without a password it is one
/// that is saved or open. A new one is kept only when it worked.
pub fn join(ssid: &[u8], password: Option<&str>) -> Result<()> {
    let manager = Manager::connect(Duration::from_secs(20))?;
    let card = manager.card().context("no Wi-Fi card")?;
    let nearby = manager.nearby(card);
    let wifi = nearby.iter().find(|wifi| wifi.ssid == ssid);
    let wifi = wifi.context("out of reach")?;

    let device = manager.proxy(card, DEVICE)?;
    let changes = device.receive_signal("StateChanged")?;
    let (tell, states) = mpsc::channel();
    thread::spawn(move || {
        for change in changes {
            let Ok((state, _, reason)) = change.body().deserialize::<(u32, u32, u32)>() else {
                continue;
            };
            if tell.send((state, reason)).is_err() {
                break;
            }
        }
    });

    let root = manager.proxy(ROOT, SERVICE)?;
    let card = OwnedObjectPath::try_from(card)?;
    let any = OwnedObjectPath::try_from(NONE)?;
    let saved = manager.saved(card.as_str());
    let saved = saved.into_iter().find(|(saved, _)| saved == ssid);
    let patience = Duration::from_secs(90);
    if let Some((_, saved)) = saved {
        root.call::<_, _, OwnedObjectPath>("ActivateConnection", &(saved, card, any))?;
        return settle(&states, patience).map_err(|why| match why.as_str() {
            WRONG => anyhow!("the saved password is wrong, change it with nmtui"),
            _ => anyhow!(why),
        });
    }
    if wifi.lock.wants_password() && password.is_none() {
        bail!("it wants a password");
    }
    let settings = new(ssid, wifi.lock, password)?;
    let (added, _): (OwnedObjectPath, OwnedObjectPath) =
        root.call("AddAndActivateConnection", &(settings, card, any))?;
    settle(&states, patience).map_err(|why| {
        let forgotten = manager
            .proxy(added.as_str(), SAVED)
            .and_then(|added| Ok(added.call::<_, _, ()>("Delete", &())?));
        match forgotten {
            Ok(()) => anyhow!(why),
            Err(error) => anyhow!("{why}; it is still saved: {error:#}"),
        }
    })
}

pub fn set_radio(on: bool) -> Result<()> {
    let manager = Manager::connect(Duration::from_secs(5))?;
    Ok(manager
        .proxy(ROOT, SERVICE)?
        .set_property("WirelessEnabled", on)?)
}

/// Puts DNS servers in a connection's settings, in place of those its network names. None: back
/// to those.
pub fn put_dns(settings: &mut Settings, servers: &[IpAddr]) -> Result<()> {
    for (part, four) in [("ipv4", true), ("ipv6", false)] {
        let Some(section) = settings.get_mut(part) else {
            continue;
        };
        let method: String = property(section, "method").unwrap_or_default();
        // The others have no DNS of their own.
        if !["auto", "dhcp", "manual"].contains(&method.as_str()) {
            continue;
        }
        let own: Vec<String> = servers
            .iter()
            .filter(|server| server.is_ipv4() == four)
            .map(IpAddr::to_string)
            .collect();
        // The same list in the old form.
        section.remove("dns");
        section.insert("dns-data".into(), Value::from(own).try_into()?);
        let alone = Value::from(!servers.is_empty());
        section.insert("ignore-auto-dns".into(), alone.try_into()?);
    }
    Ok(())
}

/// Sets the DNS servers of the connection in use, at once and for the next times. Returns the
/// connection's name.
pub fn set_dns(servers: &[IpAddr]) -> Result<String> {
    let manager = Manager::connect(Duration::from_secs(20))?;
    let active = manager.primary().context("not connected")?;
    let active = active.as_str();
    let of = |name| manager.objects.get::<OwnedObjectPath>(active, ACTIVE, name);
    let saved = of("Connection").context("the connection went away")?;
    let mut settings = manager.settings(saved.as_str())?;
    put_dns(&mut settings, servers)?;
    const TO_DISK: u32 = 1;
    let none = HashMap::<&str, Value>::new();
    // The password is not among the settings read, and NetworkManager keeps it.
    manager
        .proxy(saved.as_str(), SAVED)?
        .call::<_, _, Properties>("Update2", &(settings, TO_DISK, none))?;
    for device in manager.paths(active, ACTIVE, "Devices") {
        manager
            .proxy(device.as_str(), DEVICE)?
            .call::<_, _, ()>("Reapply", &(Settings::new(), 0u64, 0u32))?;
    }
    manager
        .objects
        .get(active, ACTIVE, "Id")
        .context("the connection has no name")
}

fn home() -> Result<PathBuf> {
    dirs::home_dir().context("no home folder")
}

fn vpn_is_up() -> bool {
    Path::new("/sys/class/net/cyberghost").exists()
}

/// How the VPN is, on a machine that has CyberGhost's program.
fn vpn() -> Option<Vpn> {
    if !Path::new("/usr/bin/cyberghostvpn").exists() {
        return None;
    }
    let account = home().is_ok_and(|home| home.join(".cyberghost/config.ini").exists());
    Some(match (Turn::taken(VPN).as_deref(), vpn_is_up(), account) {
        (Some("on"), ..) => Vpn::TurningOn,
        (Some(_), ..) => Vpn::TurningOff,
        (None, true, _) => Vpn::On,
        (None, false, true) => Vpn::Off,
        (None, false, false) => Vpn::New,
    })
}

/// Turns the VPN on or off, after any turning that is under way, and returns what became of it.
pub fn set_vpn(on: bool) -> Result<String> {
    let word = if on { "on" } else { "off" };
    let turn = Turn::wait(VPN, word)?;
    let command = home()?.join(".local/bin/vpn");
    let command = command.to_string_lossy();
    let said = output(&command, &[word])?;
    // Before the next in line changes it again.
    let up = vpn_is_up();
    drop(turn);
    match (on, up) {
        (true, true) => Ok(output(&command, &["status"])?.trim().into()),
        (false, false) => Ok("off".into()),
        _ => {
            let last = said.lines().rfind(|line| !line.trim().is_empty());
            bail!("{}", last.unwrap_or("nothing happened").trim())
        },
    }
}
