//! Turning the screens off until someone is back. Sway leaves them off whatever is pressed, so
//! this stays, hears of the first key or touch, and turns them on again.

use std::thread::sleep;
use std::time::Duration;

use anyhow::{Context, Result};
use swayipc::Connection as Sway;
use wayland_client::{
    delegate_noop,
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_registry, wl_seat::WlSeat},
    Connection, Dispatch, EventQueue, QueueHandle,
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{Event, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

use crate::lock;
use crate::run::Turn;

/// Where it takes its turn, for the lock screen to know that a key only woke the screens.
pub const TURN: &str = "dark";

/// How long nothing is touched before a touch counts: the keys that asked for this are let go
/// by then. As long after waking, the same keys don't turn the screens off again.
const QUIET: Duration = Duration::from_secs(1);

/// Whether someone is there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Someone {
    Leaving,
    Gone,
    Back,
}

struct Watch {
    queue: EventQueue<Someone>,
    notifier: ExtIdleNotifierV1,
    seat: WlSeat,
}

impl Watch {
    fn new() -> Result<Self> {
        let connection = Connection::connect_to_env().context("connecting to the screen")?;
        let (globals, queue) = registry_queue_init::<Someone>(&connection)?;
        let qh = queue.handle();
        // The second version hears of every touch, also while a video keeps the screens on.
        let notifier = globals.bind(&qh, 2..=2, ());
        Ok(Self {
            notifier: notifier.context("this desktop does not say when it is touched")?,
            seat: globals
                .bind(&qh, 1..=1, ())
                .context("no keyboard or mouse")?,
            queue,
        })
    }

    /// Returns at the first touch after it has been quiet.
    fn wait(mut self) -> Result<()> {
        let quiet = QUIET.as_millis() as u32;
        let qh = self.queue.handle();
        self.notifier
            .get_input_idle_notification(quiet, &self.seat, &qh, ());
        let mut someone = Someone::Leaving;
        while someone != Someone::Back {
            self.queue.blocking_dispatch(&mut someone)?;
        }
        Ok(())
    }
}

/// The screens that are lit. In the docked laptop, its own is not one of them.
fn lit(sway: &mut Sway) -> Result<Vec<String>> {
    let outputs = sway.get_outputs()?.into_iter();
    let lit = outputs.filter(|output| output.active && output.power);
    Ok(lit.map(|output| output.name).collect())
}

fn light(sway: &mut Sway, screens: &[String]) -> Result<()> {
    let one = |screen: &String| format!("output {screen} power on");
    let all: Vec<String> = screens.iter().map(one).collect();
    // One that was unplugged meanwhile is no reason to stop.
    sway.run_command(all.join("; "))?;
    if lit(sway)?.is_empty() {
        sway.run_command("output * power on")?;
    }
    Ok(())
}

/// Locks, turns the screens off, and turns the same ones on at the first key or touch. Where they
/// are off already without this waiting, it turns them on.
pub fn dark() -> Result<()> {
    let Some(turn) = Turn::take(TURN, &std::process::id().to_string())? else {
        return Ok(());
    };
    let mut sway = Sway::new().context("connecting to Sway")?;
    let screens = lit(&mut sway)?;
    if screens.is_empty() {
        return light(&mut sway, &screens);
    }
    // Before anything is off: without it nothing would turn them on again.
    let watch = Watch::new()?;
    let locked = lock::lock();
    sway.run_command("output * power off")?;
    let waited = watch.wait();
    light(&mut sway, &screens)?;
    let _turn = turn.say("")?;
    sleep(QUIET);
    locked.and(waited)
}

impl Dispatch<ExtIdleNotificationV1, ()> for Someone {
    fn event(
        someone: &mut Self,
        _: &ExtIdleNotificationV1,
        event: Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        *someone = match event {
            Event::Idled => Someone::Gone,
            Event::Resumed => Someone::Back,
            _ => *someone,
        };
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Someone {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Someone: ExtIdleNotifierV1);
delegate_noop!(Someone: ignore WlSeat);
