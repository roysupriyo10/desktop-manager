//! The lock screen. Sway shows nothing else until this says that the password or the finger was
//! right: should it end in any other way, the screens stay covered, and `dm lock` starts swaylock
//! in its place.

use std::collections::HashSet;
use std::io::Write;
use std::thread;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::{Local, Timelike};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            channel::{self, Event, Sender},
            timer::{TimeoutAction, Timer},
            EventLoop,
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState, SimpleGlobal},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers, RepeatInfo},
        Capability, SeatHandler, SeatState,
    },
    session_lock::{
        SessionLock, SessionLockHandler, SessionLockState, SessionLockSurface,
        SessionLockSurfaceConfigure,
    },
    shm::{
        slot::{Buffer, SlotPool},
        Shm, ShmHandler,
    },
    subcompositor::SubcompositorState,
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{
        wl_keyboard::WlKeyboard, wl_output, wl_output::WlOutput, wl_seat::WlSeat, wl_shm::Format,
        wl_subsurface::WlSubsurface, wl_surface::WlSurface,
    },
    Connection, Dispatch, QueueHandle,
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};
use zbus::blocking::Proxy;

use crate::backdrop::Backdrop;
use crate::finger::{self, Finger};
use crate::paint::{self, Fonts, Sheet};
use crate::pam::{self, Password};
use crate::run::Turn;
use crate::state::{self, Notice};
use crate::{bus, dark};

/// What the threads beside the screen bring it.
enum News {
    Fonts(Fonts),
    Backdrop(Backdrop),
    Notices(Vec<Notice>),
    /// The laptop slept, and is awake again.
    Awake,
    /// Whether the password was right.
    Checked(bool),
    Finger(Finger),
}

struct Screen {
    output: WlOutput,
    cover: SessionLockSurface,
    cover_view: WpViewport,
    sheet: WlSurface,
    sheet_view: WpViewport,
    _part: WlSubsurface,
    /// In the units of windows, once it is known.
    size: Option<(u32, u32)>,
    scale: f32,
}

struct Lock {
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    shm: Shm,
    compositor: CompositorState,
    parts: SubcompositorState,
    viewporter: SimpleGlobal<WpViewporter, 1>,
    scales: Option<WpFractionalScaleManagerV1>,
    pool: SlotPool,
    news: Sender<News>,
    lock: SessionLock,
    screens: Vec<Screen>,
    keyboard: Option<WlKeyboard>,
    modifiers: Modifiers,
    fonts: Option<Fonts>,
    backdrop: Option<(Backdrop, Buffer)>,
    /// One dark dot, for as long as there is no backdrop.
    plain: Buffer,
    person: String,
    password: Password,
    checking: bool,
    /// Another was entered while the last is checked.
    again: bool,
    wrong: bool,
    finger: Finger,
    /// The notifications that were there before, and those that came since.
    known: Option<HashSet<u32>>,
    notices: Vec<(String, String)>,
    wake: Wake,
    end: Option<Result<()>>,
}

/// Tells the key that only wakes the screens or the laptop from the first of a password.
struct Wake {
    /// The last time the screens were turned off that a key has ended.
    dark: Option<String>,
    slept: Duration,
}

/// How long the laptop has slept since it was started.
fn slept() -> Duration {
    let read = |clock| {
        let mut time = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: the time is ours to be written to, and both clocks exist on every Linux.
        unsafe { libc::clock_gettime(clock, &mut time) };
        Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
    };
    read(libc::CLOCK_BOOTTIME).saturating_sub(read(libc::CLOCK_MONOTONIC))
}

impl Wake {
    fn new() -> Self {
        Self {
            dark: None,
            slept: slept(),
        }
    }

    fn awake(&mut self) {
        self.slept = slept();
    }

    /// Whether this key press is the one that ended the dark or the sleep.
    fn only_wakes(&mut self) -> bool {
        let before = std::mem::replace(&mut self.slept, slept());
        let rested = self.slept.saturating_sub(before) > Duration::from_millis(500);
        // Whoever turned the screens off says so until they are lit.
        let dark = Turn::taken(dark::TURN).filter(|mark| !mark.is_empty());
        let ended = dark.is_some() && dark != self.dark;
        if ended {
            self.dark = dark;
        }
        rested || ended
    }
}

