use desktop_manager::pam::Password;

#[test]
fn a_password_takes_letters_of_any_kind_and_no_more_than_fit() {
    let mut password = Password::new();
    password.push("pä ss\n\t");
    assert_eq!(password.letters(), 5);
    password.pop();
    assert_eq!(password.letters(), 4);
    password.push(&"x".repeat(2000));
    assert!(password.letters() < 512);
    let all = password.letters();
    password.push("x");
    assert_eq!(password.letters(), all);
}
