use chrono::{Local, TimeDelta};
use desktop_manager::apps::App;
use desktop_manager::audio::Device;
use desktop_manager::menu::{Action, Menu, Power, Row};
use desktop_manager::reminders::Reminder;
use desktop_manager::state::{Notice, State};

fn device(label: &str, current: bool) -> Device {
    Device {
        name: format!("node.{label}"),
        label: label.into(),
        level: 40,
        muted: false,
        current,
    }
}

fn state() -> State {
    let app = |name: &str| App {
        id: format!("{name}.desktop"),
        name: name.into(),
        command: vec![name.to_lowercase()],
        terminal: false,
        folder: None,
        tags: String::new(),
    };
    State {
        apps: vec![app("Slack"), app("Figr")],
        speakers: vec![device("LG HDR 4K", false), device("Headphones", true)],
        mics: vec![device("Digital Microphone", true)],
        ..State::default()
    }
}

fn find<'a>(rows: &'a [Row], label: &str) -> &'a Row {
    rows.iter()
        .find(|row| row.label == label)
        .unwrap_or_else(|| panic!("no {label}"))
}

#[test]
fn the_first_page_is_the_sections_and_typing_reaches_everything() {
    let rows = Menu::Main.rows(&state(), Local::now());
    let sections = rows.iter().filter(|row| !row.deep).count();
    assert_eq!(rows[0].label, "Apps");
    assert_eq!(rows[sections - 1].label, "System");
    assert_eq!(find(&rows, "Sound").hint, "Headphones 40%");
    assert_eq!(find(&rows, "Stay awake").hint, "off");
    assert!(matches!(find(&rows, "Slack").action, Action::App(_)));
    assert_eq!(find(&rows, "Sleep").action, Action::Power(Power::Sleep));
    assert!(matches!(
        find(&rows, "Save an area").action,
        Action::Capture("area-file")
    ));
}

#[test]
fn a_menu_opens_with_nothing_known() {
    let empty = State::default();
    for menu in [
        Menu::Main,
        Menu::Awake,
        Menu::Remind,
        Menu::Capture,
        Menu::System,
    ] {
        assert!(!menu.rows(&empty, Local::now()).is_empty(), "{menu:?}");
    }
}

#[test]
fn sound_lists_speakers_then_mics_and_ticks_those_in_use() {
    let rows = Menu::Sound.rows(&state(), Local::now());
    let shown: Vec<_> = rows
        .iter()
        .map(|row| (row.label.as_str(), row.hint.as_str(), row.tick))
        .collect();
    let expected = [
        ("LG HDR 4K", "speaker, 40%", false),
        ("Headphones", "speaker, 40%", true),
        ("Digital Microphone", "mic, 40%", true),
    ];
    assert_eq!(shown[..3], expected);
}

#[test]
fn what_closes_work_is_asked_about_and_the_safe_answer_comes_first() {
    for menu in [Menu::Main, Menu::System] {
        let rows = menu.rows(&state(), Local::now());
        for power in [Power::LogOut, Power::Restart, Power::ShutDown] {
            assert!(
                !rows.iter().any(|row| row.action == Action::Power(power)),
                "{power:?}"
            );
            assert!(rows
                .iter()
                .any(|row| row.action == Action::Open(Menu::Confirm(power))));
        }
    }
    let asked = Menu::Confirm(Power::Restart).rows(&state(), Local::now());
    assert_eq!(asked[0].action, Action::Open(Menu::System));
    assert_eq!(asked[1].action, Action::Power(Power::Restart));
}

#[test]
fn waiting_reminders_and_an_active_hold_can_be_ended() {
    let now = Local::now();
    let mut state = state();
    state.awake = Some("until 4:05 PM".into());
    state.reminders = vec![Reminder {
        unit: "dm-reminder-1.timer".into(),
        text: "check build".into(),
        due: now + TimeDelta::minutes(25),
    }];
    let rows = Menu::Remind.rows(&state, now);
    assert_eq!(rows[0].hint, "in 25 min, Enter cancels");
    assert_eq!(rows[0].action, Action::Cancel("dm-reminder-1.timer".into()));
    assert_eq!(Menu::Awake.rows(&state, now)[0].action, Action::Sleepy);
    assert_eq!(
        find(&Menu::Main.rows(&state, now), "Remind me").hint,
        "1 waiting"
    );
}

#[test]
fn notifications_show_their_app_and_words() {
    let mut state = state();
    state.notices = vec![Notice {
        id: 7,
        waiting: false,
        app_name: "Slack".into(),
        summary: "New message".into(),
        body: "".into(),
    }];
    let rows = Menu::Notifications.rows(&state, Local::now());
    assert_eq!(
        (rows[0].label.as_str(), rows[0].hint.as_str()),
        ("Slack", "New message")
    );
    assert_eq!(
        rows[0].action,
        Action::Nothing,
        "gone: there is nothing to click"
    );
    let wants = Notice {
        id: 9,
        waiting: true,
        app_name: "dm-attention".into(),
        summary: "Slack wants attention".into(),
        body: "general".into(),
    };
    state.notices = vec![wants];
    let rows = Menu::Notifications.rows(&state, Local::now());
    assert_eq!(rows[0].label, "Slack");
    assert_eq!(rows[0].hint, "waiting, wants attention: general");
    assert_eq!(rows[0].action, Action::Notice(9));
}

#[test]
fn locking_is_on_the_first_page_and_listed_once() {
    let rows = Menu::Main.rows(&state(), Local::now());
    let locks: Vec<_> = rows
        .iter()
        .filter(|row| row.action == Action::Power(Power::Lock))
        .collect();
    assert_eq!(locks.len(), 1);
    assert!(!locks[0].deep);
}

#[test]
fn what_a_section_opens_is_not_listed_twice() {
    let mut state = state();
    state.apps.push(App {
        name: "Displays".into(),
        command: vec!["wdisplays".into()],
        ..state.apps[0].clone()
    });
    let rows = Menu::Main.rows(&state, Local::now());
    assert!(!rows.iter().any(|row| row.label == "Displays"));
    assert_eq!(
        find(&rows, "Display").action,
        Action::Start(vec!["wdisplays".into()])
    );
}
