use std::collections::HashMap;

use chrono::Local;
use desktop_manager::apps::App;
use desktop_manager::audio::{Device, Kind};
use desktop_manager::browse::{Browser, Step};
use desktop_manager::menu::{Action, Menu, Power};
use desktop_manager::network::{tidy, Link, Lock, Network, Vpn, Wifi};
use desktop_manager::screen::Screen;
use desktop_manager::state::State;

fn wifi(name: &str, strength: u8, lock: Lock, current: bool) -> Wifi {
    Wifi {
        ssid: name.into(),
        strength,
        lock,
        saved: current,
        current,
    }
}

fn browser(first: Menu) -> Browser {
    tagged(first, HashMap::new())
}

fn tagged(first: Menu, tags: HashMap<String, String>) -> Browser {
    let app = |name: &str| App {
        id: format!("{name}.desktop"),
        name: name.into(),
        command: vec![name.into()],
        terminal: false,
        folder: None,
        tags: String::new(),
    };
    let apps = [
        "Google Chrome",
        "Slack",
        "Sleeping Dogs",
        "Qt V4L2 test Utility",
        "Translate",
    ];
    let screens = vec![
        (Screen::new("HDMI-A-1", "LG HDR 4K", 1.6), Some(100)),
        (Screen::new("eDP-1", "0x4171", 2.0), Some(100)),
    ];
    let state = State {
        apps: apps.map(app).into(),
        network: Network {
            link: Some(Link {
                name: "Slow net".into(),
                ..Link::default()
            }),
            radio: Some(true),
            nearby: tidy(vec![
                wifi("Cafe", 40, Lock::Password, false),
                wifi("Slow net", 70, Lock::Password, true),
                wifi("Station", 90, Lock::Open, false),
            ]),
            vpn: None,
            addresses: vec![],
        },
        screens,
        ..State::default()
    };
    let mut browser = Browser::new(first, state, Local::now(), tags);
    browser.set_room(8);
    browser
}

fn shown(browser: &Browser) -> Vec<&str> {
    browser.view().map(|(_, row)| row.label.as_str()).collect()
}

fn chosen(browser: &Browser) -> &str {
    &browser
        .view()
        .find(|(chosen, _)| *chosen)
        .expect("a chosen row")
        .1
        .label
}

#[test]
fn it_opens_on_the_sections_and_typing_finds_apps_and_actions() {
    let mut menu = browser(Menu::Main);
    assert_eq!(shown(&menu)[..3], ["Apps", "Sound", "Light"]);
    assert!(!shown(&menu).contains(&"Slack"));
    menu.type_text("sl");
    assert_eq!(
        shown(&menu),
        [
            "Slack",
            "Sleeping Dogs",
            "Sleep",
            "Stay awake",
            "Translate",
            "Network",
            "Wi-Fi"
        ]
    );
    menu.clear();
    assert_eq!(shown(&menu)[0], "Apps");
}

#[test]
fn every_word_must_fit_and_case_does_not_matter() {
    let mut menu = browser(Menu::Main);
    menu.type_text("CHRO goo");
    assert_eq!(shown(&menu), ["Google Chrome"]);
    menu.type_text("x");
    assert!(shown(&menu).is_empty());
    assert_eq!(menu.enter(), Step::Stay, "nothing found, nothing done");
}

#[test]
fn a_level_opens_in_place_and_going_back_keeps_what_was_typed() {
    let mut menu = browser(Menu::Main);
    menu.type_text("syst");
    assert_eq!(chosen(&menu), "System");
    assert_eq!(menu.enter(), Step::Stay);
    assert_eq!((menu.path().as_str(), menu.typed()), ("~/system", ""));
    assert_eq!(menu.back(), Step::Stay);
    assert_eq!((menu.path().as_str(), menu.typed()), ("~", "syst"));
    assert_eq!(menu.back(), Step::Close);
}

#[test]
fn backspace_takes_letters_and_then_goes_back() {
    let mut menu = browser(Menu::Main);
    menu.type_text("syst");
    menu.enter();
    menu.type_text("lo");
    menu.backspace();
    menu.backspace();
    assert_eq!(menu.path(), "~/system");
    menu.backspace();
    assert_eq!(menu.path(), "~");
    menu.clear();
    menu.backspace();
    assert_eq!(menu.path(), "~", "the first level stays");
}

#[test]
fn restarting_is_asked_first_and_no_leads_back() {
    let mut menu = browser(Menu::System);
    menu.type_text("restart");
    assert_eq!(menu.enter(), Step::Stay);
    assert_eq!(chosen(&menu), "No, go back");
    assert_eq!(menu.enter(), Step::Stay);
    assert_eq!(menu.path(), "~/system");
    menu.enter();
    menu.turn(1);
    assert_eq!(menu.enter(), Step::Run(Action::Power(Power::Restart)));
}

