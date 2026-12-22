//! The picture of the screen on its way to a page: only what changed since the last one it got.

use jpeg_encoder::{ColorType, Encoder, EncodingError};
use osd_capture::{Pixels, Region};
use std::ops::Range;

/// How much of a picture the compression keeps, of 100: small letters stay easy to read.
const QUALITY: u8 = 72;
/// Pictures are compared in squares with this side, the ones JPEG compresses as a whole.
const BLOCK: usize = 16;
/// Bytes of a pixel.
const PIXEL: usize = 4;

/// What a page shows of the screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// The number of the display.
    pub display: u32,
    /// The part of its picture that is shown; all of it when there is none.
    pub region: Option<Region>,
    /// How many pixels wide the page wants it.
    pub width: u32,
}

/// A rectangle in a picture, in its pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Part {
    columns: Range<usize>,
    rows: Range<usize>,
}

impl Part {
    fn whole(picture: &Pixels) -> Self {
        Self { columns: 0..picture.layout.width, rows: 0..picture.layout.height }
    }
}

/// What a page that shows `before` needs to show `now`: for each part that changed its left and
/// top edge (two bytes each), the length of its JPEG (four bytes), and the JPEG. Empty when
/// nothing changed.
///
/// # Errors
/// Returns an error when the picture is too large for a JPEG or has no pixels.
pub(crate) fn pieces(before: Option<&Pixels>, now: &Pixels) -> Result<Vec<u8>, EncodingError> {
    let parts = match before {
        Some(before) if before.layout == now.layout => changed_parts(before, now),
        _ => vec![Part::whole(now)],
    };
    let mut pieces = Vec::new();
    for part in parts {
        let jpeg = encode(now, &part)?;
        for edge in [part.columns.start, part.rows.start] {
            pieces.extend(u16::try_from(edge).unwrap_or(u16::MAX).to_be_bytes());
        }
        pieces.extend(u32::try_from(jpeg.len()).unwrap_or(u32::MAX).to_be_bytes());
        pieces.extend(jpeg);
    }
    Ok(pieces)
}

fn encode(picture: &Pixels, part: &Part) -> Result<Vec<u8>, EncodingError> {
    let columns = part.columns.start * PIXEL..part.columns.end * PIXEL;
    let samples: Vec<u8> =
        part.rows.clone().flat_map(|y| &row(picture, y)[columns.clone()]).copied().collect();
    let side = |range: &Range<usize>| u16::try_from(range.len()).unwrap_or(u16::MAX);
    let mut jpeg = Vec::new();
    Encoder::new(&mut jpeg, QUALITY).encode(
        &samples,
        side(&part.columns),
        side(&part.rows),
        ColorType::Bgra,
    )?;
    Ok(jpeg)
}

/// The pixels of one row, without what may follow them in the row's bytes.
fn row(picture: &Pixels, y: usize) -> &[u8] {
    let start = y * picture.layout.bytes_per_row;
    &picture.data[start..start + picture.layout.width * PIXEL]
}

/// Where `now` differs from `before`: one part for every band of rows with something new in it,
/// so two small changes far apart do not become a large one.
fn changed_parts(before: &Pixels, now: &Pixels) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    for top in (0..now.layout.height).step_by(BLOCK) {
        let rows = top..(top + BLOCK).min(now.layout.height);
        let Some(columns) = changed_columns(before, now, rows.clone()) else {
            continue;
        };
        match parts.last_mut() {
            Some(above) if above.rows.end == rows.start => {
                above.rows.end = rows.end;
                above.columns.start = above.columns.start.min(columns.start);
                above.columns.end = above.columns.end.max(columns.end);
            }
            _ => parts.push(Part { columns, rows }),
        }
    }
    parts
}

