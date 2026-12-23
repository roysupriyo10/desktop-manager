use chrono::Local;
use desktop_manager::apps::App;
use desktop_manager::browse::{Browser, Step};
use desktop_manager::menu::{Action, Menu, Power};
use desktop_manager::state::State;

fn browser(first: Menu) -> Browser {
    let app = |name: &str| App {
        id: format!("{name}.desktop"),
        name: name.into(),
        command: vec![name.into()],
        terminal: false,
        folder: None,
    };
    let apps = [
        "Google Chrome",
        "Slack",
        "Sleeping Dogs",
        "Qt V4L2 test Utility",
        "Translate",
    ];
    let state = State {
        apps: apps.map(app).into(),
        network: "Slow net".into(),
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
    assert_eq!(shown(&menu)[..3], ["Apps", "Sound", "Stay awake"]);
    assert!(!shown(&menu).contains(&"Slack"));
    menu.type_text("sl");
    assert_eq!(
        shown(&menu),
        ["Slack", "Sleeping Dogs", "Sleep", "Translate", "Network"]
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
    assert_eq!((menu.path(), menu.typed()), ("~/system", ""));
    assert_eq!(menu.back(), Step::Stay);
    assert_eq!((menu.path(), menu.typed()), ("~", "syst"));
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
    assert_eq!(chosen(&menu), "Remind me");
    menu.step(isize::MIN);
    assert_eq!(chosen(&menu), "Apps");
    menu.turn(-1);
    assert_eq!(chosen(&menu), "System", "past the first comes the last");
    assert!(menu.point(0) && !menu.point(7));
    menu.set_room(6);
    menu.step(isize::MIN);
    menu.half_page(1);
    assert_eq!(chosen(&menu), "Remind me", "half of six rows down");
}

#[test]
fn a_reminder_is_shown_as_it_is_typed() {
    let mut menu = browser(Menu::Remind);
    assert_eq!(menu.preview(), None);
    menu.type_text("25m check build");
    assert_eq!(
        menu.preview(),
        Some(("check build".into(), "in 25 min".into()))
    );
    assert_eq!(
        menu.enter(),
        Step::Run(Action::Remind("25m check build".into()))
    );
    menu.clear();
    menu.type_text("check build");
    assert_eq!(menu.enter(), Step::Stay, "no time, no reminder");
}
