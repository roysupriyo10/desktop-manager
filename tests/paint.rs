use desktop_manager::paint::{room, row_at, sheet};

#[test]
fn clicks_land_on_the_rows_that_are_drawn() {
    let (_, down) = sheet(1440, 900);
    let rows = room(down);
    assert!(rows >= 10, "all the sections fit on the laptop: {rows}");
    assert_eq!(row_at(10.0), None, "the prompt is no row");
    assert_eq!(row_at(91.0), Some(0));
    assert_eq!(row_at(90.0 + 54.0 * 3.5), Some(3));
}

#[test]
fn a_tiny_screen_still_has_a_sheet() {
    let (across, down) = sheet(50, 50);
    assert!(across >= 1 && down >= 1 && room(down) >= 1);
}
