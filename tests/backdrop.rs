use desktop_manager::backdrop::Backdrop;
use image::{Rgb, RgbImage};

#[test]
fn it_is_small_soft_and_dark_and_fills_a_screen_of_any_shape() {
    let place = std::env::temp_dir().join(format!("dm-backdrop-{}.png", std::process::id()));
    // Black on the left and white on the right.
    let half = |x, _| Rgb([if x < 960 { 0 } else { 255 }; 3]);
    RgbImage::from_fn(1920, 1080, half).save(&place).unwrap();
    let backdrop = Backdrop::new(&place).unwrap();
    std::fs::remove_file(place).unwrap();
    assert_eq!((backdrop.width, backdrop.height), (480, 270));
    let at = |x: usize| backdrop.pixels[(135 * 480 + x) * 4];
    assert_eq!(at(10), 0);
    assert!((100..140).contains(&at(470)), "darker: {}", at(470));
    assert!(at(240) > 20 && at(240) < 100, "no sharp edge: {}", at(240));
    assert_eq!(backdrop.part((1920, 1080)), (0.0, 0.0, 480.0, 270.0));
    let (left, top, width, height) = backdrop.part((1440, 900));
    assert_eq!((top, height), (0.0, 270.0));
    assert!((left - 24.0).abs() < 0.01 && (width - 432.0).abs() < 0.01);
}
