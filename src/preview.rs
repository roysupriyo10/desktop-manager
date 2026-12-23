//! The small picture in the corner after something was saved. It leaves by itself. Until then it
//! can be dragged into any window, a click opens the file, and a right click sends it away.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use image::DynamicImage;
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    data_device_manager::{
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{DataSourceHandler, DragSource},
        DataDeviceManagerState, WritePipe,
    },
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{calloop::EventLoop, calloop_wayland_source::WaylandSource},
    registry::{ProvidesRegistryState, RegistryState, SimpleGlobal},
    registry_handlers,
    seat::{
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
};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{
        wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
        wl_data_source::WlDataSource, wl_output, wl_pointer::WlPointer, wl_seat::WlSeat,
        wl_shm::Format, wl_surface::WlSurface,
    },
    Connection, QueueHandle,
};
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};

use crate::run::{detached, words, Turn};
use crate::thumbnail::{self, Kind};
use crate::{clipboard, screen};

const STAYS: Duration = Duration::from_secs(5);
/// After the mouse has left it.
const LINGERS: Duration = Duration::from_secs(2);
const MARGIN: i32 = 20;
const EDGE: f64 = 2.0;
/// The part of the screen it takes at most, each way.
const PART: u32 = 6;
/// How far the mouse goes before a click is a drag.
const FAR: f64 = 6.0;
const PNG: &str = "image/png";

/// What it can be dropped as: a picture is one itself, and everything is a file and its path.
pub fn kinds(path: &Path) -> Vec<String> {
    let picture = path.extension().is_some_and(|kind| kind == "png");
    let own = picture.then_some(PNG).into_iter();
    let others = clipboard::kinds(path).map(|(kind, _)| kind);
    own.chain(others)
        .chain(["text/plain", "UTF8_STRING"])
        .map(String::from)
        .collect()
}

fn give(path: &Path, kind: &str) -> Result<Vec<u8>> {
    if kind == PNG {
        return Ok(std::fs::read(path)?);
    }
    let known = clipboard::kinds(path)
        .into_iter()
        .find(|(one, _)| *one == kind);
    Ok(known.map_or_else(
        || path.to_string_lossy().into_owned().into_bytes(),
        |(_, text)| text.into_bytes(),
    ))
}

struct Press {
    serial: u32,
    at: (f64, f64),
}

struct Preview {
    registry: RegistryState,
    outputs: OutputState,
    seats: SeatState,
    shm: Shm,
    viewporter: SimpleGlobal<WpViewporter, 1>,
    pool: SlotPool,
    drags: DataDeviceManagerState,
    device: Option<DataDevice>,
    pointer: Option<WlPointer>,
    layer: LayerSurface,
    view: WpViewport,
    /// What follows the mouse while it is dragged.
    icon: WlSurface,
    icon_view: WpViewport,
    path: PathBuf,
    kind: Kind,
    picture: DynamicImage,
    size: (u32, u32),
    scale: f64,
    drawn: bool,
    pressed: Option<Press>,
    dragged: Option<DragSource>,
    writing: Vec<JoinHandle<()>>,
    /// When it leaves. None while the mouse is on it, or drags it.
    until: Option<Instant>,
    end: bool,
}

/// Only one at a time: a newer one takes the place of the last.
fn only_one() -> Result<Turn> {
    let me = std::process::id().to_string();
    for _ in 0..40 {
        if let Some(turn) = Turn::take("preview", &me)? {
            return Ok(turn);
        }
        let other = Turn::taken("preview").and_then(|other| other.parse::<i32>().ok());
        if let Some(other) = other {
            // SAFETY: a plain signal, to the one that has the turn.
            unsafe { libc::kill(other, libc::SIGTERM) };
        }
        thread::sleep(Duration::from_millis(10));
    }
    anyhow::bail!("the last preview does not leave")
}

