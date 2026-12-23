use std::collections::HashMap;

use chrono::Local;
use desktop_manager::browse::{Browser, Step};
use desktop_manager::menu::{Action, Menu};
use desktop_manager::state::State;
use desktop_manager::tray::{items, name, note, App, Item, WHOLE};
use desktop_manager::watcher::{address, is_app};
use zbus::zvariant::{OwnedValue, StructureBuilder, Value};

type Properties = HashMap<String, OwnedValue>;

fn properties(pairs: &[(&str, Value)]) -> Properties {
    let owned = |(name, value): &(&str, Value)| {
        let value = value.try_clone().expect("a plain value");
        (name.to_string(), value.try_into().expect("a plain value"))
    };
    pairs.iter().map(owned).collect()
}

fn line(id: i32, pairs: &[(&str, Value)]) -> OwnedValue {
    let part = StructureBuilder::new()
        .add_field(id)
        .add_field(properties(pairs))
        .add_field(Vec::<OwnedValue>::new())
        .build()
        .expect("a layout");
    Value::from(part).try_into().expect("a plain value")
}

#[test]
fn an_apps_menu_is_read_without_its_lines_and_what_it_hides() {
    let label = |text| ("label", Value::from(text));
    let layout = (
        WHOLE,
        Properties::new(),
        vec![
            line(1, &[label("Show __init__ in _Files")]),
            line(2, &[("type", "separator".into())]),
            line(
                3,
                &[
                    label("_Launch on Login"),
                    ("toggle-type", "checkmark".into()),
                    ("toggle-state", 1i32.into()),
                ],
            ),
            line(4, &[label("Hidden"), ("visible", false.into())]),
            line(
                5,
                &[
                    label("Troubleshooting"),
                    ("children-display", "submenu".into()),
                ],
            ),
            line(6, &[label("Update"), ("enabled", false.into())]),
        ],
    );
    let item = |id, label: &str| Item {
        id,
        label: label.into(),
        ready: true,
        opens: false,
        on: None,
    };
    let expected = [
        item(1, "Show _init_ in Files"),
        Item {
            on: Some(true),
            ..item(3, "Launch on Login")
        },
        Item {
            opens: true,
            ..item(5, "Troubleshooting")
        },
        Item {
            ready: false,
            ..item(6, "Update")
        },
    ];
    assert_eq!(items(layout), expected);
}

#[test]
fn an_app_has_a_name_a_person_knows() {
    assert_eq!(name("Spotifast", "spotifast"), "Spotifast");
    assert_eq!(name("", "Slack_status_icon_1"), "Slack");
    assert_eq!(name(" ", "nm-applet"), "Nm applet");
}

#[test]
fn a_tooltip_says_only_what_the_name_does_not() {
    assert_eq!(note("Spotifast", "Spotifast", ""), "");
    assert_eq!(
        note("Slack", "", "You have 3 notifications"),
        "You have 3 notifications"
    );
    assert_eq!(note("Net", "net", "<b>Figr</b>\n 80%"), "Figr 80%");
}

#[test]
fn an_app_is_known_by_its_name_on_the_bus_or_by_its_path() {
    assert_eq!(address(":1.5", ":1.5"), ":1.5/StatusNotifierItem");
    assert_eq!(
        address("/org/ayatana/NotificationItem/x", ":1.5"),
        ":1.5/org/ayatana/NotificationItem/x"
    );
    assert!(is_app("org.kde.StatusNotifierItem-6379-1"));
    assert!(is_app("org.freedesktop.StatusNotifierItem-7668-1"));
    assert!(!is_app("org.kde.StatusNotifierWatcher"));
}

fn slack() -> App {
    App {
        service: ":1.5".into(),
        path: "/StatusNotifierItem".into(),
        name: "Slack".into(),
        note: "You have 3 notifications".into(),
        menu: Some("/menu".into()),
        only_menu: false,
    }
}

fn browser(first: Menu) -> Browser {
    let bare = App {
        name: "Bare".into(),
        menu: None,
        ..slack()
    };
    let state = State {
        tray: vec![bare, slack()],
        ..State::default()
    };
    Browser::new(first, state, Local::now(), HashMap::new())
}

fn shown(menu: &Browser) -> Vec<(&str, &str)> {
    let row = |(_, row)| -> (&str, &str) {
        let row: &desktop_manager::menu::Row = row;
        (&row.label, &row.hint)
    };
    menu.view().map(row).collect()
}

fn item(id: i32, label: &str, opens: bool) -> Item {
    Item {
        id,
        label: label.into(),
        ready: true,
        opens,
        on: None,
    }
}

#[test]
fn the_menu_goes_through_an_apps_own_levels() {
    let mut menu = browser(Menu::Main);
    let row = ("Tray", "Bare, Slack");
    assert!(shown(&menu).contains(&row));
    menu.type_text("slack");
    assert_eq!(
        shown(&menu)[0],
        ("Slack", "You have 3 notifications, tray"),
        "found from the first page"
    );
    menu.clear();
    menu.type_text("tray");
    menu.enter();
    assert_eq!(menu.path(), "~/tray");
    assert_eq!(menu.enter(), Step::Run(Action::Click(menu_bare())));

    menu.step(1);
    menu.enter();
    assert_eq!(menu.path(), "~/tray/Slack");
    assert_eq!(menu.wants_items(), Some((&slack(), WHOLE)));
    menu.fill(Some(vec![item(7, "Troubleshooting", true)]));
    assert_eq!(menu.wants_items(), None, "asked for once");
    menu.enter();
    assert_eq!(menu.path(), "~/tray/Slack/Troubleshooting");
    assert_eq!(menu.wants_items(), Some((&slack(), 7)));
    menu.fill(Some(vec![item(8, "Reset", false)]));
    assert_eq!(
        menu.enter(),
        Step::Run(Action::Choose(slack(), 8, "Reset".into()))
    );
    menu.back();
    assert_eq!(shown(&menu), [("Troubleshooting", "›")]);
    assert_eq!(menu.wants_items(), None, "going back asks nothing");
}

fn menu_bare() -> App {
    App {
        name: "Bare".into(),
        menu: None,
        ..slack()
    }
}

#[test]
fn an_app_that_does_not_answer_is_said_to() {
    let mut menu = browser(Menu::Of(1, WHOLE));
    menu.fill(None);
    assert!(shown(&menu).is_empty());
    assert_eq!(menu.suggestion(), "it does not answer");
}

#[test]
fn without_apps_in_the_tray_it_is_not_listed() {
    let menu = Browser::new(Menu::Main, State::default(), Local::now(), HashMap::new());
    assert!(!shown(&menu).iter().any(|(label, _)| *label == "Tray"));
}
