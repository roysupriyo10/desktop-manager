//! The menu's window: one sheet over the whole screen, from the first key to the last. The
//! backdrop is a single stretched pixel, so only the sheet of text is ever drawn again.

use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            channel::{self, Event, Sender},
            EventLoop,
        },
        calloop_wayland_source::WaylandSource,
    },
    registry::{ProvidesRegistryState, RegistryState, SimpleGlobal},
    registry_handlers,
    seat::{
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers, RepeatInfo},
        pointer::{PointerEvent, PointerEventKind, PointerHandler, BTN_LEFT},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
        WaylandSurface,
    },
    shm::{slot::SlotPool, Shm, ShmHandler},
    subcompositor::SubcompositorState,
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{
        wl_keyboard::WlKeyboard, wl_output, wl_pointer::WlPointer, wl_region::WlRegion,
        wl_seat::WlSeat, wl_shm::Format, wl_subsurface::WlSubsurface, wl_surface::WlSurface,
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

use crate::browse::{Browser, Step};
use crate::clipboard;
use crate::menu::Action;
use crate::network::{self, Network};
use crate::paint::{self, Fonts, Sheet, BACKDROP};
use crate::state;

/// What the threads beside the window bring it.
enum News {
    Network(Network),
    Looked,
    Pasted(String),
}

struct Window {
    news: Sender<News>,
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    shm: Shm,
    viewporter: SimpleGlobal<WpViewporter, 1>,
    pool: SlotPool,
    layer: LayerSurface,
    back_view: WpViewport,
    sheet: WlSurface,
    sheet_view: WpViewport,
    _part: WlSubsurface,
    keyboard: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
    modifiers: Modifiers,
    /// The key that is held down, and when it counts again.
    held: Option<(KeyEvent, Instant)>,
    /// How long a key is held before it counts again, and how long between the times after.
    repeats: Option<(Duration, Duration)>,
    /// The screen's size in the units of windows, once it is known.
    size: Option<(u32, u32)>,
    scale: f32,
    menu: Browser,
    /// Taken when the first picture is drawn: they load while the window opens.
    fonts: Fonts,
    end: Option<Option<Action>>,
}

/// Shows the menu until something is chosen, and returns that once the window is gone.
/// `scale` is the screen's, when it is known, so that the first picture is already sharp.
pub fn show(
    menu: impl FnOnce() -> Result<(Browser, Fonts)>,
    scale: Option<f64>,
) -> Result<Option<Action>> {
    let connection = Connection::connect_to_env().context("connecting to the screen")?;
    let (globals, queue) = registry_queue_init::<Window>(&connection)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let layers = LayerShell::bind(&globals, &qh).context("this desktop has no layers")?;
    let parts = SubcompositorState::bind(compositor.wl_compositor().clone(), &globals, &qh)?;
    let viewporter = SimpleGlobal::<WpViewporter, 1>::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;

    let back = compositor.create_surface(&qh);
    let (part, sheet) = parts.create_subsurface(back.clone(), &qh);
    part.set_position(paint::LEFT, paint::TOP);
    // Clicks go to the backdrop, wherever they land.
    let nowhere = compositor.wl_compositor().create_region(&qh, ());
    sheet.set_input_region(Some(&nowhere));
    nowhere.destroy();
    let back_view = viewporter.get()?.get_viewport(&back, &qh, ());
    let sheet_view = viewporter.get()?.get_viewport(&sheet, &qh, ());
    if let Ok(scales) = globals.bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, ()) {
        scales.get_fractional_scale(&back, &qh, ());
    }
    let layer = layers.create_layer_surface(&qh, back, Layer::Overlay, Some("menu"), None);
    layer.set_anchor(Anchor::all());
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
    layer.commit();
    connection.flush()?;

    let (menu, fonts) = menu()?;
    let mut events: EventLoop<'static, Window> = EventLoop::try_new()?;
    WaylandSource::new(connection.clone(), queue)
        .insert(events.handle())
        .map_err(|error| anyhow::anyhow!("listening to the screen: {error}"))?;
    let (news, heard) = channel::channel();
    events
        .handle()
        .insert_source(heard, |event, (), window: &mut Window| {
            match event {
                Event::Msg(News::Network(network)) => window.menu.renew(network),
                Event::Msg(News::Looked) => window.menu.looked(),
                Event::Msg(News::Pasted(text)) => window.menu.paste(&text),
                Event::Closed => return,
            }
            window.draw();
        })
        .map_err(|error| anyhow::anyhow!("listening to the network: {error}"))?;
    let (changes, shown) = (news.clone(), menu.network().clone());
    thread::spawn(move || network::watch(shown, |now| changes.send(News::Network(now)).is_ok()));
    let mut window = Window {
        news,
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        pool: SlotPool::new(4096, &shm)?,
        shm,
        viewporter,
        layer,
        back_view,
        sheet,
        sheet_view,
        _part: part,
        keyboard: None,
        pointer: None,
        modifiers: Modifiers::default(),
        held: None,
        repeats: None,
        size: None,
        scale: scale.map_or(1.0, |scale| scale as f32),
        menu,
        fonts,
        end: None,
    };
    window.look();
    while window.end.is_none() {
        let wait = window
            .held
            .as_ref()
            .map(|(_, due)| due.saturating_duration_since(Instant::now()));
        events.dispatch(wait, &mut window)?;
        window.hold();
    }
    let chosen = window.end.take().flatten();
    // The last picture is off the screen before anything chosen begins.
    drop(window);
    connection.roundtrip()?;
    Ok(chosen)
}

