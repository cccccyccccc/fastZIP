use std::io::{self, Write};
use std::num::NonZeroU64;

/// Maximum per-entry size routed through multi-core Zopfli in Ultra ZIP mode.
/// Larger entries fall back to `libdeflater` level 12 to keep compression times bounded.
pub(crate) const ZIP_ZOPFLI_MAX_ENTRY_BYTES: usize = 4 * 1024 * 1024;

/// Compresses `input` into a tight RFC 1951 raw DEFLATE stream using Zopfli optimal parsing.
pub(crate) fn compress_raw_deflate_zopfli(input: &[u8]) -> io::Result<Vec<u8>> {
    let iterations = if input.len() <= 16 * 1024 { 10 } else { 5 };
    let options = zopfli::Options {
        iteration_count: NonZeroU64::new(iterations).unwrap(),
        ..Default::default()
    };
    let mut out = Vec::with_capacity(input.len() / 2 + 64);
    let mut encoder = zopfli::DeflateEncoder::new(options, zopfli::BlockType::Dynamic, &mut out);
    encoder.write_all(input)?;
    encoder.finish()?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;
    use libdeflater::{CompressionLvl, Compressor};
    use std::io::Read;

    #[test]
    fn zopfli_beats_libdeflate_level6_and_decodes_cleanly() {
        let mut payload = Vec::with_capacity(96 * 1024);
        for i in 0..1600u32 {
            let line = format!(
                "{{\"id\":{i},\"module\":\"archive::codecs::zopfli_zip\",\"level\":\"ultra\",\"ok\":true}}\n"
            );
            payload.extend_from_slice(line.as_bytes());
        }

        let zopfli_bytes = compress_raw_deflate_zopfli(&payload).expect("zopfli compress");
        let mut dec = Vec::new();
        DeflateDecoder::new(&zopfli_bytes[..])
            .read_to_end(&mut dec)
            .expect("flate2 decode");
        assert_eq!(dec, payload);

        let mut comp6 = Compressor::new(CompressionLvl::new(6).unwrap());
        let mut buf6 = vec![0u8; comp6.deflate_compress_bound(payload.len())];
        let len6 = comp6.deflate_compress(&payload, &mut buf6).unwrap();
        assert!(
            zopfli_bytes.len() <= len6,
            "expected Zopfli ({}) <= libdeflater L6 ({})",
            zopfli_bytes.len(),
            len6
        );
    }
}
