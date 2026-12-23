use desktop_manager::apps::parse;

const SLACK: &str =
    "[Desktop Entry]\nName=Slack\nName[de]=Schlaff\nExec=env X=\"a b\" /usr/bin/slack -s %U\n\
Type=Application\nPath=/opt/slack\n\n[Desktop Action quit]\nName=Quit\nExec=slack --quit\n";

#[test]
fn an_app_keeps_its_own_name_and_command() {
    let app = parse("slack.desktop", SLACK, "sway").unwrap();
    assert_eq!(app.name, "Slack");
    assert_eq!(app.command, ["env", "X=a b", "/usr/bin/slack", "-s"]);
    assert_eq!(app.folder.as_deref(), Some("/opt/slack"));
    assert!(!app.terminal);
}

#[test]
fn what_is_hidden_or_for_another_desktop_is_left_out() {
    let app = |line: &str| {
        parse(
            "a",
            &format!("[Desktop Entry]\nName=A\nExec=a\n{line}\n"),
            "sway",
        )
    };
    assert!(app("").is_some());
    assert!(app("OnlyShowIn=GNOME;Sway;").is_some());
    for hidden in [
        "NoDisplay=true",
        "Hidden=true",
        "OnlyShowIn=GNOME;",
        "NotShowIn=sway",
        "Type=Link",
    ] {
        assert!(app(hidden).is_none(), "{hidden}");
    }
}