/// Shows it until it leaves.
pub fn show(path: &Path) -> Result<()> {
    let path = path
        .canonicalize()
        .with_context(|| format!("no file {}", path.display()))?;
    let picture = thumbnail::open(&path).context("making the small picture")?;
    let _turn = only_one()?;
    let screen = screen::focused()?;
    let size = thumbnail::fit(
        (picture.width(), picture.height()),
        (screen.width / PART, screen.height / PART),
    );

    let connection = Connection::connect_to_env().context("connecting to the screen")?;
    let (globals, queue) = registry_queue_init::<Preview>(&connection)?;
    let qh = queue.handle();
    let compositor = CompositorState::bind(&globals, &qh)?;
    let layers = LayerShell::bind(&globals, &qh).context("this desktop has no layers")?;
    let viewporter = SimpleGlobal::<WpViewporter, 1>::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let surface = compositor.create_surface(&qh);
    let icon = compositor.create_surface(&qh);
    let view = viewporter.get()?.get_viewport(&surface, &qh, ());
    let icon_view = viewporter.get()?.get_viewport(&icon, &qh, ());
    let layer = layers.create_layer_surface(&qh, surface, Layer::Overlay, Some("preview"), None);
    layer.set_anchor(Anchor::BOTTOM | Anchor::RIGHT);
    layer.set_margin(0, MARGIN, MARGIN, 0);
    layer.set_exclusive_zone(-1);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
    layer.set_size(size.0, size.1);
    layer.commit();

    let mut events: EventLoop<'static, Preview> = EventLoop::try_new()?;
    WaylandSource::new(connection.clone(), queue)
        .insert(events.handle())
        .map_err(|error| anyhow::anyhow!("listening to the screen: {error}"))?;
    let mut preview = Preview {
        registry: RegistryState::new(&globals),
        outputs: OutputState::new(&globals, &qh),
        seats: SeatState::new(&globals, &qh),
        pool: SlotPool::new(4096, &shm)?,
        shm,
        viewporter,
        drags: DataDeviceManagerState::bind(&globals, &qh)?,
        device: None,
        pointer: None,
        layer,
        view,
        icon,
        icon_view,
        kind: Kind::of(&path),
        path,
        picture,
        size,
        scale: screen.scale,
        drawn: false,
        pressed: None,
        dragged: None,
        writing: vec![],
        until: Some(Instant::now() + STAYS),
        end: false,
    };
    while !preview.end {
        let left = preview
            .until
            .map(|until| until.saturating_duration_since(Instant::now()));
        if left == Some(Duration::ZERO) {
            break;
        }
        events.dispatch(left, &mut preview)?;
    }
    // Whoever it was dropped on may still be reading.
    for one in preview.writing.drain(..) {
        let _ = one.join();
    }
    Ok(())
}

impl Preview {
    /// Puts the small picture on a surface.
    fn draw(&mut self, icon: bool) -> Result<()> {
        let dots = |side: u32| ((f64::from(side) * self.scale).round() as u32).max(1);
        let (wide, tall) = (dots(self.size.0), dots(self.size.1));
        let edge = (EDGE * self.scale).round() as u32;
        let picture = thumbnail::draw(&self.picture, self.kind, (wide, tall), edge);
        let (buffer, canvas) =
            self.pool
                .create_buffer(wide as i32, tall as i32, wide as i32 * 4, Format::Argb8888)?;
        canvas[..picture.len()].copy_from_slice(&picture);
        let (surface, view) = if icon {
            (&self.icon, &self.icon_view)
        } else {
            (self.layer.wl_surface(), &self.view)
        };
        view.set_destination(self.size.0 as i32, self.size.1 as i32);
        buffer.attach_to(surface)?;
        surface.damage_buffer(0, 0, wide as i32, tall as i32);
        surface.commit();
        Ok(())
    }

