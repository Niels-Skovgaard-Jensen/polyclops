//! Makes GIF files play as slides need: forever, at their own speed.

/// The extension that sets how often a GIF plays; a count of 0 is forever.
const LOOP_FOREVER: &[u8] = b"\x21\xFF\x0BNETSCAPE2.0\x03\x01\x00\x00\x00";

/// The shortest frame delay, in hundredths of a second. Browsers slow frames
/// with a shorter one down to a tenth of a second.
const MIN_DELAY: u16 = 2;

/// Changes a GIF so that it loops forever and its fast frames stay fast. The
/// pictures are not touched. Data that is not a well-formed GIF is returned
/// as it is.
pub fn for_slides(gif: &[u8]) -> Vec<u8> {
    patch(gif).unwrap_or_else(|| gif.to_vec())
}

fn patch(gif: &[u8]) -> Option<Vec<u8>> {
    if !gif.starts_with(b"GIF8") {
        return None;
    }
    let mut out = gif.to_vec();
    // Header (6 bytes), screen descriptor (7), then the global color table.
    let blocks = 13 + color_table_len(*gif.get(10)?);
    let mut at = blocks;
    let mut has_loop = false;
    // A file cut short plays as far as it goes, so its end is no error.
    while let Some(&kind) = gif.get(at) {
        match kind {
            0x21 => {
                let label = *gif.get(at + 1)?;
                let body = at + 2;
                if label == 0xF9 {
                    let delay = gif.get(body + 2..body + 4)?;
                    let delay = u16::from_le_bytes([delay[0], delay[1]]).max(MIN_DELAY);
                    out.get_mut(body + 2..body + 4)?
                        .copy_from_slice(&delay.to_le_bytes());
                } else if label == 0xFF && gif.get(at..at + 16) == LOOP_FOREVER.get(..16) {
                    out.get_mut(at + 16..at + 18)?.fill(0);
                    has_loop = true;
                }
                at = skip_sub_blocks(gif, body);
            }
            0x2C => {
                // Image descriptor (10 bytes), color table, LZW code size (1).
                let table = color_table_len(*gif.get(at + 9)?);
                at = skip_sub_blocks(gif, at + 10 + table + 1);
            }
            _ => break,
        }
    }
    if !has_loop {
        out.splice(blocks..blocks, LOOP_FOREVER.iter().copied());
    }
    Some(out)
}

/// Whether a GIF has more than one picture.
pub fn moves(gif: &[u8]) -> bool {
    let start = gif.get(10).map(|flags| 13 + color_table_len(*flags));
    let mut at = start.unwrap_or(gif.len());
    let mut pictures = 0;
    while let Some(&kind) = gif.get(at) {
        at = match kind {
            0x21 => skip_sub_blocks(gif, at + 2),
            0x2C => {
                pictures += 1;
                let table = gif.get(at + 9).map_or(0, |flags| color_table_len(*flags));
                skip_sub_blocks(gif, at + 10 + table + 1)
            }
            _ => break,
        };
    }
    pictures > 1
}

/// Size in bytes of the color table that a packed flags byte announces.
const fn color_table_len(flags: u8) -> usize {
    if flags & 0x80 == 0 {
        0
    } else {
        3 << ((flags & 7) + 1)
    }
}

/// The position after a list of data blocks, which ends with an empty one.
fn skip_sub_blocks(gif: &[u8], mut at: usize) -> usize {
    while let Some(&len) = gif.get(at) {
        at += 1 + usize::from(len);
        if len == 0 {
            break;
        }
    }
    at
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use image::AnimationDecoder;
    use image::codecs::gif::{GifDecoder, GifEncoder, Repeat};
    use image::{Delay, Frame, RgbaImage};

    use super::*;

    fn gif(repeat: Option<Repeat>, delay_ms: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = GifEncoder::new(&mut bytes);
        if let Some(repeat) = repeat {
            encoder.set_repeat(repeat).expect("repeat");
        }
        for shade in [0, 200] {
            let picture = RgbaImage::from_pixel(4, 4, image::Rgba([shade, shade, 0, 255]));
            let delay = Delay::from_numer_denom_ms(delay_ms, 1);
            let frame = Frame::from_parts(picture, 0, 0, delay);
            encoder.encode_frame(frame).expect("frame");
        }
        drop(encoder);
        bytes
    }

    fn frames(gif: &[u8]) -> Vec<(u32, Vec<u8>)> {
        GifDecoder::new(std::io::Cursor::new(gif))
            .expect("decodes")
            .into_frames()
            .map(|frame| {
                let frame = frame.expect("frame");
                let delay = frame.delay().numer_denom_ms().0;
                (delay, frame.into_buffer().into_raw())
            })
            .collect()
    }

    /// Where the loop extension is, with its count.
    fn loops(gif: &[u8]) -> Vec<&[u8]> {
        gif.windows(19)
            .filter(|w| w.starts_with(&LOOP_FOREVER[..16]))
            .collect()
    }

    #[test]
    fn every_gif_loops_forever_with_the_same_pictures() {
        for repeat in [None, Some(Repeat::Finite(3)), Some(Repeat::Infinite)] {
            let old = gif(repeat, 50);
            let new = for_slides(&old);
            assert_eq!(loops(&new), [LOOP_FOREVER]);
            assert_eq!(frames(&new), frames(&old));
        }
    }

    #[test]
    fn a_gif_that_already_fits_is_unchanged() {
        let ball = std::fs::read("examples/ball.gif").expect("reads");
        assert_eq!(for_slides(&ball), ball);
    }

    #[test]
    fn fast_frames_get_the_shortest_delay() {
        let delays: Vec<_> = frames(&for_slides(&gif(None, 0)))
            .iter()
            .map(|f| f.0)
            .collect();
        assert_eq!(delays, [20, 20]);
    }

    #[test]
    fn bad_data_is_left_alone() {
        for bad in [&b""[..], b"GIF89a", b"not a gif at all"] {
            assert_eq!(for_slides(bad), bad);
        }
    }
}
