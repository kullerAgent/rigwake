//! Desktop pixels to Windows' absolute scale: 0 to 65,535 across the primary monitor, which is
//! the captured one. Design: "In the helper: pixels to Windows' scale" in
//! docs/superpowers/specs/2026-12-11-rigwake-screen-stage2-design.md.
//! The rule rounds up: n = ceil(pixel * 65,536 / size), kept at or below 65,535. Windows turns n
//! back into a pixel by a rule it doesn't publish. If it cuts off or rounds to the nearest,
//! rounding up lands on exactly the pixel asked for, at every size up to 32,767. Pure.

/// The far end of Windows' absolute scale.
pub const SCALE_MOST: u16 = 65_535;

/// `pixel` on a side of `size` pixels, on Windows' scale. None when the pixel is not on the side,
/// so a place can never leave the monitor; a side of 0 pixels has none.
pub fn absolute(pixel: u32, size: u32) -> Option<u16> {
    if pixel >= size {
        return None;
    }
    let n = (u64::from(pixel) * 65_536 + u64::from(size) - 1) / u64::from(size);
    Some(u16::try_from(n).unwrap_or(SCALE_MOST))
}

/// A desktop place on a `w` by `h` monitor, on Windows' scale. None when it is not on the monitor.
pub fn absolute_place(x: u32, y: u32, w: u32, h: u32) -> Option<(u16, u16)> {
    Some((absolute(x, w)?, absolute(y, h)?))
}

/// The pixel Windows names from `n` if it cuts off: floor(n * size / 65,536). The model sink
/// turns the scale back into pixels this way.
pub fn pixel_cut(n: u16, size: u32) -> u32 {
    u32::try_from(u64::from(n) * u64::from(size) / 65_536).unwrap_or(u32::MAX)
}

