use std::cell::RefCell;
use std::sync::OnceLock;

const HASH_BITS: usize = 12;
const HASH_SIZE: usize = 1 << HASH_BITS;
const HASH_MASK: usize = HASH_SIZE - 1;
const MAX_MATCH_DIST: usize = 32 * 1024;
const MAX_MATCH_LEN: usize = 258;
const MIN_MATCH_LEN: usize = 3;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
#[cfg(test)]
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
#[cfg(test)]
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

struct FixedEncodeTables {
    lit: [(u16, u8); 256],
    len: [(u32, u8); 259],
    dist_small: [(u32, u8); 513],
}

fn fixed_tables() -> &'static FixedEncodeTables {
    static TABLES: OnceLock<FixedEncodeTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut lit = [(0u16, 0u8); 256];
        for (sym, slot) in lit.iter_mut().enumerate() {
            if sym <= 143 {
                let code = 0x30u16 + sym as u16;
                *slot = (code.reverse_bits() >> 8, 8);
            } else {
                let code = 0x190u16 + (sym - 144) as u16;
                *slot = (code.reverse_bits() >> 7, 9);
            }
        }

        let mut len = [(0u32, 0u8); 259];
        for (idx, &base_u16) in LEN_BASE.iter().enumerate() {
            let sym = 257 + idx;
            let (huff_rev, huff_len) = if sym <= 279 {
                let code = (sym - 256) as u16;
                ((code.reverse_bits() >> 9) as u32, 7u8)
            } else {
                let code = (0xC0 + (sym - 280)) as u16;
                ((code.reverse_bits() >> 8) as u32, 8u8)
            };
            let extra_bits = LEN_EXTRA[idx];
            let extra_count = 1usize << extra_bits;
            for extra in 0..extra_count {
                let mlen = base_u16 as usize + extra;
                if mlen <= MAX_MATCH_LEN {
                    let packed = huff_rev | ((extra as u32) << huff_len);
                    len[mlen] = (packed, huff_len + extra_bits);
                }
            }
        }

        let mut dist_small = [(0u32, 0u8); 513];
        for dist in 1..=512usize {
            dist_small[dist] = compute_dist_code(dist);
        }

        FixedEncodeTables {
            lit,
            len,
            dist_small,
        }
    })
}

#[inline(always)]
fn compute_dist_code(dist: usize) -> (u32, u8) {
    debug_assert!((1..=MAX_MATCH_DIST).contains(&dist));
    let d = (dist - 1) as u32;
    let (code, extra_bits, extra_val) = if d < 4 {
        (d, 0u32, 0u32)
    } else {
        let b = 31 - d.leading_zeros();
        let eb = b - 1;
        let c = (b << 1) + ((d >> eb) & 1);
        let ev = d & ((1u32 << eb) - 1);
        (c, eb, ev)
    };
    let rev = (u16::try_from(code).unwrap().reverse_bits() >> 11) as u32;
    (rev | (extra_val << 5), 5 + extra_bits as u8)
}

#[inline(always)]
fn encode_dist(tables: &FixedEncodeTables, dist: usize) -> (u32, u8) {
    if dist < tables.dist_small.len() {
        tables.dist_small[dist]
    } else {
        compute_dist_code(dist)
    }
}

struct BitWriter64<'a> {
    out: &'a mut Vec<u8>,
    buf: u64,
    bits: u32,
}

impl<'a> BitWriter64<'a> {
    #[inline(always)]
    fn new(out: &'a mut Vec<u8>) -> Self {
        Self {
            out,
            buf: 0,
            bits: 0,
        }
    }

    #[inline(always)]
    fn write_bits(&mut self, val: u32, nbits: u32) {
        if self.bits >= 32 {
            self.out.extend_from_slice(&(self.buf as u32).to_le_bytes());
            self.buf >>= 32;
            self.bits -= 32;
        }
        self.buf |= u64::from(val) << self.bits;
        self.bits += nbits;
    }

    #[inline(always)]
    fn flush_bytes_and_align(&mut self) {
        while self.bits >= 8 {
            self.out.push((self.buf & 0xFF) as u8);
            self.buf >>= 8;
            self.bits -= 8;
        }
        if self.bits > 0 {
            self.out.push(self.buf as u8);
            self.buf = 0;
            self.bits = 0;
        }
    }
}

