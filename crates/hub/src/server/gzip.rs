//! Gzip for the stream, for the files of the page and for a long answer.

use axum::body::Bytes;
use axum::http::header::{ACCEPT_ENCODING, CONTENT_ENCODING, HeaderMap, HeaderName};
use flate2::Compression;
use flate2::write::GzEncoder;
use std::io::Write;
use std::mem;

/// What an answer with gzip says about itself. `Vary` is only for caches, and none may keep an answer.
pub const HEADER: [(HeaderName, &str); 1] = [(CONTENT_ENCODING, "gzip")];

/// Whether the caller says that it takes gzip. In doubt it gets the text itself, because everybody can read
/// that.
pub fn is_wanted(headers: &HeaderMap) -> bool {
    let all = headers.get_all(ACCEPT_ENCODING).iter();
    let texts = all.filter_map(|value| value.to_str().ok());
    let mut said = texts.flat_map(|text| text.split(',')).filter_map(|one| {
        let (name, weight) = one.split_once(';').unwrap_or((one, "q=1"));
        let is_gzip = name.trim().eq_ignore_ascii_case("gzip");
        is_gzip.then(|| is_yes(weight))
    });
    said.next() == Some(true) && said.all(|yes| yes)
}

fn is_yes(weight: &str) -> bool {
    let weight = weight.trim().to_ascii_lowercase();
    let weight = weight.strip_prefix("q=").and_then(|q| q.parse().ok());
    weight.is_some_and(|q: f32| q > 0.0 && q <= 1.0)
}

/// The encoder of one answer, with about 350 KB of memory.
pub struct Gzip(GzEncoder<Vec<u8>>);

impl Gzip {
    pub fn new() -> Self {
        // Higher levels need more time and save almost nothing here.
        Self(GzEncoder::new(Vec::new(), Compression::new(6)))
    }

    /// The bytes with which a reader has this whole text at once. They need the ones of all texts before, so
    /// none of them may get lost.
    pub fn add(&mut self, text: &str) -> Bytes {
        self.write(text);
        self.0.flush().expect(MEMORY);
        mem::take(self.0.get_mut()).into()
    }

    pub fn end(self) -> Bytes {
        self.0.finish().expect(MEMORY).into()
    }

    fn write(&mut self, text: &str) {
        self.0.write_all(text.as_bytes()).expect(MEMORY);
    }
}

const MEMORY: &str = "memory takes everything";

/// One text alone.
pub fn whole(text: &str) -> Bytes {
    let mut gzip = Gzip::new();
    gzip.write(text);
    gzip.end()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;
    use flate2::write::GzDecoder;

    #[test]
    fn only_who_asks_for_gzip_gets_it() {
        for (said, expected) in [
            (&["gzip"][..], true),
            (&["gzip, deflate, br, zstd"], true),
            (&["br;q=1.0, gzip;q=0.8, *;q=0.1"], true),
            (&["GZip"], true),
            (&[" deflate ,\tgzip ; Q=0.001 "], true),
            (&["br", "gzip"], true),
            (&["gzip;q=1.000, *;q=0"], true),
            (&[], false),
            (&[""], false),
            (&["identity"], false),
            (&["br, deflate"], false),
            (&["gzip;q=0"], false),
            (&["gzip; q=0.000"], false),
            (&["*;q=0"], false),
            // It would be allowed, but nobody has to send something else than the text itself.
            (&["*"], false),
            // Whoever says both does not know it.
            (&["gzip", "gzip;q=0"], false),
            (&["gzip;q=0, gzip"], false),
            (&["gzip;q=2"], false),
            (&["gzip;q=-1"], false),
            (&["gzip;q=NaN"], false),
            (&["gzip;q="], false),
            (&["gzip;"], false),
            (&["gzip;level=9"], false),
            (&["gzip;q=1;q=0"], false),
            (&["x-gzip, gzipped, g zip, \"gzip\""], false),
            (&[";,=,;;q"], false),
            (&["gzip\u{e9}, gzip"], false),
        ] {
            let mut headers = HeaderMap::new();
            for one in said {
                let one = HeaderValue::from_bytes(one.as_bytes());
                headers.append(ACCEPT_ENCODING, one.unwrap());
            }
            assert_eq!(is_wanted(&headers), expected, "{said:?}");
        }
    }

    /// What a reader has after this piece and all the ones before.
    fn read(reader: &mut GzDecoder<Vec<u8>>, piece: &[u8]) -> String {
        reader.write_all(piece).unwrap();
        reader.flush().unwrap();
        String::from_utf8(mem::take(reader.get_mut())).unwrap()
    }

    #[test]
    fn a_reader_has_each_text_at_once_and_all_of_it() {
        // Digits without any order, so gzip can only halve them. That is more than all of its buffers hold.
        let mut number = 1_u64;
        let mut digits = |count: usize| -> String {
            let digit = |_| {
                number = number
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                char::from(b'0' + (number >> 33) as u8 % 10)
            };
            (0..count).map(digit).collect()
        };
        let (mut gzip, mut reader) = (Gzip::new(), GzDecoder::new(Vec::new()));
        for length in [1, 0, 13, 70_000, 200_000, 32_768, 65_536, 5] {
            let text = digits(length);
            let piece = gzip.add(&text);
            assert!(read(&mut reader, &piece) == text, "{length}");
        }
        let text = digits(5_000);
        let [first, again] = [(); 2].map(|()| {
            let piece = gzip.add(&text);
            assert_eq!(read(&mut reader, &piece), text);
            piece.len()
        });
        assert!((2_000..3_000).contains(&first), "{first}");
        assert!(again < 100, "{again}");
        assert_eq!(read(&mut reader, &gzip.end()), "");
        reader.try_finish().unwrap();
    }

    #[test]
    fn a_whole_text_has_its_end() {
        for text in ["", include_str!("page.js")] {
            let mut reader = GzDecoder::new(Vec::new());
            assert!(read(&mut reader, &whole(text)) == text);
            reader.try_finish().unwrap();
        }
    }
}
