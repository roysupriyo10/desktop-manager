use chrono::{Local, TimeDelta, TimeZone};
use desktop_manager::awake::until;
use desktop_manager::reminders::{parse, wait};

fn now() -> chrono::DateTime<Local> {
    Local.with_ymd_and_hms(2026, 12, 23, 15, 5, 30).unwrap()
}

#[test]
fn a_time_from_now_and_its_words() {
    let (due, words) = parse("25m check build", now()).unwrap();
    assert_eq!(
        (due - now(), words.as_str()),
        (TimeDelta::minutes(25), "check build")
    );
    let (due, words) = parse("  in 1h30m  ", now()).unwrap();
    assert_eq!(
        (due - now(), words.as_str()),
        (TimeDelta::minutes(90), "Reminder")
    );
}

#[test]
fn a_clock_time_is_today_or_else_tomorrow() {
    let (due, words) = parse("15:30 call home", now()).unwrap();
    assert_eq!(
        due,
        Local.with_ymd_and_hms(2026, 12, 23, 15, 30, 0).unwrap()
    );
    assert_eq!(words, "call home");
    let (due, _) = parse("9:00 stand-up", now()).unwrap();
    assert_eq!(due, Local.with_ymd_and_hms(2026, 12, 24, 9, 0, 0).unwrap());
}

#[test]
fn words_without_a_time_are_refused() {
    for text in [
        "",
        "check build",
        "25 check build",
        "m",
        "0m x",
        "25:99 x",
        "99999999999999999999m x",
    ] {
        assert!(parse(text, now()).is_err(), "{text}");
    }
}

#[test]
fn waits_and_holds_are_told_in_words() {
    let after = |seconds| wait(now() + TimeDelta::seconds(seconds), now());
    assert_eq!(after(24 * 60 + 1), "in 25 min");
    assert_eq!(after(3600), "in 1 h");
    assert_eq!(after(3900), "in 1 h 5 min");
    assert_eq!(after(-5), "in 0 min");
    assert_eq!(until(Some(60), now()), "until 4:05 PM");
    assert_eq!(until(None, now()), "until turned off");
}