#[inline(always)]
fn match_len_scalar(a: &[u8], b_start: usize, a_start: usize, max_len: usize) -> usize {
    let mut len = 0usize;
    let ptr = a.as_ptr();
    while len + 8 <= max_len {
        let va = unsafe { (ptr.add(a_start + len) as *const u64).read_unaligned() };
        let vb = unsafe { (ptr.add(b_start + len) as *const u64).read_unaligned() };
        let diff = va ^ vb;
        if diff != 0 {
            #[cfg(target_endian = "little")]
            let tz = (diff.trailing_zeros() >> 3) as usize;
            #[cfg(target_endian = "big")]
            let tz = (diff.leading_zeros() >> 3) as usize;
            return len + tz;
        }
        len += 8;
    }
    while len < max_len && a[a_start + len] == a[b_start + len] {
        len += 1;
    }
    len
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,sse4.2")]
unsafe fn match_len_avx2(a: &[u8], b_start: usize, a_start: usize, max_len: usize) -> usize {
    use std::arch::x86_64::*;

    let mut len = 0usize;
    let ptr = a.as_ptr();
    while len + 32 <= max_len {
        let va = unsafe { _mm256_loadu_si256(ptr.add(a_start + len) as *const __m256i) };
        let vb = unsafe { _mm256_loadu_si256(ptr.add(b_start + len) as *const __m256i) };
        let cmp = _mm256_cmpeq_epi8(va, vb);
        let mask = _mm256_movemask_epi8(cmp) as u32;
        if mask != u32::MAX {
            let mismatch_pos = (!mask).trailing_zeros() as usize;
            return len + mismatch_pos;
        }
        len += 32;
    }
    while len + 8 <= max_len {
        let va = unsafe { (ptr.add(a_start + len) as *const u64).read_unaligned() };
        let vb = unsafe { (ptr.add(b_start + len) as *const u64).read_unaligned() };
        let diff = va ^ vb;
        if diff != 0 {
            return len + (diff.trailing_zeros() >> 3) as usize;
        }
        len += 8;
    }
    while len < max_len && a[a_start + len] == a[b_start + len] {
        len += 1;
    }
    len
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,sse4.2")]
unsafe fn compress_fixed_avx2(
    input: &[u8],
    is_last: bool,
    table: &mut [u32; HASH_SIZE],
    tables: &FixedEncodeTables,
    out: &mut Vec<u8>,
) {
    use std::arch::x86_64::_mm_crc32_u32;

    let mut bw = BitWriter64::new(out);
    let hdr = if is_last { 0b011u32 } else { 0b010u32 };
    bw.write_bits(hdr, 3);

    let n = input.len();
    let ptr = input.as_ptr();
    let mut pos = 0usize;
    let mut miss_streak = 0u32;

    if n >= 8 {
        let limit = n - 7;
        while pos < limit {
            let v4 = unsafe { (ptr.add(pos) as *const u32).read_unaligned().to_le() };
            let h = (_mm_crc32_u32(0, v4) as usize) & HASH_MASK;
            let cand = table[h];
            table[h] = pos as u32;

            if cand != u32::MAX {
                let cand_idx = cand as usize;
                let dist = pos - cand_idx;
                if dist > 0 && dist <= MAX_MATCH_DIST {
                    let c4 = unsafe { (ptr.add(cand_idx) as *const u32).read_unaligned().to_le() };
                    if c4 == v4 {
                        miss_streak = 0;
                        let max_len = (n - pos).min(MAX_MATCH_LEN);
                        let mlen = 4 + unsafe {
                            match_len_avx2(input, pos + 4, cand_idx + 4, max_len - 4)
                        };
                        let (lcode, lbits) = tables.len[mlen];
                        bw.write_bits(lcode, u32::from(lbits));
                        let (dcode, dbits) = encode_dist(tables, dist);
                        bw.write_bits(dcode, u32::from(dbits));

                        let next_pos = pos + mlen;
                        if pos + 1 < limit {
                            let h1 = (_mm_crc32_u32(0, unsafe {
                                (ptr.add(pos + 1) as *const u32).read_unaligned().to_le()
                            }) as usize)
                                & HASH_MASK;
                            table[h1] = (pos + 1) as u32;
                        }
                        if next_pos >= 2 && next_pos - 1 < limit {
                            let hm = (_mm_crc32_u32(0, unsafe {
                                (ptr.add(next_pos - 1) as *const u32)
                                    .read_unaligned()
                                    .to_le()
                            }) as usize)
                                & HASH_MASK;
                            table[hm] = (next_pos - 1) as u32;
                        }
                        pos = next_pos;
                        continue;
                    }
                }
            }

            miss_streak = miss_streak.saturating_add(1);
            let step = (1 + (miss_streak >> 5).min(15) as usize).min(limit - pos);
            for k in 0..step {
                let (lc, lb) = tables.lit[input[pos + k] as usize];
                bw.write_bits(u32::from(lc), u32::from(lb));
            }
            pos += step;
        }
    }

    while pos < n {
        let (lc, lb) = tables.lit[input[pos] as usize];
        bw.write_bits(u32::from(lc), u32::from(lb));
        pos += 1;
    }

    // Emit EOB symbol 256 (7 zero bits).
    bw.write_bits(0, 7);
    if !is_last {
        // Non-final block ends with empty Stored sync block (BFINAL=0, BTYPE=00 + 0x0000 0xFFFF).
        bw.write_bits(0, 3);
        bw.flush_bytes_and_align();
        bw.out.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFF]);
    } else {
        bw.flush_bytes_and_align();
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "crc")]
unsafe fn compress_fixed_aarch64_crc(
    input: &[u8],
    is_last: bool,
    table: &mut [u32; HASH_SIZE],
    tables: &FixedEncodeTables,
    out: &mut Vec<u8>,
) {
    use std::arch::aarch64::__crc32cw;

    let mut bw = BitWriter64::new(out);
    let hdr = if is_last { 0b011u32 } else { 0b010u32 };
    bw.write_bits(hdr, 3);

    let n = input.len();
    let ptr = input.as_ptr();
    let mut pos = 0usize;
    let mut miss_streak = 0u32;

    if n >= 8 {
        let limit = n - 7;
        while pos < limit {
            let v4 = unsafe { (ptr.add(pos) as *const u32).read_unaligned().to_le() };
            let h = (__crc32cw(0, v4) as usize) & HASH_MASK;
            let cand = table[h];
            table[h] = pos as u32;

            if cand != u32::MAX {
                let cand_idx = cand as usize;
                let dist = pos - cand_idx;
                if dist > 0 && dist <= MAX_MATCH_DIST {
                    let c4 = unsafe { (ptr.add(cand_idx) as *const u32).read_unaligned().to_le() };
                    if c4 == v4 {
                        miss_streak = 0;
                        let max_len = (n - pos).min(MAX_MATCH_LEN);
                        let mlen = 4 + match_len_scalar(input, pos + 4, cand_idx + 4, max_len - 4);
                        let (lcode, lbits) = tables.len[mlen];
                        bw.write_bits(lcode, u32::from(lbits));
                        let (dcode, dbits) = encode_dist(tables, dist);
                        bw.write_bits(dcode, u32::from(dbits));

                        let next_pos = pos + mlen;
                        if pos + 1 < limit {
                            let h1 = (__crc32cw(0, unsafe {
                                (ptr.add(pos + 1) as *const u32).read_unaligned().to_le()
                            }) as usize)
                                & HASH_MASK;
                            table[h1] = (pos + 1) as u32;
                        }
                        if next_pos >= 2 && next_pos - 1 < limit {
                            let hm = (__crc32cw(0, unsafe {
                                (ptr.add(next_pos - 1) as *const u32)
                                    .read_unaligned()
                                    .to_le()
                            }) as usize)
                                & HASH_MASK;
                            table[hm] = (next_pos - 1) as u32;
                        }
                        pos = next_pos;
                        continue;
                    }
                }
            }

            miss_streak = miss_streak.saturating_add(1);
            let step = (1 + (miss_streak >> 5).min(15) as usize).min(limit - pos);
            for k in 0..step {
                let (lc, lb) = tables.lit[input[pos + k] as usize];
                bw.write_bits(u32::from(lc), u32::from(lb));
            }
            pos += step;
        }
    }

    while pos < n {
        let (lc, lb) = tables.lit[input[pos] as usize];
        bw.write_bits(u32::from(lc), u32::from(lb));
        pos += 1;
    }

    bw.write_bits(0, 7);
    if !is_last {
        bw.write_bits(0, 3);
        bw.flush_bytes_and_align();
        bw.out.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFF]);
    } else {
        bw.flush_bytes_and_align();
    }
}

