use std::path::Path;

use desktop_manager::preview::kinds;
use desktop_manager::thumbnail::{draw, fit, Kind};
use image::{DynamicImage, Rgba, RgbaImage};

#[test]
fn it_fits_the_corner_in_its_own_shape() {
    assert_eq!(fit((2560, 1440), (426, 240)), (426, 240));
    assert_eq!(fit((1440, 2560), (426, 240)), (135, 240));
    assert_eq!(fit((100, 60), (426, 240)), (100, 60), "never made larger");
    assert_eq!(
        fit((4000, 20), (426, 240)),
        (426, 48),
        "it can be pointed at"
    );
    assert_eq!(fit((0, 0), (426, 240)), (48, 48));
}

#[test]
fn a_file_is_known_by_its_ending() {
    assert_eq!(Kind::of(Path::new("/a/b.png")), Kind::Picture);
    assert_eq!(Kind::of(Path::new("/a/b.mp4")), Kind::Video);
    assert_eq!(Kind::of(Path::new("/a/b.m4a")), Kind::Sound);
}

#[test]
fn a_picture_is_dropped_as_itself_and_everything_as_a_file() {
    assert_eq!(
        kinds(Path::new("/a/b.png"))[..2],
        ["image/png", "text/uri-list"]
    );
    let video = kinds(Path::new("/a/b.mp4"));
    assert_eq!(video[0], "text/uri-list");
    assert!(video.contains(&"text/plain".to_string()));
}

#[test]
fn it_is_drawn_with_an_edge_and_a_video_with_its_sign() {
    let red = DynamicImage::from(RgbaImage::from_pixel(200, 100, Rgba([255, 0, 0, 255])));
    let dot = |drawn: &[u8], x: usize, y: usize| {
        let place = (y * 100 + x) * 4;
        drawn[place..place + 4].to_vec()
    };
    let picture = draw(&red, Kind::Picture, (100, 50), 2);
    assert_eq!(picture.len(), 100 * 50 * 4);
    assert_eq!(dot(&picture, 0, 0), [0x44, 0x44, 0x44, 255]);
    assert_eq!(dot(&picture, 50, 25), [0, 0, 255, 255], "blue, green, red");
    let video = draw(&red, Kind::Video, (100, 50), 2);
    assert_eq!(dot(&video, 50, 25), [255, 255, 255, 255]);
    assert_eq!(dot(&video, 10, 25), [0, 0, 255, 255]);
}
