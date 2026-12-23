use desktop_manager::attention::app_name;

#[test]
fn windows_are_named_as_people_name_their_apps() {
    for (id, name) in [
        ("slack", "Slack"),
        ("google-chrome", "Google chrome"),
        ("org.telegram.desktop", "Telegram"),
        ("dev.zed.Delta", "Delta"),
        ("", "A window"),
    ] {
        assert_eq!(app_name(id), name);
    }
}
