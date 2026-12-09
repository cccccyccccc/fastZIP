use std::io;
use std::os::raw::{c_char, c_int, c_void};

unsafe extern "C" {
    fn LZ4_sizeofState() -> c_int;
    fn LZ4_compress_fast_extState(
        state: *mut c_void,
        src: *const c_char,
        dst: *mut c_char,
        src_size: c_int,
        dst_capacity: c_int,
        acceleration: c_int,
    ) -> c_int;
    fn LZ4_sizeofStateHC() -> c_int;
    fn LZ4_compress_HC_extStateHC(
        state_hc: *mut c_void,
        src: *const c_char,
        dst: *mut c_char,
        src_size: c_int,
        max_dst_size: c_int,
        compression_level: c_int,
    ) -> c_int;
}

/// Reusable native liblz4 block compressor holding persistent hash-table state buffers.
///
/// Using `LZ4_compress_fast_extState` / `LZ4_compress_HC_extStateHC` avoids allocating and zeroing
/// ~262 KiB HC state (or stack-clearing fast hash state) on every 4 MiB block.
pub(crate) struct Lz4BlockCompressor {
    fast_state: Vec<u64>,
    hc_state: Vec<u64>,
}

impl Lz4BlockCompressor {
    pub(crate) fn new() -> Self {
        Self {
            fast_state: Vec::new(),
            hc_state: Vec::new(),
        }
    }

    /// Compresses `src` into `dst` using persistent liblz4 state, returning written bytes.
    pub(crate) fn compress_block_into(
        &mut self,
        src: &[u8],
        dst: &mut Vec<u8>,
        level: u32,
    ) -> io::Result<usize> {
        if src.is_empty() {
            dst.clear();
            return Ok(0);
        }
        let src_len = c_int::try_from(src.len()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "LZ4 block exceeds c_int::MAX")
        })?;
        let bound = compress_bound(src.len());
        if bound == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "LZ4_compressBound failed for block length",
            ));
        }
        dst.clear();
        dst.reserve(bound);

        let written = if level >= 4 {
            if self.hc_state.is_empty() {
                let state_bytes = unsafe { LZ4_sizeofStateHC() };
                if state_bytes <= 0 {
                    return Err(io::Error::other("LZ4_sizeofStateHC returned invalid size"));
                }
                self.hc_state = vec![0u64; (state_bytes as usize).div_ceil(8)];
            }
            let hc_level = level.clamp(4, 12) as c_int;
            unsafe {
                LZ4_compress_HC_extStateHC(
                    self.hc_state.as_mut_ptr() as *mut c_void,
                    src.as_ptr() as *const c_char,
                    dst.as_mut_ptr() as *mut c_char,
                    src_len,
                    bound as c_int,
                    hc_level,
                )
            }
        } else {
            if self.fast_state.is_empty() {
                let state_bytes = unsafe { LZ4_sizeofState() };
                if state_bytes <= 0 {
                    return Err(io::Error::other("LZ4_sizeofState returned invalid size"));
                }
                self.fast_state = vec![0u64; (state_bytes as usize).div_ceil(8)];
            }
            // Match CompressionLevel::lz4_level(): Fastest=1 (fastest acceleration), Fast=3 (default accel=1).
            let acceleration: c_int = match level {
                0..=1 => 4,
                2 => 2,
                _ => 1,
            };
            unsafe {
                LZ4_compress_fast_extState(
                    self.fast_state.as_mut_ptr() as *mut c_void,
                    src.as_ptr() as *const c_char,
                    dst.as_mut_ptr() as *mut c_char,
                    src_len,
                    bound as c_int,
                    acceleration,
                )
            }
        };

        if written <= 0 {
            return Err(io::Error::other("native liblz4 block compression failed"));
        }
        unsafe {
            dst.set_len(written as usize);
        }
        Ok(written as usize)
    }
}

/// Maximum compressed output size for an LZ4 block of `input_len` bytes.
pub(crate) fn compress_bound(input_len: usize) -> usize {
    if input_len > c_int::MAX as usize {
        return 0;
    }
    let bound = unsafe { lz4_sys::LZ4_compressBound(input_len as c_int) };
    if bound <= 0 { 0 } else { bound as usize }
}

