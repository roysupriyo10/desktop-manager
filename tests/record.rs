use std::collections::HashMap;
use std::path::Path;

use chrono::{Local, TimeDelta};
use desktop_manager::bar::{parts, Click, Extra};
use desktop_manager::browse::{Browser, Step};
use desktop_manager::clipboard::{address, kinds};
use desktop_manager::menu::{Action, Menu};
use desktop_manager::record::{command, length, picked, sounds, Sound, What};
use desktop_manager::screen::Screen;
use desktop_manager::state::State;

fn line(place: &[&str], sound: Sound) -> String {
    command(place, sound, "hevc", "/v/a.mp4").join(" ")
}

#[test]
fn the_recorder_is_told_what_to_record_and_what_to_hear() {
    assert_eq!(
        line(&["-w", "region", "-region", "10x20+0+0"], Sound::Both),
        "gpu-screen-recorder -w region -region 10x20+0+0 -f 60 -k hevc -q very_high \
         -a default_output|default_input -ac aac -o /v/a.mp4"
    );
    assert_eq!(
        line(&["-w", "eDP-1"], Sound::None),
        "gpu-screen-recorder -w eDP-1 -f 60 -k hevc -q very_high -o /v/a.mp4"
    );
    let end = "-ac 2 -c:a aac -b:a 160k -movflags +hybrid_fragmented /v/a.mp4";
    assert_eq!(
        line(&[], Sound::Mic),
        format!("ffmpeg -nostdin -v error -f pulse -i @DEFAULT_SOURCE@ {end}")
    );
    assert_eq!(
        line(&[], Sound::Both),
        format!(
            "ffmpeg -nostdin -v error -f pulse -i @DEFAULT_MONITOR@ -f pulse \
             -i @DEFAULT_SOURCE@ -filter_complex amix=inputs=2:normalize=0 {end}"
        )
    );
}

#[test]
fn the_sound_picked_last_comes_first_and_sound_alone_is_never_silent() {
    use Sound::{Both, Mic, None as Silent, Speakers};
    assert_eq!(sounds(What::Area, None), [Both, Speakers, Mic, Silent]);
    assert_eq!(
        sounds(What::Screen, Some(Silent)),
        [Silent, Both, Speakers, Mic]
    );
    assert_eq!(sounds(What::Sound, Some(Silent)), [Both, Speakers, Mic]);
    assert_eq!(sounds(What::Sound, Some(Mic)), [Mic, Both, Speakers]);
}

#[test]
fn a_length_is_as_short_as_it_can_be() {
    let since = Local::now();
    let after = |seconds| length(since, since + TimeDelta::seconds(seconds));
    assert_eq!(after(8), "8s");
    assert_eq!(after(72), "1m 12s");
    assert_eq!(after(3900), "1h 5m");
}

/// The pictures come before the recordings.
const CAPTURES: isize = 4;

fn browser(state: State) -> Browser {
    Browser::new(Menu::Main, state, Local::now(), HashMap::new())
}

#[test]
fn a_recording_starts_from_capture_and_the_sound_is_asked_for() {
    let state = State {
        heard: Some(Sound::Speakers),
        ..State::default()
    };
    let mut menu = browser(state);
    menu.type_text("capture");
    menu.enter();
    menu.step(CAPTURES);
    menu.enter();
    assert_eq!(menu.path(), "~/capture/record the screen");
    let chosen = Action::Record(What::Screen, Sound::Speakers, None);
    assert_eq!(menu.enter(), Step::Run(chosen));
}

#[test]
fn an_area_a_window_and_a_screen_can_be_picked() {
    let area = Some((What::Area, "800x600+10+20".to_string()));
    assert_eq!(picked("800x600+10+20 \n"), area, "drawn, or a window's");
    let screen = Some((What::Screen, "HDMI-A-1".to_string()));
    assert_eq!(picked("2560x1440+1440+0 HDMI-A-1\n"), screen);
    assert_eq!(picked(""), None);
}

#[test]
fn with_two_screens_either_can_be_recorded() {
    let screens = vec![
        (Screen::new("HDMI-A-1", "LG HDR 4K", 1.6), None),
        (Screen::new("eDP-1", "0x4171", 2.0), None),
    ];
    let state = State {
        screens,
        ..State::default()
    };
    let mut menu = browser(state);
    menu.type_text("record");
    let shown: Vec<_> = menu
        .view()
        .map(|(_, row)| (row.label.clone(), row.hint.clone()))
        .take(3)
        .collect();
    let line = |label: &str, hint: &str| (label.to_string(), hint.to_string());
    let expected = [
        line("Record the screen", "LG HDR 4K"),
        line("Record Laptop", "the other screen"),
        line("Record an area", ""),
    ];
    assert_eq!(shown, expected);
    menu.step(1);
    menu.enter();
    let chosen = Action::Record(What::Screen, Sound::Both, Some("eDP-1".into()));
    assert_eq!(menu.enter(), Step::Run(chosen));
}

#[test]
fn while_it_records_the_first_thing_everywhere_is_to_stop() {
    let since = Local::now() - TimeDelta::seconds(72);
    let state = || State {
        recording: Some(since),
        ..State::default()
    };
    assert_eq!(browser(state()).enter(), Step::Run(Action::EndRecording));
    let rows = Menu::Capture.rows(&state(), Local::now());
    assert_eq!(rows[0].label, "Stop recording");
    assert!(!rows.iter().any(|row| row.label.starts_with("Record")));

    let line = parts(&state(), &Extra::default(), since + TimeDelta::seconds(72));
    assert_eq!(line[0].full_text, " Recording: 1m 12s ");
    let click = format!(r#"{{"name":"{}","button":1}}"#, line[0].name);
    let click = Click::read(&click).expect("a click");
    assert_eq!(click.command(), Some(vec!["record"]));
}

#[test]
fn a_file_is_offered_as_itself_and_as_its_path() {
    let path = Path::new("/home/a b/ü%.mp4");
    assert_eq!(address(path), "file:///home/a%20b/%C3%BC%25.mp4");
    let [list, files, text] = kinds(path);
    assert_eq!(
        list,
        (
            "text/uri-list",
            "file:///home/a%20b/%C3%BC%25.mp4\r\n".into()
        )
    );
    assert_eq!(files.1, "copy\nfile:///home/a%20b/%C3%BC%25.mp4");
    assert_eq!(text.1, "/home/a b/ü%.mp4");
}
