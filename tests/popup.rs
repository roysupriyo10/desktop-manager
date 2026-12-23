use desktop_manager::popup::line;

#[test]
fn the_name_is_on_the_left_and_the_level_on_the_right() {
    assert_eq!(
        line("Vol", "Headphones", Some(40), 24),
        "Vol: Headphones      40%"
    );
    assert_eq!(
        line("Light", "LG HDR 4K", Some(100), 24),
        "Light: LG HDR 4K    100%"
    );
    assert_eq!(line("Mic", "Laptop", None, 24), "Mic: Laptop        Muted");
}

#[test]
fn a_long_name_is_cut_and_the_level_stays() {
    let text = line("Vol", "A very long name for a speaker", Some(5), 24);
    assert_eq!(text.chars().count(), 24);
    assert!(text.ends_with("… 5%") || text.ends_with("…  5%"), "{text}");
}
