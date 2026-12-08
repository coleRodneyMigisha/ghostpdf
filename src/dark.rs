//! Darkened pages: paper becomes the theme's dark paper and ink its text colour,
//! while coloured figures keep their hue.

use crate::theme::Rgb;

/// `pixels` are BGRA.
pub fn darken(pixels: &mut [u8], paper: Rgb, ink: Rgb) {
    // For each lightness, how far to move all three channels (in BGR order).
    let shift: Vec<[i16; 3]> = (0..=255i32)
        .map(|l| {
            std::array::from_fn(|i| {
                let (paper, ink) = (i32::from(paper[2 - i]), i32::from(ink[2 - i]));
                (ink + (paper - ink) * l / 255 - l) as i16
            })
        })
        .collect();
    for px in pixels.as_chunks_mut::<4>().0 {
        let luma = (u32::from(px[0]) * 29 + u32::from(px[1]) * 150 + u32::from(px[2]) * 77) >> 8;
        let by = shift[luma as usize];
        for i in 0..3 {
            px[i] = (i16::from(px[i]) + by[i]).clamp(0, 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_becomes_paper_black_becomes_ink_red_stays_red() {
        let mut px = [255, 255, 255, 255, 0, 0, 0, 255, 0, 0, 255, 255];
        darken(&mut px, [10, 20, 30], [200, 210, 220]);
        assert_eq!(&px[0..4], [30, 20, 10, 255]);
        assert_eq!(&px[4..8], [220, 210, 200, 255]);
        assert!(px[10] > px[9] && px[10] > px[8]);
    }
}