/// The pixel Windows names from `n` if it rounds to the nearest: floor((2 n size + 65,536) / 131,072).
pub fn pixel_nearest(n: u16, size: u32) -> u32 {
    u32::try_from((2 * u64::from(n) * u64::from(size) + 65_536) / 131_072).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// The design's 13 widths and 9 heights.
    const WIDTHS: [u32; 13] = [640, 800, 1024, 1280, 1366, 1600, 1920, 2560, 3440, 3840, 5120, 6016, 7680];
    const HEIGHTS: [u32; 9] = [480, 600, 720, 768, 1080, 1440, 1600, 2160, 4320];

    /// The shared vectors, which the page's tests and wake/tools/screen-vectors.mjs read too.
    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../screen-vectors.json")).unwrap()
    }

    /// Every pixel of a side: both rules Windows might use give it back, n never goes down as the
    /// pixel goes up, and pixel 0 is 0. (n stays on the scale by its type, a u16.)
    fn every_pixel_comes_back(size: u32) {
        let mut before = 0u16;
        for pixel in 0..size {
            let n = absolute(pixel, size).unwrap_or_else(|| panic!("pixel {pixel} of {size} has no place"));
            assert_eq!(pixel_cut(n, size), pixel, "cut off: pixel {pixel} of {size}, n {n}");
            assert_eq!(pixel_nearest(n, size), pixel, "nearest: pixel {pixel} of {size}, n {n}");
            assert!(n >= before, "n went down at pixel {pixel} of {size}");
            before = n;
        }
        assert_eq!(absolute(0, size), Some(0));
        assert_eq!(absolute(size, size), None, "the pixel past the last of {size}");
    }

    #[test]
    fn every_pixel_of_the_13_widths_and_9_heights_comes_back() {
        for size in WIDTHS.into_iter().chain(HEIGHTS) {
            every_pixel_comes_back(size);
        }
    }

    #[test]
    fn every_pixel_of_small_and_odd_sizes_comes_back_up_to_32767() {
        for size in (1..=300).chain([1023, 1025, 4097, 9999, 16383, 16384, 16385, 30000, 32766, 32767]) {
            every_pixel_comes_back(size);
        }
    }

    #[test]
    fn the_shared_vectors_scale() {
        let vectors = vectors();
        let cases = vectors["inp"]["scale"].as_array().unwrap();
        assert!(cases.len() >= 20);
        for case in cases {
            let number = |name: &str| u32::try_from(case[name].as_u64().unwrap()).unwrap();
            let (pixel, size, n) = (number("pixel"), number("size"), number("n"));
            assert_eq!(absolute(pixel, size).map(u32::from), Some(n), "{case}");
        }
    }

    /// The page's `toDesktop` and `wirePlace` give each case's pixel, and a `fast` place its aim;
    /// here each pixel and aim goes on Windows' scale as the case says.
    #[test]
    fn the_shared_vectors_pixels_and_aims_on_the_scale() {
        let vectors = vectors();
        let entry = &vectors["inp"]["toDesktop"];
        let number = |value: &Value| u32::try_from(value.as_u64().unwrap()).unwrap();
        let on_scale = |case: &Value, size: &str, place: &str| {
            let (w, h) = (number(&case[size]["w"]), number(&case[size]["h"]));
            let (x, y) = (number(&case[place]["x"]), number(&case[place]["y"]));
            let n = (number(&case["n"]["x"]), number(&case["n"]["y"]));
            assert_eq!(absolute_place(x, y, w, h).map(|(a, b)| (u32::from(a), u32::from(b))), Some(n), "{case}");
        };
        let points = entry["points"].as_array().unwrap();
        let fast = entry["fast"].as_array().unwrap();
        assert!(points.len() >= 20 && fast.len() >= 8);
        for case in points {
            on_scale(case, "picture", "pixel");
        }
        for case in fast {
            on_scale(case, "desktop", "aim");
        }
    }

    #[test]
    fn worked_numbers() {
        // The middle of a side is half the scale; the last pixel of 1,920 is 65,502.
        assert_eq!(absolute(960, 1920), Some(32_768));
        assert_eq!(absolute(1919, 1920), Some(65_502));
        assert_eq!(absolute(1, 1920), Some(35));
        assert_eq!(absolute(0, 1), Some(0));
        assert_eq!(absolute_place(1919, 1079, 1920, 1080), Some((65_502, 65_476)));
    }

    #[test]
    fn a_place_off_the_monitor_has_no_place_on_the_scale() {
        assert_eq!(absolute(0, 0), None);
        assert_eq!(absolute(1920, 1920), None);
        assert_eq!(absolute(u32::MAX, 1920), None);
        assert_eq!(absolute_place(1920, 0, 1920, 1080), None);
        assert_eq!(absolute_place(0, 1080, 1920, 1080), None);
        assert_eq!(absolute_place(0, 0, 0, 0), None);
    }

    #[test]
    fn the_scale_is_never_passed_even_on_the_widest_side() {
        // Past 32,767 the rule isn't promised to come back, but n still never goes down.
        for size in [32_768, 65_535, 65_536, 65_537, 1 << 20, u32::MAX] {
            let last = absolute(size - 1, size).unwrap();
            assert!(absolute(size / 2, size).unwrap() <= last, "{size}");
        }
        // From 65,537 pixels the rule would give 65,536 for the last pixels: they are kept at the
        // scale's far end.
        assert_eq!(absolute(65_535, 65_536), Some(SCALE_MOST));
        for size in [65_537, 1 << 20, u32::MAX] {
            assert_eq!(absolute(size - 1, size), Some(SCALE_MOST), "{size}");
        }
    }

    /// The pixel Windows would name from `n` if 65,535 were the last pixel and it rounded to the
    /// nearest: round(n * (size - 1) / 65,535). One way to read Microsoft's page for MOUSEINPUT,
    /// and not one of the two rules the design takes.
    fn pixel_corner(n: u16, size: u32) -> u32 {
        u32::try_from((2 * u64::from(n) * u64::from(size - 1) + 65_535) / 131_070).unwrap()
    }

    /// Kept so a count of `aim_off` on the owner's PC can be read: if Windows maps this way, the
    /// rule misses by one pixel from about the middle of a side on, the last pixel first of all.
    #[test]
    fn under_a_rule_where_65535_is_the_last_pixel_the_last_pixels_land_one_short() {
        assert_eq!(pixel_corner(absolute(0, 1920).unwrap(), 1920), 0);
        assert_eq!(pixel_corner(absolute(1919, 1920).unwrap(), 1920), 1918);
        assert_eq!(pixel_corner(absolute(1079, 1080).unwrap(), 1080), 1078);
        let missed = |size: u32| (0..size).filter(|&pixel| pixel_corner(absolute(pixel, size).unwrap(), size) != pixel).count();
        assert_eq!((missed(1920), missed(1080)), (903, 522));
        let first = (0..1920u32).find(|&pixel| pixel_corner(absolute(pixel, 1920).unwrap(), 1920) != pixel);
        assert_eq!(first, Some(990));
    }
}
