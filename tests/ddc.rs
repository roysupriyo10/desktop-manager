use desktop_manager::ddc::{answer, message, Value, BRIGHTNESS};

#[test]
fn messages_match_the_standard() {
    // The DDC/CI standard's own examples: ask for brightness, and set it to 50.
    assert_eq!(message(&[0x01, 0x10]), [0x51, 0x82, 0x01, 0x10, 0xac]);
    assert_eq!(
        message(&[0x03, 0x10, 0x00, 0x32]),
        [0x51, 0x84, 0x03, 0x10, 0x00, 0x32, 0x9a]
    );
}

#[test]
fn an_answer_gives_the_value_and_its_maximum() {
    let good = [
        0x6e, 0x88, 0x02, 0x00, 0x10, 0x00, 0x00, 0x64, 0x00, 0x32, 0xf2, 0x00,
    ];
    assert_eq!(
        answer(BRIGHTNESS, &good).unwrap(),
        Value { now: 50, max: 100 }
    );
    let mut damaged = good;
    damaged[9] = 0x33;
    assert!(answer(BRIGHTNESS, &damaged).is_err());
    assert!(
        answer(0x62, &good).is_err(),
        "an answer about another setting"
    );
}