/// Covers every screen, writes a byte to the output once they are, and returns when the right
/// password has been entered or the right finger has touched the reader.
pub fn show() -> Result<()> {
    let connection = Connection::connect_to_env().context("connecting to the screen")?;
    let (globals, queue) = registry_queue_init::<Lock>(&connection)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let parts = SubcompositorState::bind(compositor.wl_compositor().clone(), &globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let mut pool = SlotPool::new(4096, &shm)?;
    let (plain, dot) = pool.create_buffer(1, 1, 4, Format::Xrgb8888)?;
    dot[..4].copy_from_slice(&[0x11, 0x11, 0x11, 0xff]);

    let mut events: EventLoop<'static, Lock> = EventLoop::try_new()?;
    let (news, heard) = channel::channel();
    let handle = events.handle();
    handle
        .insert_source(heard, |event, (), lock: &mut Lock| {
            if let Event::Msg(news) = event {
                lock.hear(news);
            }
        })
        .map_err(|error| anyhow::anyhow!("listening for news: {error}"))?;
    let minute = || Duration::from_secs(60 - u64::from(Local::now().second().min(59)));
    handle
        .insert_source(Timer::from_duration(minute()), move |_, (), lock| {
            lock.draw();
            TimeoutAction::ToDuration(minute())
        })
        .map_err(|error| anyhow::anyhow!("starting the clock: {error}"))?;
    beside(&news);

    let lock = SessionLockState::new(&globals, &qh).lock(&qh)?;
    let mut window = Lock {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        viewporter: SimpleGlobal::bind(&globals, &qh)?,
        scales: globals.bind(&qh, 1..=1, ()).ok(),
        shm,
        compositor,
        parts,
        pool,
        news,
        lock,
        screens: vec![],
        keyboard: None,
        modifiers: Modifiers::default(),
        fonts: None,
        backdrop: None,
        plain,
        person: pam::person().unwrap_or_default(),
        password: Password::new(),
        checking: false,
        again: false,
        wrong: false,
        finger: Finger::Off,
        known: None,
        notices: vec![],
        wake: Wake::new(),
        end: None,
    };
    for output in window.outputs.outputs().collect::<Vec<_>>() {
        window.cover(&qh, output)?;
    }
    WaylandSource::new(connection.clone(), queue)
        .insert(events.handle())
        .map_err(|error| anyhow::anyhow!("listening to the screen: {error}"))?;
    let end = loop {
        events.dispatch(None, &mut window)?;
        if let Some(end) = window.end.take() {
            break end;
        }
    };
    if end.is_ok() {
        window.lock.unlock();
        connection.roundtrip()?;
    }
    end
}

/// Reads what takes a while, and listens to what can change, beside the screen.
fn beside(news: &Sender<News>) {
    let start = |work: fn(Sender<News>) -> Result<()>| {
        let news = news.clone();
        // The screen stays covered and takes the password without any of these.
        thread::spawn(move || {
            if let Err(error) = work(news) {
                eprintln!("lock screen: {error:#}");
            }
        });
    };
    start(|news| Ok(news.send(News::Fonts(Fonts::load()?))?));
    start(|news| Ok(news.send(News::Backdrop(Backdrop::load()?))?));
    start(|news| {
        let bus = zbus::blocking::Connection::session()?;
        let mako = Proxy::new(
            &bus,
            "org.freedesktop.Notifications",
            "/fr/emersion/Mako",
            "org.freedesktop.DBus.Properties",
        )?;
        let changes = mako.receive_signal("PropertiesChanged")?;
        news.send(News::Notices(state::notices()?))?;
        for _ in changes {
            news.send(News::Notices(state::notices()?))?;
        }
        Ok(())
    });
    start(|news| {
        let connect = || bus::system(Duration::from_secs(10));
        finger::watch(connect, |finger| Ok(news.send(News::Finger(finger))?))
    });
    start(|news| {
        let bus = bus::system(Duration::from_secs(5))?;
        let login = Proxy::new(
            &bus,
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
        )?;
        for sleep in login.receive_signal("PrepareForSleep")? {
            if !sleep.body().deserialize::<bool>()? {
                news.send(News::Awake)?;
            }
        }
        Ok(())
    });
}

impl Lock {
    fn cover(&mut self, qh: &QueueHandle<Self>, output: WlOutput) -> Result<()> {
        if self.screens.iter().any(|screen| screen.output == output) {
            return Ok(());
        }
        let surface = self.compositor.create_surface(qh);
        let (part, sheet) = self.parts.create_subsurface(surface.clone(), qh);
        part.set_position(paint::LEFT, paint::TOP);
        let viewporter = self.viewporter.get()?;
        let cover_view = viewporter.get_viewport(&surface, qh, ());
        let sheet_view = viewporter.get_viewport(&sheet, qh, ());
        if let Some(scales) = &self.scales {
            scales.get_fractional_scale(&surface, qh, surface.clone());
        }
        self.screens.push(Screen {
            cover: self.lock.create_lock_surface(surface, &output, qh),
            output,
            cover_view,
            sheet,
            sheet_view,
            _part: part,
            size: None,
            scale: 1.0,
        });
        Ok(())
    }

    fn hear(&mut self, news: News) {
        match news {
            News::Fonts(fonts) => self.fonts = Some(fonts),
            News::Backdrop(backdrop) => {
                if let Err(error) = self.hang(backdrop) {
                    eprintln!("lock screen: {error:#}");
                }
            },
            News::Notices(notices) => self.sort(&notices),
            News::Awake => self.wake.awake(),
            News::Checked(true) | News::Finger(Finger::Right) => {
                self.end = Some(Ok(()));
                return;
            },
            News::Checked(false) => {
                (self.checking, self.wrong) = (false, true);
                if std::mem::take(&mut self.again) {
                    self.check();
                }
            },
            News::Finger(finger) => {
                self.finger = finger;
                // The note is about the last attempt.
                self.wrong &= finger != Finger::Wrong;
            },
        }
        self.draw();
    }

    /// Hangs the wallpaper behind it.
    fn hang(&mut self, backdrop: Backdrop) -> Result<()> {
        let (width, height) = (backdrop.width as i32, backdrop.height as i32);
        let (buffer, canvas) =
            self.pool
                .create_buffer(width, height, width * 4, Format::Xrgb8888)?;
        canvas[..backdrop.pixels.len()].copy_from_slice(&backdrop.pixels);
        self.backdrop = Some((backdrop, buffer));
        for screen in &self.screens {
            self.back(screen);
        }
        Ok(())
    }

    /// Keeps the notifications that wait, and those that came since it was locked.
    fn sort(&mut self, notices: &[Notice]) {
        let ids = || notices.iter().map(|notice| notice.id).collect();
        let known = self.known.get_or_insert_with(ids);
        let new = |notice: &&Notice| notice.waiting || !known.contains(&notice.id);
        let head = |notice: &Notice| {
            let (app, title) = notice.head();
            (app.to_string(), title.replace('\n', " "))
        };
        self.notices = notices.iter().filter(new).map(head).collect();
    }

    fn check(&mut self) {
        if self.password.letters() == 0 {
            return;
        }
        if self.checking {
            self.again = true;
            return;
        }
        (self.checking, self.wrong) = (true, false);
        if self.finger == Finger::Wrong {
            self.finger = Finger::Awaited;
        }
        let password = std::mem::take(&mut self.password);
        let news = self.news.clone();
        thread::spawn(move || news.send(News::Checked(pam::opens(password))));
    }

    fn note(&self) -> &'static str {
        match (self.password.letters(), self.modifiers.caps_lock) {
            (_, true) => "Caps Lock is on",
            (0, _) if self.checking => "checking",
            (0, _) if self.wrong => "wrong password",
            (0, _) if self.finger == Finger::Wrong => "unknown finger",
            (0, _) if self.finger == Finger::Awaited => "password or finger",
            (0, _) => "password",
            _ => "",
        }
    }

    fn back(&self, screen: &Screen) {
        let Some(size) = screen.size else {
            return;
        };
        let surface = screen.cover.wl_surface();
        let buffer = match &self.backdrop {
            Some((backdrop, buffer)) => {
                let (left, top, width, height) = backdrop.part(size);
                screen.cover_view.set_source(left, top, width, height);
                buffer
            },
            None => &self.plain,
        };
        screen
            .cover_view
            .set_destination(size.0 as i32, size.1 as i32);
        // It never changes, so all screens can share it.
        surface.attach(Some(buffer.wl_buffer()), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        surface.commit();
    }

    fn draw(&mut self) {
        for place in 0..self.screens.len() {
            // Without its text it is still a lock, and it still takes the password.
            if let Err(error) = self.write(place) {
                eprintln!("lock screen: {error:#}");
            }
        }
    }

    fn write(&mut self, place: usize) -> Result<()> {
        let note = self.note();
        let screen = &self.screens[place];
        let (Some((width, height)), Some(fonts)) = (screen.size, &self.fonts) else {
            return Ok(());
        };
        let (across, down) = paint::sheet(width, height);
        let pixels = |size: u32| ((size as f32 * screen.scale).round() as i32).max(1);
        let (wide, tall) = (pixels(across), pixels(down));
        let (buffer, canvas) = self
            .pool
            .create_buffer(wide, tall, wide * 4, Format::Argb8888)?;
        let mut sheet = Sheet {
            pixels: canvas,
            width: wide as usize,
            height: tall as usize,
            scale: screen.scale,
        };
        let now = Local::now();
        let room = paint::lock_room(down).min(self.notices.len());
        let lock = paint::Lock {
            time: now.format("%-I:%M %p").to_string(),
            date: now.format("%A %-d %B").to_string(),
            person: &self.person,
            letters: self.password.letters(),
            note,
            wrong: self.wrong || self.finger == Finger::Wrong || self.modifiers.caps_lock,
            notices: &self.notices[..room],
        };
        sheet.draw_lock(&lock, fonts);
        screen
            .sheet_view
            .set_destination(across as i32, down as i32);
        buffer.attach_to(&screen.sheet)?;
        screen.sheet.damage_buffer(0, 0, wide, tall);
        screen.sheet.commit();
        screen.cover.wl_surface().commit();
        Ok(())
    }
}

impl SessionLockHandler for Lock {
    fn locked(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        // Whoever asked for the lock waits for this byte, or is gone.
        let mut output = std::io::stdout();
        let _ = output.write_all(b"\n").and_then(|()| output.flush());
    }

    fn finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: SessionLock) {
        self.end = Some(Err(anyhow::anyhow!("Sway did not let it lock the screen")));
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        cover: SessionLockSurface,
        configure: SessionLockSurfaceConfigure,
        _: u32,
    ) {
        let same = |screen: &Screen| screen.cover.wl_surface() == cover.wl_surface();
        let Some(place) = self.screens.iter().position(same) else {
            return;
        };
        self.screens[place].size = Some(configure.new_size);
        self.back(&self.screens[place]);
        self.draw();
    }
}

