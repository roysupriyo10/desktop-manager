use desktop_manager::audio::{devices, Device, Kind};
use desktop_manager::level::Change;

const SINKS: &str = include_str!("fixtures/sinks.json");
const SOURCES: &str = include_str!("fixtures/sources.json");
const CARD: &str = "alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.HiFi__";

fn labels(devices: &[Device]) -> Vec<&str> {
    devices.iter().map(|device| device.label.as_str()).collect()
}

#[test]
fn speakers_are_named_as_people_name_them_and_empty_sockets_are_left_out() {
    let speakers = devices(SINKS, &format!("{CARD}Headphones__sink")).unwrap();
    assert_eq!(labels(&speakers), ["LG HDR 4K", "Headphones"]);
    let current: Vec<_> = speakers.iter().filter(|device| device.current).collect();
    assert_eq!(current.len(), 1);
    assert_eq!(
        (
            current[0].label.as_str(),
            current[0].level,
            current[0].muted
        ),
        ("Headphones", 40, false)
    );
}

#[test]
fn microphones_leave_out_what_speakers_play() {
    let mics = devices(SOURCES, "none").unwrap();
    assert_eq!(labels(&mics), ["Digital Microphone"]);
}

#[test]
fn the_device_in_use_is_listed_even_when_unplugged() {
    let speakers = devices(SINKS, &format!("{CARD}HDMI3__sink")).unwrap();
    assert!(speakers
        .iter()
        .any(|device| device.current && device.label == "HDMI 3"));
}

#[test]
fn a_new_volume_ends_the_silence_and_a_mic_stays_muted() {
    let device = |level, muted| Device {
        name: "one".into(),
        label: "One".into(),
        level,
        muted,
        current: true,
    };
    let after = |kind, change| {
        let after = device(100, true).after(kind, change, 5);
        (after.level, after.muted)
    };
    assert_eq!(after(Kind::Speaker, Change::Up(None)), (100, false));
    assert_eq!(after(Kind::Speaker, Change::Down(None)), (95, false));
    assert_eq!(after(Kind::Speaker, Change::To(40)), (40, false));
    assert_eq!(after(Kind::Speaker, Change::Mute), (100, false));
    assert_eq!(after(Kind::Mic, Change::Up(None)), (100, true));
    assert_eq!(after(Kind::Mic, Change::Mute), (100, false));
    let loud = device(40, false).after(Kind::Speaker, Change::Mute, 5);
    assert_eq!((loud.level, loud.muted), (40, true));
}