    fn drag(&mut self, qh: &QueueHandle<Self>, press: &Press) {
        let Some(device) = &self.device else {
            return;
        };
        let source = self
            .drags
            .create_drag_and_drop_source(qh, kinds(&self.path), DndAction::Copy);
        source.start_drag(
            device,
            self.layer.wl_surface(),
            Some(&self.icon),
            press.serial,
        );
        self.dragged = Some(source);
        self.until = None;
        if let Err(error) = self.draw(true) {
            eprintln!("drawing what is dragged: {error:#}");
        }
    }

    fn open(&mut self) {
        let command = words(&["xdg-open", &self.path.to_string_lossy()]);
        if let Err(error) = detached(&command, None) {
            eprintln!("opening the file: {error:#}");
        }
        self.end = true;
    }
}

impl PointerHandler for Preview {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        _: &WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                PointerEventKind::Enter { .. } => self.until = None,
                PointerEventKind::Leave { .. } if self.dragged.is_none() => {
                    self.pressed = None;
                    self.until = Some(Instant::now() + LINGERS);
                },
                PointerEventKind::Press {
                    button: BTN_LEFT,
                    serial,
                    ..
                } => {
                    self.pressed = Some(Press {
                        serial,
                        at: event.position,
                    });
                },
                PointerEventKind::Press { .. } => self.end = true,
                PointerEventKind::Release {
                    button: BTN_LEFT, ..
                } if self.pressed.is_some() => self.open(),
                PointerEventKind::Motion { .. } => {
                    let far = |press: &mut Press| {
                        let (x, y) = event.position;
                        (x - press.at.0).hypot(y - press.at.1) > FAR
                    };
                    if let Some(press) = self.pressed.take_if(far) {
                        self.drag(qh, &press);
                    }
                },
                _ => {},
            }
        }
    }
}

impl DataSourceHandler for Preview {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }

    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        kind: String,
        mut pipe: WritePipe,
    ) {
        let path = self.path.clone();
        self.writing.push(thread::spawn(move || {
            let given = give(&path, &kind).and_then(|bytes| Ok(pipe.write_all(&bytes)?));
            if let Err(error) = given {
                eprintln!("giving it as {kind}: {error:#}");
            }
        }));
    }

    /// Dropped where nobody takes it: it is back in its corner.
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {
        self.dragged = None;
        self.until = Some(Instant::now() + LINGERS);
    }

    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}

    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {
        self.end = true;
    }

    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}

impl LayerShellHandler for Preview {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &LayerSurface) {
        self.end = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &LayerSurface,
        _: LayerSurfaceConfigure,
        _: u32,
    ) {
        if std::mem::replace(&mut self.drawn, true) {
            return;
        }
        if let Err(error) = self.draw(false) {
            eprintln!("drawing the preview: {error:#}");
            self.end = true;
        }
    }
}

impl SeatHandler for Preview {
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
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(qh, &seat).ok();
            self.device = Some(self.drags.get_data_device(qh, &seat));
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            if let Some(pointer) = self.pointer.take() {
                pointer.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: WlSeat) {}
}

/// What is dragged over the preview itself does not concern it.
impl DataDeviceHandler for Preview {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataDevice,
        _: f64,
        _: f64,
        _: &WlSurface,
    ) {
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64) {}

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}

    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
}

impl DataOfferHandler for Preview {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }

    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}

impl CompositorHandler for Preview {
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

impl OutputHandler for Preview {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }

    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl ShmHandler for Preview {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Preview {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }

    registry_handlers![OutputState, SeatState];
}

impl AsMut<SimpleGlobal<WpViewporter, 1>> for Preview {
    fn as_mut(&mut self) -> &mut SimpleGlobal<WpViewporter, 1> {
        &mut self.viewporter
    }
}

wayland_client::delegate_noop!(Preview: WpViewporter);
wayland_client::delegate_noop!(Preview: WpViewport);
delegate_registry!(Preview);
smithay_client_toolkit::delegate_dispatch2!(Preview);
