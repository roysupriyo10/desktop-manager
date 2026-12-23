use desktop_manager::backlight::{percent, raw};
use desktop_manager::level::Change;

#[test]
fn a_press_moves_by_the_step_and_stays_within_bounds() {
    assert_eq!(Change::Up(None).apply(40, 5), 45);
    assert_eq!(Change::Up(None).apply(98, 5), 100);
    assert_eq!(Change::Down(Some(20)).apply(15, 5), 0);
    assert_eq!(Change::To(60).apply(15, 5), 60);
}

#[test]
fn changes_are_read_from_words() {
    assert_eq!("up".parse(), Ok(Change::Up(None)));
    assert_eq!("down=20".parse(), Ok(Change::Down(Some(20))));
    assert_eq!("60%".parse(), Ok(Change::To(60)));
    assert_eq!("mute".parse(), Ok(Change::Mute));
    for wrong in ["101", "-5", "louder", "up=x", "left=5"] {
        assert!(wrong.parse::<Change>().is_err(), "{wrong}");
    }
}

#[test]
fn every_step_of_the_panel_comes_back_as_it_was_set() {
    for level in (5..=100).step_by(5) {
        assert_eq!(percent(raw(level, 400), 400), level);
    }
    assert_eq!(raw(0, 400), 1, "the panel never goes black");
}