#[inline(always)]
fn hash4_scalar(v: u32) -> usize {
    (v.wrapping_mul(0x1E35_A7BD) >> (32 - HASH_BITS)) as usize & HASH_MASK
}

fn compress_fixed_scalar(
    input: &[u8],
    is_last: bool,
    table: &mut [u32; HASH_SIZE],
    tables: &FixedEncodeTables,
    out: &mut Vec<u8>,
) {
    let mut bw = BitWriter64::new(out);
    let hdr = if is_last { 0b011u32 } else { 0b010u32 };
    bw.write_bits(hdr, 3);

    let n = input.len();
    let ptr = input.as_ptr();
    let mut pos = 0usize;
    let mut miss_streak = 0u32;

    if n >= 8 {
        let limit = n - 7;
        while pos < limit {
            let v4 = unsafe { (ptr.add(pos) as *const u32).read_unaligned().to_le() };
            let h = hash4_scalar(v4);
            let cand = table[h];
            table[h] = pos as u32;

            if cand != u32::MAX {
                let cand_idx = cand as usize;
                let dist = pos - cand_idx;
                if dist > 0 && dist <= MAX_MATCH_DIST {
                    let c4 = unsafe { (ptr.add(cand_idx) as *const u32).read_unaligned().to_le() };
                    if c4 == v4 {
                        miss_streak = 0;
                        let max_len = (n - pos).min(MAX_MATCH_LEN);
                        let mlen = 4 + match_len_scalar(input, pos + 4, cand_idx + 4, max_len - 4);
                        let (lcode, lbits) = tables.len[mlen];
                        bw.write_bits(lcode, u32::from(lbits));
                        let (dcode, dbits) = encode_dist(tables, dist);
                        bw.write_bits(dcode, u32::from(dbits));

                        let next_pos = pos + mlen;
                        if pos + 1 < limit {
                            let h1 = hash4_scalar(unsafe {
                                (ptr.add(pos + 1) as *const u32).read_unaligned().to_le()
                            });
                            table[h1] = (pos + 1) as u32;
                        }
                        if next_pos >= 2 && next_pos - 1 < limit {
                            let hm = hash4_scalar(unsafe {
                                (ptr.add(next_pos - 1) as *const u32)
                                    .read_unaligned()
                                    .to_le()
                            });
                            table[hm] = (next_pos - 1) as u32;
                        }
                        pos = next_pos;
                        continue;
                    }
                }
            }

            miss_streak = miss_streak.saturating_add(1);
            let step = (1 + (miss_streak >> 5).min(15) as usize).min(limit - pos);
            for k in 0..step {
                let (lc, lb) = tables.lit[input[pos + k] as usize];
                bw.write_bits(u32::from(lc), u32::from(lb));
            }
            pos += step;
        }
    }

    while pos < n {
        let (lc, lb) = tables.lit[input[pos] as usize];
        bw.write_bits(u32::from(lc), u32::from(lb));
        pos += 1;
    }

    bw.write_bits(0, 7);
    if !is_last {
        bw.write_bits(0, 3);
        bw.flush_bytes_and_align();
        bw.out.extend_from_slice(&[0x00, 0x00, 0xFF, 0xFF]);
    } else {
        bw.flush_bytes_and_align();
    }
}