impl Window {
    /// Does what a level needs that has just been opened, before it is drawn. The networks that
    /// are looked for come with the changes; an app in the tray answers here, in a few
    /// milliseconds.
    fn look(&mut self) {
        if let Some((app, item)) = self.menu.wants_items() {
            let items = app.items(item).ok();
            self.menu.fill(items);
        }
        if let Some(notices) = self.menu.saw() {
            state::saw(notices);
        }
        if self.menu.wants_look() {
            let news = self.news.clone();
            thread::spawn(move || {
                let _ = network::look();
                let _ = news.send(News::Looked);
            });
        }
    }

    /// Asks for the text that was copied, and types it once it is there.
    fn paste(&self) {
        let news = self.news.clone();
        thread::spawn(move || match clipboard::text() {
            Ok(text) => drop(news.send(News::Pasted(text))),
            Err(error) => eprintln!("pasting: {error:#}"),
        });
    }

    fn draw(&mut self) {
        let Some((width, height)) = self.size else {
            return;
        };
        if let Err(error) = self.picture(width, height) {
            eprintln!("drawing the menu: {error:#}");
            self.end = Some(None);
        }
    }

    fn picture(&mut self, width: u32, height: u32) -> Result<()> {
        let (across, down) = paint::sheet(width, height);
        self.menu.set_room(paint::room(down));
        let pixels = |size: u32| ((size as f32 * self.scale).round() as i32).max(1);
        let (wide, tall) = (pixels(across), pixels(down));
        let (buffer, canvas) = self
            .pool
            .create_buffer(wide, tall, wide * 4, Format::Argb8888)?;
        let mut sheet = Sheet {
            pixels: canvas,
            width: wide as usize,
            height: tall as usize,
            scale: self.scale,
        };
        sheet.draw(&self.menu, &self.fonts);
        self.sheet_view.set_destination(across as i32, down as i32);
        buffer.attach_to(&self.sheet)?;
        self.sheet.damage_buffer(0, 0, wide, tall);
        self.sheet.commit();
        self.layer.commit();
        Ok(())
    }

    fn backdrop(&mut self, width: u32, height: u32) -> Result<()> {
        let (buffer, canvas) = self.pool.create_buffer(1, 1, 4, Format::Argb8888)?;
        canvas[..4].copy_from_slice(&BACKDROP);
        self.back_view.set_destination(width as i32, height as i32);
        buffer.attach_to(self.layer.wl_surface())?;
        self.layer.wl_surface().damage_buffer(0, 0, 1, 1);
        Ok(())
    }

    fn follow(&mut self, step: Step) {
        match step {
            Step::Stay => self.look(),
            Step::Close => self.end = Some(None),
            Step::Run(action) => self.end = Some(Some(action)),
        }
    }

    fn key(&mut self, event: &KeyEvent) {
        let menu = &mut self.menu;
        // The keys of nvim's completion menu and of its fzf pickers.
        let step = match (event.keysym, self.modifiers.ctrl) {
            (Keysym::Escape, _)
            | (Keysym::c | Keysym::e | Keysym::h | Keysym::bracketleft, true) => menu.back(),
            (Keysym::Return | Keysym::KP_Enter, _) if self.modifiers.shift => match menu.enter() {
                Step::Run(Action::Shell(command, _)) => Step::Run(Action::Shell(command, true)),
                step => step,
            },
            (Keysym::Return | Keysym::KP_Enter, _) | (Keysym::y | Keysym::l | Keysym::m, true) => {
                menu.enter()
            },
            (key, ctrl) => {
                match (key, ctrl) {
                    (Keysym::Tab, _) if menu.in_shell() => menu.take(),
                    (Keysym::Tab, _) if menu.in_password() => menu.bare(),
                    (Keysym::Down | Keysym::Tab, _) | (Keysym::j | Keysym::n, true) => menu.turn(1),
                    (Keysym::Up | Keysym::ISO_Left_Tab, _) | (Keysym::k | Keysym::p, true) => {
                        menu.turn(-1)
                    },
                    (Keysym::Page_Down, _) | (Keysym::f | Keysym::d, true) => menu.half_page(1),
                    (Keysym::Page_Up, _) | (Keysym::b, true) => menu.half_page(-1),
                    (Keysym::Home, _) => menu.step(isize::MIN),
                    (Keysym::End, _) => menu.step(isize::MAX),
                    (Keysym::u, true) => menu.clear(),
                    (Keysym::v | Keysym::V, true) if self.modifiers.shift => return self.paste(),
                    (Keysym::w | Keysym::BackSpace, true) => menu.delete_word(),
                    (Keysym::BackSpace, false) => menu.backspace(),
                    (_, false) if !self.modifiers.logo && !self.modifiers.alt => {
                        menu.type_text(event.utf8.as_deref().unwrap_or_default());
                    },
                    _ => return,
                }
                Step::Stay
            },
        };
        self.follow(step);
        if self.end.is_none() {
            self.draw();
        }
    }
}

