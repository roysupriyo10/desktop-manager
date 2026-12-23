use chrono::Local;
use desktop_manager::apps::App;
use desktop_manager::browse::{Browser, Step};
use desktop_manager::menu::{Action, Menu, Power};
use desktop_manager::screen::Screen;
use desktop_manager::state::State;

fn browser(first: Menu) -> Browser {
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
        network: "Slow net".into(),
        screens,
        ..State::default()
    };
    let mut browser = Browser::new(first, state, Local::now());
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
            "Network"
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
        ("wifi", "Network"),
        ("dns", "Network"),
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
    let mut menu = browser(Menu::Main).tagged(&tags);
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
