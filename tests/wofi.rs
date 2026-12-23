use desktop_manager::wofi::{markup, Line};

#[test]
fn hints_line_up_and_text_cannot_become_markup() {
    let text = markup(&Line {
        label: "R&D <b>",
        hint: "a & b",
    });
    assert!(text.starts_with("R&amp;D &lt;b&gt;"));
    assert!(text.contains("a &amp; b"));
    let start = |label| markup(&Line { label, hint: "x" }).find("<span").unwrap();
    assert_eq!(start("Sound"), start("Notifications"));
    assert_eq!(
        start("Sound"),
        start("A name that is far too long for its column").wrapping_sub(2)
    );
}