/// The columns from the first to the last difference in these rows, in whole squares.
fn changed_columns(before: &Pixels, now: &Pixels, rows: Range<usize>) -> Option<Range<usize>> {
    let changed = rows.filter_map(|y| {
        let (old, new) = (row(before, y), row(now, y));
        if old == new {
            return None;
        }
        let mut pixels = old.as_chunks::<PIXEL>().0.iter().zip(new.as_chunks::<PIXEL>().0);
        let first = pixels.clone().position(|(old, new)| old != new)?;
        let last = pixels.rposition(|(old, new)| old != new)?;
        Some((first, last))
    });
    let (first, last) = changed.reduce(|(first, last), other| (first.min(other.0), last.max(other.1)))?;
    Some(first / BLOCK * BLOCK..((last / BLOCK + 1) * BLOCK).min(now.layout.width))
}

#[cfg(test)]
mod tests {
    use super::*;
    use osd_capture::PixelLayout;

    /// A grey picture whose rows are longer than its pixels, as those of macOS can be.
    fn grey(width: usize, height: usize) -> Pixels {
        let bytes_per_row = width * PIXEL + 12;
        let layout = PixelLayout { width, height, bytes_per_row, bytes_per_pixel: PIXEL };
        Pixels { layout, data: vec![128; bytes_per_row * height] }
    }

    fn with_dot(mut picture: Pixels, x: usize, y: usize) -> Pixels {
        picture.data[y * picture.layout.bytes_per_row + x * PIXEL] = 255;
        picture
    }

    /// The place of every piece, and whether what follows is a JPEG.
    fn places(mut pieces: &[u8]) -> Vec<(u16, u16)> {
        let mut places = Vec::new();
        while !pieces.is_empty() {
            let (head, rest) = pieces.split_at(8);
            let length = u32::from_be_bytes(head[4..].try_into().expect("four bytes")) as usize;
            assert_eq!(rest[..2], [0xff, 0xd8], "a JPEG begins like this");
            places.push((u16::from_be_bytes([head[0], head[1]]), u16::from_be_bytes([head[2], head[3]])));
            pieces = &rest[length..];
        }
        places
    }

    #[test]
    fn the_first_picture_and_one_of_another_size_are_sent_whole() {
        let picture = grey(100, 50);
        assert_eq!(places(&pieces(None, &picture).expect("a picture")), [(0, 0)]);
        assert_eq!(places(&pieces(Some(&grey(90, 50)), &picture).expect("a picture")), [(0, 0)]);
    }

    #[test]
    fn a_picture_that_did_not_change_needs_nothing() {
        assert_eq!(pieces(Some(&grey(100, 50)), &grey(100, 50)).expect("a picture"), Vec::<u8>::new());
        let mut other_padding = grey(100, 50);
        other_padding.data[100 * PIXEL] = 1;
        assert_eq!(changed_parts(&grey(100, 50), &other_padding), [], "only pixels count");
    }

    #[test]
    fn only_the_squares_around_a_change_are_sent() {
        let now = with_dot(with_dot(grey(100, 50), 20, 3), 40, 9);
        assert_eq!(changed_parts(&grey(100, 50), &now), [Part { columns: 16..48, rows: 0..16 }]);
        let at_the_corner = with_dot(grey(100, 50), 99, 49);
        assert_eq!(changed_parts(&grey(100, 50), &at_the_corner), [Part { columns: 96..100, rows: 48..50 }]);
    }

    #[test]
    fn changes_far_apart_are_sent_on_their_own_and_close_ones_together() {
        let now = with_dot(with_dot(with_dot(grey(200, 100), 5, 5), 190, 20), 100, 90);
        let parts = changed_parts(&grey(200, 100), &now);
        assert_eq!(
            parts,
            [Part { columns: 0..192, rows: 0..32 }, Part { columns: 96..112, rows: 80..96 }],
            "{parts:?}"
        );
        assert_eq!(places(&pieces(Some(&grey(200, 100)), &now).expect("a picture")), [(0, 0), (96, 80)]);
    }
}