fn write_stored_deflate_blocks(input: &[u8], is_last: bool, out: &mut Vec<u8>) {
    out.clear();
    if input.is_empty() {
        let hdr = if is_last { 0x01u8 } else { 0x00u8 };
        out.extend_from_slice(&[hdr, 0x00, 0x00, 0xFF, 0xFF]);
        return;
    }

    let chunks = input.chunks(65_535);
    let total_chunks = chunks.len();
    for (idx, chunk) in chunks.enumerate() {
        let final_block = is_last && (idx + 1 == total_chunks);
        let len = chunk.len() as u16;
        let nlen = !len;
        out.push(if final_block { 0x01 } else { 0x00 });
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(chunk);
    }

    if !is_last {
        out.extend_from_slice(&[0x00, 0x00, 0x00, 0xFF, 0xFF]);
    }
}

/// Compresses `input` into an RFC 1951 Fixed-Huffman (with Stored fallback) raw DEFLATE stream
/// inside `out`. When `!is_last`, terminates with a byte-aligned `0x00, 0x00, 0xFF, 0xFF` sync marker.
pub(crate) fn compress_raw_deflate_into(input: &[u8], is_last: bool, out: &mut Vec<u8>) {
    let _ = MIN_MATCH_LEN;
    if input.is_empty() {
        write_stored_deflate_blocks(input, is_last, out);
        return;
    }

    out.clear();
    // Fixed Huffman worst-case expansion is ~9/8 * len + sync overhead.
    out.reserve(input.len() + (input.len() >> 3) + 64);

    let tables = fixed_tables();
    thread_local! {
        static TURBO_HASH_TABLE: RefCell<Box<[u32; HASH_SIZE]>> =
            RefCell::new(Box::new([u32::MAX; HASH_SIZE]));
    }

    TURBO_HASH_TABLE.with(|cell| {
        let mut table = cell.borrow_mut();
        table.fill(u32::MAX);

        #[cfg(target_arch = "x86_64")]
        if std::is_x86_feature_detected!("avx2") && std::is_x86_feature_detected!("sse4.2") {
            unsafe {
                compress_fixed_avx2(input, is_last, &mut table, tables, out);
            }
            return;
        }
        #[cfg(target_arch = "aarch64")]
        if std::arch::is_aarch64_feature_detected!("crc") {
            unsafe {
                compress_fixed_aarch64_crc(input, is_last, &mut table, tables, out);
            }
            return;
        }

        compress_fixed_scalar(input, is_last, &mut table, tables, out);
    });

    // Fallback cleanly to Stored block(s) if incompressible data expanded beyond raw length.
    let stored_overhead = (input.len() / 65_535 + 1) * 5 + if is_last { 0 } else { 5 };
    if out.len() > input.len() + stored_overhead {
        write_stored_deflate_blocks(input, is_last, out);
    }
}