impl LayerShellHandler for Window {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.end = Some(None);
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _: u32,
    ) {
        let (width, height) = configure.new_size;
        if width == 0 || height == 0 || self.size == Some((width, height)) {
            return;
        }
        self.size = Some((width, height));
        if let Err(error) = self.backdrop(width, height) {
            eprintln!("drawing the backdrop: {error:#}");
        }
        self.draw();
    }
}

impl KeyboardHandler for Window {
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
        self.release();
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.key(&event);
        let once = matches!(
            event.keysym,
            Keysym::Return | Keysym::KP_Enter | Keysym::Escape
        );
        self.held = self
            .repeats
            .filter(|_| !once && !event.keysym.is_modifier_key())
            .map(|(first, _)| (event, Instant::now() + first));
    }

    fn update_repeat_info(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        info: RepeatInfo,
    ) {
        self.repeats = match info {
            RepeatInfo::Repeat { rate, delay } => {
                let delay = Duration::from_millis(u64::from(delay));
                Some((delay, Duration::from_secs(1) / rate.get()))
            },
            RepeatInfo::Disable => None,
        };
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.key(&event);
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        if self
            .held
            .as_ref()
            .is_some_and(|(held, _)| held.raw_code == event.raw_code)
        {
            self.release();
        }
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
        self.modifiers = modifiers;
    }
}

impl Window {
    /// Counts the held key again once it is due. It moves, types and deletes, but never chooses
    /// or closes twice.
    fn hold(&mut self) {
        let Some((_, between)) = self.repeats else {
            return;
        };
        let now = Instant::now();
        let Some((event, due)) = &mut self.held else {
            return;
        };
        if self.end.is_none() && *due <= now {
            *due = now + between;
            let event = event.clone();
            self.key(&event);
        }
    }

    fn release(&mut self) {
        self.held = None;
    }
}

impl PointerHandler for Window {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        let mut changed = false;
        for event in events {
            let line = paint::row_at(event.position.1 - f64::from(paint::TOP));
            match event.kind {
                PointerEventKind::Motion { .. } => {
                    changed |= line.is_some_and(|line| self.menu.point(line));
                },
                PointerEventKind::Press {
                    button: BTN_LEFT, ..
                } => {
                    let on = line.filter(|line| self.menu.view().nth(*line).is_some());
                    let step = match on {
                        Some(line) => {
                            self.menu.point(line);
                            self.menu.enter()
                        },
                        None => self.menu.back(),
                    };
                    self.follow(step);
                    changed = true;
                },
                PointerEventKind::Press { .. } => {
                    let step = self.menu.back();
                    self.follow(step);
                    changed = true;
                },
                PointerEventKind::Axis { vertical, .. } if vertical.absolute != 0.0 => {
                    self.menu.step(if vertical.absolute > 0.0 { 1 } else { -1 });
                    changed = true;
                },
                _ => {},
            }
        }
        if changed && self.end.is_none() {
            self.draw();
        }
    }
}

impl SeatHandler for Window {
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
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(qh, &seat).ok();
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Keyboard => {
                self.release();
                if let Some(keyboard) = self.keyboard.take() {
                    keyboard.release();
                }
            },
            Capability::Pointer => {
                if let Some(pointer) = self.pointer.take() {
                    pointer.release();
                }
            },
            _ => {},
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

impl Dispatch<WpFractionalScaleV1, ()> for Window {
    fn event(
        window: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            let scale = scale as f32 / 120.0;
            if (scale - window.scale).abs() > 0.004 {
                window.scale = scale;
                window.draw();
            }
        }
    }
}

impl CompositorHandler for Window {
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
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for Window {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for Window {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Window {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }

    registry_handlers![OutputState, SeatState];
}

impl AsMut<SimpleGlobal<WpViewporter, 1>> for Window {
    fn as_mut(&mut self) -> &mut SimpleGlobal<WpViewporter, 1> {
        &mut self.viewporter
    }
}

wayland_client::delegate_noop!(Window: WpViewporter);
wayland_client::delegate_noop!(Window: WpViewport);
wayland_client::delegate_noop!(Window: WlRegion);
wayland_client::delegate_noop!(Window: WpFractionalScaleManagerV1);
delegate_registry!(Window);
smithay_client_toolkit::delegate_dispatch2!(Window);
