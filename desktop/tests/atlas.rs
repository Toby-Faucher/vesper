//! The vendored gpui's texture atlas on Linux (`vendor/gpui/src/platform/blade/blade_atlas.rs`), with no window: the
//! real atlas on a real Vulkan driver, Mesa's software one in CI. A picture that goes away before its copy to the GPU
//! went out used to end the app: a watched share that changed size or ended just after a new picture came.
#![cfg(target_os = "linux")]

use gpui::{HeadlessAtlas, RenderImage};

/// Wider than an atlas page (1024), so it gets a texture of its own.
const BIG: (u32, u32) = (1280, 720);

fn atlas() -> HeadlessAtlas {
    HeadlessAtlas::new().expect("these tests need Vulkan: install mesa-vulkan-drivers")
}

/// A picture of one colour.
fn plain((w, h): (u32, u32), colour: [u8; 4]) -> RenderImage {
    let buf = image::RgbaImage::from_pixel(w, h, image::Rgba(colour));
    RenderImage::new(vec![image::Frame::new(buf)])
}

const RED: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [255, 0, 0, 255];

/// The GPU has exactly `image`'s pixels.
#[track_caller]
fn assert_drawn(atlas: &mut HeadlessAtlas, image: &RenderImage) {
    let got = atlas.pixels(image).unwrap();
    assert!(got == image.as_bytes(0).unwrap(), "other pixels on the GPU");
}

/// A share's picture is swapped in place, then the share ends before the next frame.
#[test]
fn a_picture_replaced_then_removed_before_the_frame() {
    let mut atlas = atlas();
    let (old, new) = (plain(BIG, RED), plain(BIG, BLUE));
    atlas.insert(&old).unwrap();
    atlas.present();
    assert!(atlas.replace(&old, &new));
    atlas.remove(&new);
    assert_eq!(atlas.waiting(), 0, "nothing to copy to");
    atlas.present();
}

/// A window's first picture is let go before the window's first frame (a share popped out).
#[test]
fn a_picture_inserted_then_removed_before_the_frame() {
    let mut atlas = atlas();
    let picture = plain(BIG, RED);
    atlas.insert(&picture).unwrap();
    atlas.remove(&picture);
    assert_eq!(atlas.waiting(), 0, "nothing to copy to");
    atlas.present();
}

/// A share changes size just after a swap: the new picture's texture takes the old one's place in the list, and the old
/// picture, larger than that texture, must not be copied into it.
#[test]
fn a_texture_in_a_reused_place_gets_only_its_own_picture() {
    let mut atlas = atlas();
    let (old, new) = (plain((1920, 1080), RED), plain((1920, 1080), BLUE));
    let place = atlas.insert(&old).unwrap();
    atlas.present();
    assert!(atlas.replace(&old, &new));
    atlas.remove(&new);
    let smaller = plain(BIG, GREEN);
    assert_eq!(
        atlas.insert(&smaller).unwrap(),
        place,
        "the place is reused"
    );
    assert_eq!(atlas.waiting(), 1, "its own picture and no other");
    atlas.present();
    assert_drawn(&mut atlas, &smaller);
}

/// Small pictures share a texture: one going away leaves the waiting copies of the others, and only those.
#[test]
fn the_other_pictures_of_a_texture_keep_their_copies() {
    let mut atlas = atlas();
    let small = (64, 64);
    let (kept, gone, late) = (plain(small, RED), plain(small, RED), plain(small, GREEN));
    let page = atlas.insert(&kept).unwrap();
    assert_eq!(atlas.insert(&gone).unwrap(), page, "one texture");
    atlas.present();
    let (kept2, gone2) = (plain(small, BLUE), plain(small, BLUE));
    assert!(atlas.replace(&kept, &kept2) && atlas.replace(&gone, &gone2));
    assert_eq!(atlas.insert(&late).unwrap(), page);
    atlas.remove(&gone2);
    assert_eq!(atlas.waiting(), 2, "the two still there");
    // The freed space goes to another picture.
    let next = plain(small, GREEN);
    assert_eq!(atlas.insert(&next).unwrap(), page);
    atlas.present();
    for picture in [&kept2, &late, &next] {
        assert_drawn(&mut atlas, picture);
    }
}

/// Two swaps before a frame: only the last one is copied. The GPU may do the copies of one frame in any order.
#[test]
fn the_last_of_two_swaps_wins() {
    let mut atlas = atlas();
    let (a, b, c) = (plain(BIG, RED), plain(BIG, GREEN), plain(BIG, BLUE));
    atlas.insert(&a).unwrap();
    assert!(atlas.replace(&a, &b) && atlas.replace(&b, &c));
    assert_eq!(atlas.waiting(), 1);
    atlas.present();
    assert_drawn(&mut atlas, &c);
}

/// Shares that start, change size, swap and stop in every order, with frames in between at random (a fixed seed): the
/// GPU always has the newest picture of each.
#[test]
fn pictures_come_and_go_in_any_order() {
    const SIZES: [(u32, u32); 5] = [(1920, 1080), BIG, (960, 540), (640, 360), (320, 180)];
    let mut atlas = atlas();
    let mut shares: [Option<RenderImage>; 4] = Default::default();
    let mut seed = 0x9e37_79b9_u32;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize % n
    };
    for step in 0..300u32 {
        let share = &mut shares[random(4)];
        let [r, g, b, _] = step.wrapping_mul(0x0101_4f1b).to_le_bytes();
        let colour = [r, g, b, 255];
        match (random(4), share.take()) {
            (0, Some(old)) => atlas.remove(&old),
            (1, Some(old)) => {
                atlas.remove(&old);
                let new = plain(SIZES[random(5)], colour);
                atlas.insert(&new).unwrap();
                *share = Some(new);
            }
            (_, Some(old)) => {
                let size = old.size(0);
                let new = plain((size.width.0 as u32, size.height.0 as u32), colour);
                assert!(atlas.replace(&old, &new));
                *share = Some(new);
            }
            (_, None) => {
                let new = plain(SIZES[random(5)], colour);
                atlas.insert(&new).unwrap();
                *share = Some(new);
            }
        }
        if random(3) == 0 {
            atlas.present();
            for picture in shares.iter().flatten() {
                assert_drawn(&mut atlas, picture);
            }
        }
    }
}