/// Compresses `input` into a freshly allocated RFC 1951 raw DEFLATE buffer.
pub(crate) fn compress_raw_deflate(input: &[u8], is_last: bool) -> Vec<u8> {
    let mut out = Vec::new();
    compress_raw_deflate_into(input, is_last, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;
    use libdeflater::Decompressor;
    use std::io::Read;

    #[test]
    fn encode_dist_matches_rfc1951_for_all_32k_distances() {
        let tables = fixed_tables();
        for dist in 1..=MAX_MATCH_DIST {
            let (packed, total_bits) = encode_dist(tables, dist);
            let rev_code = (packed & 0x1F) as u16;
            let code = (rev_code.reverse_bits() >> 11) as usize;
            let extra_val = (packed >> 5) as usize;
            let extra_bits = (total_bits - 5) as u32;
            assert!(code < DIST_BASE.len(), "bad code {code} for dist {dist}");
            assert_eq!(extra_bits, u32::from(DIST_EXTRA[code]));
            assert_eq!(DIST_BASE[code] as usize + extra_val, dist);
        }
    }

    fn verify_with_both_decoders(compressed: &[u8], expected: &[u8]) {
        let mut flate_out = Vec::new();
        DeflateDecoder::new(compressed)
            .read_to_end(&mut flate_out)
            .expect("flate2 decode failed");
        assert_eq!(flate_out, expected);

        let mut libdef_out = vec![0u8; expected.len().max(1)];
        let mut dec = Decompressor::new();
        let written = dec
            .deflate_decompress(compressed, &mut libdef_out)
            .expect("libdeflater decode failed");
        assert_eq!(&libdef_out[..written], expected);
    }

    #[test]
    fn deflate_turbo_roundtrips_single_and_multi_chunk_through_std_decoders() {
        let empty = b"";
        let empty_c = compress_raw_deflate(empty, true);
        verify_with_both_decoders(&empty_c, empty);

        let one = b"Z";
        let one_c = compress_raw_deflate(one, true);
        verify_with_both_decoders(&one_c, one);

        let rle = vec![0x41u8; 100_000];
        let rle_c = compress_raw_deflate(&rle, true);
        assert!(
            rle_c.len() < 2000,
            "RLE fixed output too big: {}",
            rle_c.len()
        );
        verify_with_both_decoders(&rle_c, &rle);

        let mut text = Vec::with_capacity(512 * 1024);
        for i in 0..8192u32 {
            text.extend_from_slice(b"pub fn fastzip_turbo_encode_record(id: u32) { /* ok */ }\n");
            text.extend_from_slice(&i.to_le_bytes());
        }
        let text_c = compress_raw_deflate(&text, true);
        verify_with_both_decoders(&text_c, &text);

        // Incompressible pseudo-random payload triggers Stored fallback.
        let mut x: u64 = 0x1234_5678_9ABC_DEF0;
        let mut random = Vec::with_capacity(200_000);
        for _ in 0..25_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            random.extend_from_slice(&x.to_le_bytes());
        }
        let rand_c = compress_raw_deflate(&random, true);
        verify_with_both_decoders(&rand_c, &random);

        // Multi-chunk sync framing check (`!is_last` ends with 0x00 0x00 0xFF 0xFF).
        let c1 = compress_raw_deflate(&text[..text.len() / 2], false);
        assert!(c1.ends_with(&[0x00, 0x00, 0xFF, 0xFF]));
        let c2 = compress_raw_deflate(&text[text.len() / 2..], true);
        let mut combined = Vec::with_capacity(c1.len() + c2.len());
        combined.extend_from_slice(&c1);
        combined.extend_from_slice(&c2);
        verify_with_both_decoders(&combined, &text);
    }
}