impl KeyboardHandler for Lock {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: &WlSurface,
        _: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if self.wake.only_wakes() {
            return self.draw();
        }
        match (event.keysym, self.modifiers.ctrl) {
            (Keysym::Return | Keysym::KP_Enter, _) | (Keysym::m | Keysym::j, true) => self.check(),
            (Keysym::Escape, _) | (Keysym::u | Keysym::w | Keysym::c | Keysym::BackSpace, true) => {
                self.password = Password::new();
            },
            (Keysym::BackSpace, false) => self.password.pop(),
            (_, false) if !self.modifiers.logo && !self.modifiers.alt => {
                self.password
                    .push(event.utf8.as_deref().unwrap_or_default());
            },
            _ => return,
        }
        self.draw();
    }

    /// A key counts once however long it is held. The app would have to count, and Sway can't
    /// always tell it in time that the key was let go.
    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: RepeatInfo,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        let caps = modifiers.caps_lock != self.modifiers.caps_lock;
        self.modifiers = modifiers;
        if caps {
            self.draw();
        }
    }
}

impl SeatHandler for Lock {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = self.seats.get_keyboard(qh, &seat, None).ok();
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard {
            if let Some(keyboard) = self.keyboard.take() {
                keyboard.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl OutputHandler for Lock {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: WlOutput) {
        if let Err(error) = self.cover(qh, output) {
            eprintln!("lock screen: {error:#}");
        }
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, output: WlOutput) {
        self.screens.retain(|screen| screen.output != output);
    }
}

impl Dispatch<WpFractionalScaleV1, WlSurface> for Lock {
    fn event(
        lock: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        surface: &WlSurface,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let wp_fractional_scale_v1::Event::PreferredScale { scale } = event else {
            return;
        };
        let mut screens = lock.screens.iter_mut();
        if let Some(screen) = screens.find(|screen| screen.cover.wl_surface() == surface) {
            screen.scale = scale as f32 / 120.0;
            lock.draw();
        }
    }
}

impl CompositorHandler for Lock {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: i32,
    ) {
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &WlOutput,
    ) {
    }
}

impl ShmHandler for Lock {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Lock {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }

    registry_handlers![OutputState, SeatState];
}

impl AsMut<SimpleGlobal<WpViewporter, 1>> for Lock {
    fn as_mut(&mut self) -> &mut SimpleGlobal<WpViewporter, 1> {
        &mut self.viewporter
    }
}

wayland_client::delegate_noop!(Lock: WpViewporter);
wayland_client::delegate_noop!(Lock: WpViewport);
wayland_client::delegate_noop!(Lock: WpFractionalScaleManagerV1);
delegate_registry!(Lock);
smithay_client_toolkit::delegate_dispatch2!(Lock);
