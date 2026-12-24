use std::io::{BufRead, BufReader, PipeReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use desktop_manager::finger::{watch, Finger};
use zbus::blocking::{connection::Builder, Connection};
use zbus::zvariant::{OwnedFd, OwnedObjectPath};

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

/// The part of logind that is asked. Sleep waits for as long as anyone has the other end.
struct Login {
    /// On the way to sleep already.
    going: Arc<AtomicBool>,
    held: Mutex<Sender<PipeReader>>,
}

/// The session of the lock, and whether it is the one on the screen.
struct Session {
    active: bool,
}

const SESSION: &str = "/org/freedesktop/login1/session/_31";

#[zbus::interface(name = "org.freedesktop.login1.Session")]
impl Session {
    #[zbus(property)]
    fn active(&self) -> bool {
        self.active
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.freedesktop.login1")]
enum Refusal {
    #[zbus(error)]
    ZBus(zbus::Error),
    OperationInProgress(String),
}

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Login {
    fn get_session(&self, id: &str) -> OwnedObjectPath {
        assert_eq!(id, "auto");
        OwnedObjectPath::try_from(SESSION).unwrap()
    }

    fn inhibit(&self, what: &str, _who: &str, _why: &str, mode: &str) -> Result<OwnedFd, Refusal> {
        assert_eq!((what, mode), ("sleep", "delay"));
        if self.going.load(Ordering::SeqCst) {
            return Err(Refusal::OperationInProgress("going to sleep".into()));
        }
        let (reader, writer) = std::io::pipe().unwrap();
        self.held.lock().unwrap().send(reader).unwrap();
        Ok(std::os::fd::OwnedFd::from(writer).into())
    }
}

struct Sleep {
    service: Connection,
    going: Arc<AtomicBool>,
    held: Receiver<PipeReader>,
}

impl Sleep {
    fn on(bus: &Bus) -> Self {
        let (held, holds) = channel();
        let going = Arc::new(AtomicBool::new(false));
        let login = Login {
            going: going.clone(),
            held: Mutex::new(held),
        };
        let service = Builder::address(bus.1.as_str())
            .unwrap()
            .serve_at("/org/freedesktop/login1", login)
            .unwrap()
            .serve_at(SESSION, Session { active: true })
            .unwrap()
            .name("org.freedesktop.login1")
            .unwrap()
            .build()
            .unwrap();
        Self {
            service,
            going,
            held: holds,
        }
    }

    fn front(&self, active: bool) {
        let session = self.service.object_server();
        let session = session.interface::<_, Session>(SESSION).unwrap();
        session.get_mut().active = active;
        let held = session.get();
        zbus::block_on(held.active_changed(session.signal_emitter())).unwrap();
    }

    fn prepare(&self, going: bool) {
        self.going.store(going, Ordering::SeqCst);
        let interface = "org.freedesktop.login1.Manager";
        let path = "/org/freedesktop/login1";
        self.service
            .emit_signal(None::<&str>, path, interface, "PrepareForSleep", &going)
            .unwrap();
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
    let _sleep = Sleep::on(&bus);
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
    let _sleep = Sleep::on(&bus);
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
    let _sleep = Sleep::on(&bus);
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
    let _sleep = Sleep::on(&bus);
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
        let _sleep = Sleep::on(&bus);
        let _service = service.then(|| fprintd(&bus, reader, false));
        let start = Instant::now();
        watch(|| Ok(bus.join()), |finger| panic!("it told {finger:?}")).unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
    }
}

#[test]
fn the_reader_is_off_before_the_laptop_sleeps_and_listens_after() {
    let bus = Bus::start();
    let sleep = Sleep::on(&bus);
    let (_service, called) = fprintd(&bus, true, true);
    let (told, names) = watching(&bus);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Awaited));
    await_call(&called, "start");
    let mut held = sleep.held.recv_timeout(SOON).unwrap();
    sleep.prepare(true);
    let start = Instant::now();
    assert!(
        bus.loses(&names.recv().unwrap()),
        "it gives the reader back"
    );
    assert!(start.elapsed() < Duration::from_millis(500));
    assert_eq!(held.read(&mut [0]).unwrap(), 0, "and lets it sleep");
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(900), "too early: {took:?}");
    assert!(took < SOON, "logind waits five seconds at most: {took:?}");
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Off));
    thread::sleep(Duration::from_millis(1500));
    assert!(called.try_recv().is_err(), "nobody touches the reader");
    sleep.prepare(false);
    while told.recv_timeout(SOON).unwrap() != Finger::Awaited {}
}

#[test]
fn a_lock_on_the_way_to_sleep_leaves_the_reader_alone() {
    let bus = Bus::start();
    let sleep = Sleep::on(&bus);
    sleep.prepare(true);
    let (service, called) = fprintd(&bus, true, true);
    let (told, _names) = watching(&bus);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Off));
    thread::sleep(Duration::from_millis(2500));
    assert!(called.try_recv().is_err(), "nobody touches the reader");
    sleep.prepare(false);
    while told.recv_timeout(SOON).unwrap() != Finger::Awaited {}
    await_call(&called, "start");
    say(&service, None, "verify-match", true);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Right));
}

#[test]
fn a_lock_behind_another_person_leaves_the_reader_to_them() {
    let bus = Bus::start();
    let sleep = Sleep::on(&bus);
    sleep.front(false);
    let (_service, called) = fprintd(&bus, true, true);
    let (told, names) = watching(&bus);
    thread::sleep(Duration::from_millis(700));
    assert!(called.try_recv().is_err(), "nobody touches the reader");
    sleep.front(true);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Awaited));
    await_call(&called, "start");
    sleep.front(false);
    assert!(
        bus.loses(&names.recv().unwrap()),
        "it gives the reader back"
    );
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Off));
    thread::sleep(Duration::from_millis(1500));
    assert!(called.try_recv().is_err(), "and stays off it");
    sleep.front(true);
    assert_eq!(told.recv_timeout(SOON), Ok(Finger::Awaited));
}
