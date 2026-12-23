use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use desktop_manager::finger::{watch, Finger};
use zbus::blocking::{connection::Builder, Connection};
use zbus::zvariant::OwnedObjectPath;

const READER: &str = "/net/reactivated/Fprint/Device/0";
const DEVICE: &str = "net.reactivated.Fprint.Device";

/// A bus of our own, with nobody else on it.
struct Bus(Child, String);

impl Bus {
    fn start() -> Self {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut address = String::new();
        BufReader::new(daemon.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Self(daemon, address.trim().to_string())
    }

    fn join(&self) -> Connection {
        join(&self.1)
    }

    /// Whether whoever had this name leaves the bus soon.
    fn loses(&self, name: &str) -> bool {
        let bus = self.join();
        let owned = || {
            let service = Some("org.freedesktop.DBus");
            let path = "/org/freedesktop/DBus";
            let reply = bus.call_method(service, path, service, "NameHasOwner", &name);
            reply.unwrap().body().deserialize::<bool>().unwrap()
        };
        let start = Instant::now();
        while owned() && start.elapsed() < SOON {
            thread::sleep(Duration::from_millis(20));
        }
        !owned()
    }
}

fn join(address: &str) -> Connection {
    Builder::address(address)
        .unwrap()
        .method_timeout(Duration::from_secs(5))
        .build()
        .unwrap()
}

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Manager {
    reader: bool,
}

#[zbus::interface(name = "net.reactivated.Fprint.Manager")]
impl Manager {
    fn get_default_device(&self) -> Result<OwnedObjectPath, Failure> {
        if self.reader {
            Ok(OwnedObjectPath::try_from(READER).unwrap())
        } else {
            Err(Failure::NoSuchDevice("no reader".into()))
        }
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "net.reactivated.Fprint.Error")]
enum Failure {
    #[zbus(error)]
    ZBus(zbus::Error),
    NoSuchDevice(String),
    NoEnrolledPrints(String),
}

struct Reader {
    fingers: bool,
    calls: Mutex<Sender<&'static str>>,
}

#[zbus::interface(name = "net.reactivated.Fprint.Device")]
impl Reader {
    fn claim(&self, person: &str) {
        assert_eq!(person, "");
        self.calls.lock().unwrap().send("claim").unwrap();
    }

    fn release(&self) {
        panic!("a lock that ends before the answer leaves fprintd stuck");
    }

    fn verify_start(&self, finger: &str) -> Result<(), Failure> {
        assert_eq!(finger, "any");
        if !self.fingers {
            return Err(Failure::NoEnrolledPrints("no finger".into()));
        }
        self.calls.lock().unwrap().send("start").unwrap();
        Ok(())
    }

    fn verify_stop(&self) {
        let _ = self.calls.lock().unwrap().send("stop");
    }
}

/// An fprintd whose reader does as it is told.
fn fprintd(bus: &Bus, reader: bool, fingers: bool) -> (Connection, Receiver<&'static str>) {
    let (calls, called) = channel();
    let calls = Mutex::new(calls);
    let service = Builder::address(bus.1.as_str())
        .unwrap()
        .serve_at("/net/reactivated/Fprint/Manager", Manager { reader })
        .unwrap()
        .serve_at(READER, Reader { fingers, calls })
        .unwrap()
        .name("net.reactivated.Fprint")
        .unwrap()
        .build()
        .unwrap();
    (service, called)
}

/// Watches in a thread, and hands over what it tells and the names it has on the bus. The first
/// channel closes when it returns.
fn watching(bus: &Bus) -> (Receiver<Finger>, Receiver<String>) {
    let (tell, told) = channel();
    let (name, names) = channel();
    let address = bus.1.clone();
    let connect = move || {
        let connection = join(&address);
        name.send(connection.unique_name().unwrap().to_string())?;
        Ok(connection)
    };
    thread::spawn(move || watch(connect, |finger| Ok(tell.send(finger)?)));
    (told, names)
}

fn say(service: &Connection, to: Option<&str>, said: &str, done: bool) {
    service
        .emit_signal(to, READER, DEVICE, "VerifyStatus", &(said, done))
        .unwrap();
}

const SOON: Duration = Duration::from_secs(3);

fn await_call(called: &Receiver<&'static str>, call: &str) {
    while called.recv_timeout(SOON).unwrap() != call {}
}

#[test]
fn a_known_finger_opens_and_others_are_told() {
    let bus = Bus::start();
    let (service, called) = fprintd(&bus, true, true);
    let (told, names) = watching(&bus);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Awaited));
    await_call(&called, "start");
    say(&service, None, "verify-retry-scan", false);
    say(&service, None, "verify-no-match", true);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Wrong));
    await_call(&called, "start");
    say(&service, None, "verify-match", true);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Right));
    assert!(told.recv_timeout(SOON).is_err(), "it has ended");
    assert!(
        bus.loses(&names.recv().unwrap()),
        "it gives the reader back"
    );
}

#[test]
fn five_wrong_fingers_end_it() {
    let bus = Bus::start();
    let (service, called) = fprintd(&bus, true, true);
    let (told, names) = watching(&bus);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Awaited));
    for touch in 1..=5 {
        await_call(&called, "start");
        say(&service, None, "verify-no-match", true);
        let expected = if touch < 5 {
            Finger::Wrong
        } else {
            Finger::Off
        };
        assert_eq!(told.recv_timeout(SOON), Ok(expected));
    }
    assert!(
        bus.loses(&names.recv().unwrap()),
        "it gives the reader back"
    );
    say(&service, None, "verify-match", true);
    assert!(told.recv_timeout(SOON).is_err(), "it listens no more");
}

#[test]
fn it_listens_again_after_sleep_and_still_counts() {
    let bus = Bus::start();
    let (service, called) = fprintd(&bus, true, true);
    let (told, names) = watching(&bus);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Awaited));
    await_call(&called, "start");
    say(&service, None, "verify-disconnected", true);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Off));
    assert!(
        bus.loses(&names.recv().unwrap()),
        "it gives the reader back"
    );
    await_call(&called, "start");
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Awaited));
    say(&service, None, "verify-match", true);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Right));
}

#[test]
fn only_fprintd_can_say_that_it_was_the_right_finger() {
    let bus = Bus::start();
    let (service, called) = fprintd(&bus, true, true);
    let (told, names) = watching(&bus);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Awaited));
    await_call(&called, "start");
    let liar = bus.join();
    say(&liar, None, "verify-match", true);
    say(&liar, Some(&names.recv().unwrap()), "verify-match", true);
    assert!(told.recv_timeout(Duration::from_secs(1)).is_err());
    say(&service, None, "verify-match", true);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Right));
}

#[test]
fn without_a_reader_or_a_finger_it_ends_at_once() {
    for (service, reader) in [(false, false), (true, false), (true, true)] {
        let bus = Bus::start();
        let _service = service.then(|| fprintd(&bus, reader, false));
        let start = Instant::now();
        watch(|| Ok(bus.join()), |finger| panic!("it told {finger:?}")).unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}