#[test]
fn the_list_follows_the_choice() {
    let mut menu = browser(Menu::Main);
    menu.set_room(3);
    menu.step(3);
    assert_eq!(shown(&menu).len(), 3);
    assert_eq!(chosen(&menu), "Stay awake");
    menu.step(isize::MIN);
    assert_eq!(chosen(&menu), "Apps");
    menu.turn(-1);
    assert_eq!(chosen(&menu), "System", "past the first comes the last");
    assert!(menu.point(0) && !menu.point(7));
    menu.set_room(6);
    menu.step(isize::MIN);
    menu.half_page(1);
    assert_eq!(chosen(&menu), "Stay awake", "half of six rows down");
}

#[test]
fn a_reminder_is_shown_as_it_is_typed() {
    let mut menu = browser(Menu::Remind);
    assert_eq!(menu.preview(), None);
    menu.type_text("25m check build");
    assert_eq!(
        menu.preview(),
        Some(("in 25 min".into(), "check build".into()))
    );
    assert_eq!(
        menu.enter(),
        Step::Run(Action::Remind("25m check build".into()))
    );
    menu.clear();
    menu.type_text("check build");
    assert_eq!(menu.enter(), Step::Stay, "no time, no reminder");
}

#[test]
fn entries_are_found_by_other_words_and_by_several_at_once() {
    let first = |typed: &str| {
        let mut menu = browser(Menu::Main);
        menu.type_text(typed);
        shown(&menu)
            .first()
            .map(|label| label.to_string())
            .unwrap_or_default()
    };
    for (typed, entry) in [
        ("wifi", "Wi-Fi"),
        ("dns", "DNS"),
        ("brightness", "Light"),
        ("reboot", "Restart"),
        ("suspend", "Sleep"),
        ("screenshot area", "Copy an area"),
        ("screenshot save area", "Save an area"),
        ("power off", "Shut down"),
        ("laptop brightness 40", "Laptop 40%"),
        ("40 lg", "LG HDR 4K 40%"),
    ] {
        assert_eq!(first(typed), entry, "{typed}");
    }
}

#[test]
fn a_persons_own_words_find_an_entry() {
    let tags = [("Google Chrome".to_string(), "browser web".to_string())].into();
    let mut menu = tagged(Menu::Main, tags);
    menu.type_text("web");
    assert_eq!(shown(&menu)[0], "Google Chrome");
}

#[test]
fn a_screen_is_picked_and_then_its_level_is_typed() {
    let mut menu = browser(Menu::Main);
    menu.type_text("light");
    menu.enter();
    assert_eq!(shown(&menu), ["LG HDR 4K", "Laptop"]);
    menu.turn(1);
    assert_eq!(menu.enter(), Step::Stay);
    assert_eq!(menu.path(), "~/light/Laptop");
    assert_eq!(shown(&menu)[0], "100%", "or one of these");
    menu.type_text("65");
    assert_eq!(menu.preview(), Some(("65%".into(), "Laptop".into())));
    assert!(shown(&menu).is_empty());
    assert_eq!(menu.enter(), Step::Run(Action::Light("eDP-1".into(), 65)));
    for wrong in ["0", "101", "dim"] {
        menu.clear();
        menu.type_text(wrong);
        assert_eq!(menu.preview().unwrap().0, "", "{wrong}");
        assert_eq!(menu.enter(), Step::Stay, "{wrong}");
    }
    menu.back();
    assert_eq!(menu.path(), "~/light");
}

#[test]
fn a_new_network_asks_for_its_password_and_hides_it() {
    let mut menu = browser(Menu::Network);
    assert_eq!(chosen(&menu), "Wi-Fi");
    menu.enter();
    assert_eq!(
        shown(&menu),
        ["Slow net", "Station", "Cafe", "Turn Wi-Fi off"]
    );
    assert_eq!(menu.enter(), Step::Stay, "already on it");
    menu.type_text("cafe");
    assert_eq!(menu.enter(), Step::Stay);
    assert_eq!(menu.path(), "~/network/wifi/Cafe");
    menu.type_text("two word");
    assert_eq!(menu.written(), "••••••••");
    menu.bare();
    assert_eq!(menu.written(), "two word");
    let join = Action::Join("Cafe".into(), Some("two word".into()));
    assert_eq!(menu.enter(), Step::Run(join));
    menu.backspace();
    assert_eq!(menu.enter(), Step::Stay, "too short to be one");
    menu.back();
    menu.clear();
    menu.type_text("station");
    let open = Action::Join("Station".into(), None);
    assert_eq!(menu.enter(), Step::Run(open));
}

#[test]
fn networks_found_later_leave_the_choice_where_it_is() {
    let found = |names: &[(&str, u8)]| Network {
        radio: Some(true),
        nearby: tidy(
            names
                .iter()
                .map(|(name, strength)| wifi(name, *strength, Lock::Password, false))
                .collect(),
        ),
        ..Network::default()
    };
    let mut menu = browser(Menu::Main);
    assert!(!menu.wants_look());
    menu.type_text("wifi");
    menu.enter();
    assert!(menu.wants_look() && !menu.wants_look(), "asked for once");
    assert_eq!(menu.suggestion(), "looking for networks");
    menu.step(2);
    assert_eq!(chosen(&menu), "Cafe");
    menu.renew(found(&[("Cafe", 40), ("New", 80), ("Newer", 60)]));
    assert_eq!(
        shown(&menu),
        ["New", "Newer", "Cafe", "Turn Wi-Fi off"],
        "the strongest first"
    );
    assert_eq!(chosen(&menu), "Cafe");
    menu.looked();
    assert_eq!(menu.suggestion(), "type to search");
    menu.enter();
    menu.type_text("password");
    menu.renew(found(&[("New", 80)]));
    let join = Action::Join("Cafe".into(), Some("password".into()));
    assert_eq!(
        menu.enter(),
        Step::Run(join),
        "still the one it was typed for"
    );
}

