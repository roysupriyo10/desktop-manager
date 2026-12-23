use std::thread;
use std::time::Duration;

use desktop_manager::run::Turn;

#[test]
fn a_turn_is_one_at_a_time_and_says_what_it_is_for() {
    let folder = std::env::temp_dir().join(format!("dm-turn-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::env::set_var("XDG_RUNTIME_DIR", &folder);
    assert_eq!(Turn::taken("test"), None);
    let first = Turn::take("test", "connecting").unwrap().expect("free");
    assert_eq!(Turn::taken("test").as_deref(), Some("connecting"));
    assert!(Turn::take("test", "again").unwrap().is_none());
    let next = thread::spawn(|| Turn::wait("test", "off").unwrap());
    thread::sleep(Duration::from_millis(50));
    assert!(!next.is_finished(), "it waits for the first");
    drop(first);
    let next = next.join().unwrap();
    assert_eq!(Turn::taken("test").as_deref(), Some("off"));
    drop(next);
    assert_eq!(Turn::taken("test"), None);
    std::fs::remove_dir_all(folder).unwrap();
}
