use chrono::{Local, TimeDelta, TimeZone};
use desktop_manager::audio::Device;
use desktop_manager::bar::{parts, Click, Extra};
use desktop_manager::network::{Link, Network, Vpn};
use desktop_manager::reminders::Reminder;
use desktop_manager::screen::Screen;
use desktop_manager::state::{count_new, Battery, Notice, State};
use desktop_manager::tray::App;

fn device(label: &str, muted: bool) -> Device {
    Device {
        name: label.into(),
        label: label.into(),
        level: 40,
        muted,
        current: true,
    }
}

fn state() -> State {
    State {
        speakers: vec![device("Headphones", false)],
        mics: vec![device("Digital Microphone", false)],
        network: Network {
            link: Some(Link {
                name: "Figr".into(),
                ..Link::default()
            }),
            ..Network::default()
        },
        screens: vec![(Screen::new("eDP-1", "0x4171", 2.0), Some(70))],
        battery: Some(Battery {
            level: 83,
            charging: true,
        }),
        ..State::default()
    }
}

fn text(state: &State, extra: &Extra) -> String {
    let now = Local.with_ymd_and_hms(2026, 12, 23, 14, 24, 0).unwrap();
    let parts = parts(state, extra, now);
    parts.iter().map(|part| part.full_text.as_str()).collect()
}

#[test]
fn the_line_has_only_what_there_is_to_say() {
    assert_eq!(
        text(&state(), &Extra::default()),
        " Network: Figr | Mic: Digital Microphone 40% | Vol: Headphones 40% \
         | Light: 70% | BAT: 83%+ | Wed 23 Dec 02:24 PM "
    );
}

#[test]
fn what_is_active_comes_first() {
    let mut state = state();
    let due = Local.with_ymd_and_hms(2026, 12, 23, 15, 36, 0).unwrap();
    let reminder = |due| Reminder {
        unit: String::new(),
        text: String::new(),
        due,
    };
    state.reminders = vec![reminder(due + TimeDelta::hours(1)), reminder(due)];
    state.tray = vec![App {
        service: ":1.5".into(),
        path: "/x".into(),
        name: "Slack".into(),
        ..App::default()
    }];
    state.speakers = vec![device("LG", true)];
    state.mics = vec![device("A microphone with a very long name", true)];
    state.network.vpn = Some(Vpn::On);
    let extra = Extra {
        awake: "claude".into(),
        person: "rs10figr".into(),
        new: 3,
    };
    assert_eq!(
        text(&state, &extra),
        " Slack | Reminder: 1h 12m | Awake: claude | Notifications: 3 | Network: Figr, VPN on \
         | Mic: A microphone with a ver… (Muted) | Vol: LG (Muted) | Light: 70% | BAT: 83%+ \
         | rs10figr | Wed 23 Dec 02:24 PM "
    );
}

#[test]
fn a_click_opens_that_place_in_the_menu() {
    let command = |line: &str| {
        let click = Click::read(line).expect("a click");
        let command = click.command().map(|words| words.join(" "));
        command.unwrap_or_default()
    };
    let now = Local::now();
    for part in parts(&state(), &Extra::default(), now) {
        let line = format!(r#",{{"name":"{}","button":1,"x":4}}"#, part.name);
        let expected = match part.name {
            "" => String::new(),
            name => format!("menu {name}"),
        };
        assert_eq!(command(&line), expected);
    }
    let app = r#"[{"name":"app","instance":":1.5/x","button":"#;
    assert_eq!(command(&format!("{app}1}}")), "click :1.5/x");
    assert_eq!(command(&format!("{app}3}}")), "menu tray --app :1.5/x");
    assert_eq!(command(&format!("{app}4}}")), "");
    assert!(Click::read("[").is_none());
}

#[test]
fn every_place_a_click_opens_is_one_the_menu_has() {
    use clap::ValueEnum;
    use desktop_manager::menu::Menu;
    for name in [
        "remind",
        "awake",
        "notifications",
        "network",
        "sound",
        "light",
        "system",
        "tray",
    ] {
        assert!(Menu::from_str(name, false).is_ok(), "{name}");
    }
}

#[test]
fn notifications_are_new_until_their_list_is_opened() {
    let notice = |id, app: &str, waiting| Notice {
        id,
        waiting,
        app_name: app.into(),
        ..Notice::default()
    };
    let notices = [
        notice(9, "Desktop", true),
        notice(8, "Slack", false),
        notice(7, "Desktop", false),
        notice(5, "Slack", false),
    ];
    assert_eq!(count_new(&notices, 0), 3, "our own only while they wait");
    assert_eq!(count_new(&notices, 5), 2);
    assert_eq!(count_new(&notices, 9), 0);
    assert_eq!(count_new(&notices, 90), 3, "the daemon counts anew");
    assert_eq!(count_new(&[], 9), 0);
}