#[test]
fn dns_is_picked_by_name_or_typed() {
    let mut menu = browser(Menu::Main);
    menu.type_text("dns cloud");
    assert_eq!(shown(&menu), ["DNS Cloudflare"]);
    let mut menu = browser(Menu::Dns);
    assert_eq!(shown(&menu), ["Automatic", "Cloudflare", "Google"]);
    menu.type_text("goo");
    assert_eq!(shown(&menu), ["Google"], "a name is a search");
    menu.clear();
    menu.type_text("9.9.9");
    assert_eq!(menu.preview().unwrap().0, "");
    assert_eq!(menu.enter(), Step::Stay);
    menu.type_text(".9, 2620:fe::fe");
    assert_eq!(
        menu.preview(),
        Some(("9.9.9.9, 2620:fe::fe".into(), "Slow net".into()))
    );
    let servers = ["9.9.9.9", "2620:fe::fe"].map(|one| one.parse().unwrap());
    assert_eq!(menu.enter(), Step::Run(Action::Dns(servers.into())));
}

#[test]
fn the_vpn_can_be_turned_off_from_the_moment_it_is_turned_on() {
    let network = |vpn| Network {
        vpn: Some(vpn),
        ..browser(Menu::Main).network().clone()
    };
    let mut menu = browser(Menu::Main);
    menu.renew(network(Vpn::Off));
    menu.type_text("vpn");
    assert_eq!(menu.enter(), Step::Run(Action::Vpn(true)));
    for (vpn, label, hint, on) in [
        (Vpn::TurningOn, "Turn the VPN off", "connecting", false),
        (Vpn::On, "Turn the VPN off", "on now", false),
        (Vpn::TurningOff, "Turn the VPN on", "turning off", true),
        (Vpn::Off, "Turn the VPN on", "off now", true),
    ] {
        // The menu is open all the while.
        menu.renew(network(vpn));
        let (_, first) = menu.view().next().expect("the VPN");
        assert_eq!((first.label.as_str(), first.hint.as_str()), (label, hint));
        assert_eq!(menu.enter(), Step::Run(Action::Vpn(on)));
    }
    menu.renew(network(Vpn::New));
    assert_eq!(shown(&menu)[0], "Set up the VPN");
}

#[test]
fn a_volume_is_typed_like_a_screens_level() {
    let device = |label: &str| Device {
        name: label.into(),
        label: label.into(),
        level: 30,
        muted: false,
        current: true,
    };
    let sounds = |first| {
        let state = State {
            speakers: vec![device("Headphones")],
            mics: vec![device("Laptop mic")],
            ..State::default()
        };
        Browser::new(first, state, Local::now(), HashMap::new())
    };
    let mut menu = sounds(Menu::Sound);
    menu.type_text("65");
    let shown = |value: &str, words: &str| Some((value.to_string(), words.to_string()));
    assert_eq!(menu.preview(), shown("65%", "Headphones"));
    assert_eq!(menu.enter(), Step::Run(Action::Volume(Kind::Speaker, 65)));
    menu.type_text("0");
    assert_eq!(menu.enter(), Step::Stay, "650%");
    menu.clear();
    menu.type_text("mic 0%");
    assert_eq!(menu.preview(), shown("0%", "Laptop mic"));
    assert_eq!(menu.enter(), Step::Run(Action::Volume(Kind::Mic, 0)));
    menu.clear();
    menu.type_text("mic");
    assert_eq!(menu.preview(), None, "a search");
    assert_eq!(chosen(&menu), "Laptop mic", "by its hint");
    // From the first page too, with the word before it.
    let mut menu = sounds(Menu::Main);
    menu.type_text("volume 37");
    assert_eq!(menu.preview(), shown("37%", "Headphones"));
    assert_eq!(menu.enter(), Step::Run(Action::Volume(Kind::Speaker, 37)));
    menu.clear();
    menu.type_text("mic 60");
    assert_eq!(menu.enter(), Step::Run(Action::Volume(Kind::Mic, 60)));
    menu.clear();
    menu.type_text("volume");
    assert_eq!(chosen(&menu), "Sound", "the page of its own");
    let mut menu = browser(Menu::Main);
    menu.type_text("light 70");
    let light = Action::Light("HDMI-A-1".into(), 70);
    assert_eq!(menu.enter(), Step::Run(light), "the screen in use");
    menu.clear();
    menu.type_text("75");
    assert_eq!(menu.preview(), None, "a search");
}