/// Compresses `src` into `dst` using native C liblz4 (`LZ4_compress_fast` for levels 1..=3,
/// `LZ4_compress_HC` for levels 4..=12), returning the written compressed byte count.
pub(crate) fn compress_block_into(src: &[u8], dst: &mut Vec<u8>, level: u32) -> io::Result<usize> {
    Lz4BlockCompressor::new().compress_block_into(src, dst, level)
}

/// Decompresses an LZ4 block `src` into `dst[..max_uncompressed]`, returning exact output bytes.
pub(crate) fn decompress_block_into(
    src: &[u8],
    dst: &mut Vec<u8>,
    max_uncompressed: usize,
) -> io::Result<usize> {
    if src.is_empty() {
        dst.clear();
        return Ok(0);
    }
    let src_len = c_int::try_from(src.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "LZ4 compressed block too large",
        )
    })?;
    let dst_cap = c_int::try_from(max_uncompressed).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "LZ4 block max output too large",
        )
    })?;

    dst.clear();
    dst.reserve(max_uncompressed);
    let decoded = unsafe {
        lz4_sys::LZ4_decompress_safe(
            src.as_ptr() as *const c_char,
            dst.as_mut_ptr() as *mut c_char,
            src_len,
            dst_cap,
        )
    };
    if decoded < 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("native liblz4 block decompression failed (code {decoded})"),
        ));
    }
    unsafe {
        dst.set_len(decoded as usize);
    }
    Ok(decoded as usize)
}

/// Decompresses an LZ4 block `src` directly into `dst_slice`, returning exact output bytes.
pub(crate) fn decompress_block_into_slice(src: &[u8], dst_slice: &mut [u8]) -> io::Result<usize> {
    if src.is_empty() {
        return Ok(0);
    }
    let src_len = c_int::try_from(src.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "LZ4 compressed block too large",
        )
    })?;
    let dst_cap = c_int::try_from(dst_slice.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "LZ4 destination slice too large",
        )
    })?;

    let decoded = unsafe {
        lz4_sys::LZ4_decompress_safe(
            src.as_ptr() as *const c_char,
            dst_slice.as_mut_ptr() as *mut c_char,
            src_len,
            dst_cap,
        )
    };
    if decoded < 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("native liblz4 block decompression failed (code {decoded})"),
        ));
    }
    Ok(decoded as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_lz4_fast_and_hc_roundtrip() {
        let mut payload = Vec::with_capacity(256 * 1024);
        for i in 0..8192u32 {
            payload.extend_from_slice(b"fastzip native liblz4 hc block check ");
            payload.extend_from_slice(&i.to_le_bytes());
        }

        let mut fast_comp = Vec::new();
        let fast_len = compress_block_into(&payload, &mut fast_comp, 1).expect("fast compress");
        let mut hc_comp = Vec::new();
        let hc_len = compress_block_into(&payload, &mut hc_comp, 12).expect("hc compress");

        assert!(
            hc_len <= fast_len,
            "HC ({hc_len}) should not exceed fast ({fast_len})"
        );

        let mut decomp = Vec::new();
        let decoded =
            decompress_block_into(&hc_comp, &mut decomp, payload.len()).expect("decompress");
        assert_eq!(decoded, payload.len());
        assert_eq!(decomp, payload);

        let mut slice_out = vec![0u8; payload.len()];
        let slice_decoded = decompress_block_into_slice(&fast_comp, &mut slice_out).expect("slice");
        assert_eq!(slice_decoded, payload.len());
        assert_eq!(slice_out, payload);

        let mut reusable = Lz4BlockCompressor::new();
        let mut reused_out = Vec::new();
        for lvl in [1u32, 3, 6, 12] {
            let n = reusable
                .compress_block_into(&payload, &mut reused_out, lvl)
                .expect("reused block compress");
            let mut back = vec![0u8; payload.len()];
            let dec_n =
                decompress_block_into_slice(&reused_out[..n], &mut back).expect("reused decode");
            assert_eq!(dec_n, payload.len());
            assert_eq!(back, payload);
        }
    }
}
