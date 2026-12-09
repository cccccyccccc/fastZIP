use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::Duration;

use crc32fast::Hasher as Crc32Hasher;
use flate2::read::MultiGzDecoder;
use memmap2::Mmap;
#[cfg(not(unix))]
use memmap2::MmapMut;
use rayon::prelude::*;

use crate::archive::platform;

/// Minimum raw deflate payload size to engage speculative parallel inflate.
const RAPID_MIN_DEFLATE_BYTES: usize = 1024 * 1024;
/// Minimum compressed chunk spacing to split when searching for block boundaries.
const RAPID_MIN_CHUNK_BYTES: usize = 256 * 1024;
/// Target compressed slice per speculative chunk (~1.5 MiB balances chunk parallelism and memory).
const RAPID_TARGET_CHUNK_BYTES: usize = 1536 * 1024;
/// Search window around each target byte offset when locating a DEFLATE block start.
const RAPID_SEARCH_WINDOW_BYTES: usize = 512 * 1024;
/// Trial output bytes decoded at each candidate bit offset to confirm a genuine block boundary.
const RAPID_TRIAL_VERIFY_BYTES: usize = 32 * 1024;
const DEFLATE_WINDOW_BYTES: usize = 32 * 1024;
/// Global in-flight uncompressed byte budget across speculative rapid waves and writer queues.
const RAPID_MAX_INFLIGHT_BYTES: usize = 128 * 1024 * 1024;
/// Upper bound on uncompressed bytes buffered for any single speculative chunk before streaming fallback.
const RAPID_MAX_CHUNK_DECODED_BYTES: usize = 64 * 1024 * 1024;
const RAPID_MIN_CHUNK_DECODED_BYTES: usize = 8 * 1024 * 1024;
const RAPID_MAX_WAVE_CHUNKS: usize = 16;

const LITLEN_PRIMARY_BITS: usize = 11;
const LITLEN_PRIMARY_SIZE: usize = 1 << LITLEN_PRIMARY_BITS;
const LITLEN_PRIMARY_MASK: u64 = (LITLEN_PRIMARY_SIZE - 1) as u64;

const SMALL_PRIMARY_BITS: usize = 10;
const SMALL_PRIMARY_SIZE: usize = 1 << SMALL_PRIMARY_BITS;
const SMALL_PRIMARY_MASK: u64 = (SMALL_PRIMARY_SIZE - 1) as u64;

const MAX_BITS: usize = 15;

const CODELEN_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

#[inline(always)]
fn peek_u32_unaligned_le(data: &[u8], byte_idx: usize) -> u32 {
    if byte_idx + 4 <= data.len() {
        unsafe {
            (data.as_ptr().add(byte_idx) as *const u32)
                .read_unaligned()
                .to_le()
        }
    } else {
        let mut buf = [0u8; 4];
        let rem = data.len().saturating_sub(byte_idx).min(4);
        buf[..rem].copy_from_slice(&data[byte_idx..byte_idx + rem]);
        u32::from_le_bytes(buf)
    }
}

#[derive(Clone, Copy)]
struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    buf: u64,
    bits: u32,
}

impl<'a> BitReader<'a> {
    fn new_at_bit(data: &'a [u8], bit_pos: usize) -> Self {
        let byte_pos = (bit_pos / 8).min(data.len());
        let skip = (bit_pos % 8) as u32;
        let mut reader = Self {
            data,
            byte_pos,
            buf: 0,
            bits: 0,
        };
        reader.refill();
        if skip > 0 && reader.bits >= skip {
            reader.buf >>= skip;
            reader.bits -= skip;
        }
        reader
    }

    /// Branchless 64-bit bitbuffer refill. Caller must guarantee `self.byte_pos + 8 <= self.data.len()`.
    #[inline(always)]
    fn refill_fast(&mut self) {
        debug_assert!(self.byte_pos + 8 <= self.data.len());
        debug_assert!(self.bits <= 63);
        let word = unsafe {
            (self.data.as_ptr().add(self.byte_pos) as *const u64)
                .read_unaligned()
                .to_le()
        };
        self.buf &= (1u64 << self.bits) - 1;
        self.buf |= word << self.bits;
        self.byte_pos += ((63 - self.bits) >> 3) as usize;
        self.bits |= 56;
    }

    #[cold]
    fn refill_slow(&mut self) {
        if self.bits < 64 {
            self.buf &= (1u64 << self.bits) - 1;
        }
        while self.byte_pos < self.data.len() && self.bits <= 55 {
            self.buf |= (self.data[self.byte_pos] as u64) << self.bits;
            self.byte_pos += 1;
            self.bits += 8;
        }
    }

    #[inline(always)]
    fn refill(&mut self) {
        if self.bits >= 48 {
            return;
        }
        if self.byte_pos + 8 <= self.data.len() {
            self.refill_fast();
        } else {
            self.refill_slow();
        }
    }

    #[inline(always)]
    fn current_bit_pos(&self) -> usize {
        self.byte_pos * 8 - (self.bits as usize)
    }

    #[inline(always)]
    fn read_bits_unchecked(&mut self, n: u32) -> u32 {
        debug_assert!(self.bits >= n);
        let val = (self.buf & ((1u64 << n) - 1)) as u32;
        self.buf >>= n;
        self.bits -= n;
        val
    }

    #[inline(always)]
    fn read_bits(&mut self, n: u32) -> Result<u32, ()> {
        if n == 0 {
            return Ok(0);
        }
        if self.bits < n {
            self.refill();
            if self.bits < n {
                return Err(());
            }
        }
        let val = (self.buf & ((1u64 << n) - 1)) as u32;
        self.buf >>= n;
        self.bits -= n;
        Ok(val)
    }

    #[inline(always)]
    fn align_to_byte(&mut self) {
        let discard = self.bits & 7;
        if discard > 0 {
            self.buf >>= discard;
            self.bits -= discard;
        }
    }

    fn read_aligned_slice(&mut self, len: usize) -> Result<&'a [u8], ()> {
        self.align_to_byte();
        let buffered_bytes = (self.bits / 8) as usize;
        let cur_byte = self.byte_pos - buffered_bytes;
        let end = cur_byte.checked_add(len).ok_or(())?;
        if end > self.data.len() {
            return Err(());
        }
        self.byte_pos = end;
        self.buf = 0;
        self.bits = 0;
        Ok(&self.data[cur_byte..end])
    }
}

/// 10-bit primary + secondary Huffman table for code-length & distance alphabets.
#[derive(Clone)]
struct HuffmanTable {
    primary: [u32; SMALL_PRIMARY_SIZE],
    secondary: Vec<u32>,
    empty: bool,
}

impl HuffmanTable {
    fn build(lengths: &[u8], require_complete: bool) -> Result<Self, ()> {
        let mut bl_count = [0u16; MAX_BITS + 1];
        let mut non_zero = 0usize;
        for &len in lengths {
            let l = len as usize;
            if l > MAX_BITS {
                return Err(());
            }
            if l > 0 {
                bl_count[l] += 1;
                non_zero += 1;
            }
        }

        if non_zero == 0 {
            return if require_complete {
                Err(())
            } else {
                Ok(Self {
                    primary: [0; SMALL_PRIMARY_SIZE],
                    secondary: Vec::new(),
                    empty: true,
                })
            };
        }

        let mut left = 1i32;
        for bits in 1..=MAX_BITS {
            left <<= 1;
            left -= bl_count[bits] as i32;
            if left < 0 {
                return Err(());
            }
        }
        if require_complete && left != 0 {
            return Err(());
        }

        let mut next_code = [0u16; MAX_BITS + 1];
        let mut code = 0u32;
        for bits in 1..=MAX_BITS {
            code = (code + bl_count[bits - 1] as u32) << 1;
            next_code[bits] = code as u16;
        }

        let mut primary = [0u32; SMALL_PRIMARY_SIZE];
        let mut sub_max_len = [0u8; SMALL_PRIMARY_SIZE];
        let mut sym_codes = Vec::with_capacity(non_zero);

        for (sym, &len_u8) in lengths.iter().enumerate() {
            let len = len_u8 as usize;
            if len == 0 {
                continue;
            }
            let canonical = next_code[len];
            next_code[len] += 1;
            let rev = canonical.reverse_bits() >> (16 - len);
            sym_codes.push((sym as u16, len as u8, rev as usize));
            if len > SMALL_PRIMARY_BITS {
                let prefix = (rev as usize) & (SMALL_PRIMARY_SIZE - 1);
                let extra = (len - SMALL_PRIMARY_BITS) as u8;
                if extra > sub_max_len[prefix] {
                    sub_max_len[prefix] = extra;
                }
            }
        }

        let mut secondary = Vec::new();
        for prefix in 0..SMALL_PRIMARY_SIZE {
            let sub_bits = sub_max_len[prefix];
            if sub_bits > 0 {
                let sub_offset = secondary.len();
                secondary.resize(sub_offset + (1usize << sub_bits), 0);
                primary[prefix] = 0x8000_0000 | ((sub_bits as u32) << 24) | (sub_offset as u32);
            }
        }

        for &(sym, len, rev) in &sym_codes {
            if (len as usize) <= SMALL_PRIMARY_BITS {
                let step = 1usize << len;
                let entry = ((len as u32) << 16) | (sym as u32);
                let mut idx = rev;
                while idx < SMALL_PRIMARY_SIZE {
                    primary[idx] = entry;
                    idx += step;
                }
            } else {
                let prefix = rev & (SMALL_PRIMARY_SIZE - 1);
                let p_entry = primary[prefix];
                let sub_bits = ((p_entry >> 24) & 0x0F) as usize;
                let sub_offset = (p_entry & 0x00FF_FFFF) as usize;
                let sub_len = (len as usize) - SMALL_PRIMARY_BITS;
                let sub_step = 1usize << sub_len;
                let sub_size = 1usize << sub_bits;
                let entry = ((len as u32) << 16) | (sym as u32);
                let mut idx = rev >> SMALL_PRIMARY_BITS;
                while idx < sub_size {
                    secondary[sub_offset + idx] = entry;
                    idx += sub_step;
                }
            }
        }

        Ok(Self {
            primary,
            secondary,
            empty: false,
        })
    }

    /// Fast unchecked symbol decode (caller guarantees `reader.bits >= MAX_BITS`).
    #[inline(always)]
    fn decode_fast(&self, reader: &mut BitReader<'_>) -> Result<u16, ()> {
        if self.empty {
            return Err(());
        }
        let peek = (reader.buf & SMALL_PRIMARY_MASK) as usize;
        let entry = self.primary[peek];
        if entry == 0 {
            return Err(());
        }
        if (entry & 0x8000_0000) == 0 {
            let len = entry >> 16;
            reader.buf >>= len;
            reader.bits -= len;
            return Ok((entry & 0xFFFF) as u16);
        }
        let sub_bits = (entry >> 24) & 0x0F;
        let sub_offset = (entry & 0x00FF_FFFF) as usize;
        let sub_idx = ((reader.buf >> SMALL_PRIMARY_BITS) & ((1u64 << sub_bits) - 1)) as usize;
        let sub_entry = self.secondary[sub_offset + sub_idx];
        if sub_entry == 0 {
            return Err(());
        }
        let total_len = sub_entry >> 16;
        reader.buf >>= total_len;
        reader.bits -= total_len;
        Ok((sub_entry & 0xFFFF) as u16)
    }

    #[inline(always)]
    fn decode(&self, reader: &mut BitReader<'_>) -> Result<u16, ()> {
        if self.empty {
            return Err(());
        }
        if reader.bits < MAX_BITS as u32 {
            reader.refill();
        }
        let peek = (reader.buf & SMALL_PRIMARY_MASK) as usize;
        let entry = self.primary[peek];
        if entry == 0 {
            return Err(());
        }
        if (entry & 0x8000_0000) == 0 {
            let len = entry >> 16;
            if reader.bits < len {
                return Err(());
            }
            reader.buf >>= len;
            reader.bits -= len;
            return Ok((entry & 0xFFFF) as u16);
        }

        let sub_bits = (entry >> 24) & 0x0F;
        let sub_offset = (entry & 0x00FF_FFFF) as usize;
        let sub_idx = ((reader.buf >> SMALL_PRIMARY_BITS) & ((1u64 << sub_bits) - 1)) as usize;
        let sub_entry = self.secondary[sub_offset + sub_idx];
        if sub_entry == 0 {
            return Err(());
        }
        let total_len = sub_entry >> 16;
        if reader.bits < total_len {
            return Err(());
        }
        reader.buf >>= total_len;
        reader.bits -= total_len;
        Ok((sub_entry & 0xFFFF) as u16)
    }
}

/// 11-bit primary + Double-Literal packed Huffman LUT for Literal/Length symbols (`0..=287`).
///
/// Entry formats (`primary_packed`):
/// - Bit 30 (`0x4000_0000`): double literal `(total_len << 16) | (sym2 << 8) | sym1`
/// - Bit 31 (`0x8000_0000`): subtable `(sub_bits << 24) | sub_offset`
/// - Otherwise (`entry != 0`): single leaf `(len << 16) | sym`
#[derive(Clone)]
struct LitLenTable {
    primary_packed: [u32; LITLEN_PRIMARY_SIZE],
    primary_single: [u32; LITLEN_PRIMARY_SIZE],
    secondary: Vec<u32>,
}

impl LitLenTable {
    fn build(lengths: &[u8], require_complete: bool) -> Result<Self, ()> {
        let mut bl_count = [0u16; MAX_BITS + 1];
        let mut non_zero = 0usize;
        for &len in lengths {
            let l = len as usize;
            if l > MAX_BITS {
                return Err(());
            }
            if l > 0 {
                bl_count[l] += 1;
                non_zero += 1;
            }
        }
        if non_zero == 0 {
            return Err(());
        }

        let mut left = 1i32;
        for bits in 1..=MAX_BITS {
            left <<= 1;
            left -= bl_count[bits] as i32;
            if left < 0 {
                return Err(());
            }
        }
        if require_complete && left != 0 {
            return Err(());
        }

        let mut next_code = [0u16; MAX_BITS + 1];
        let mut code = 0u32;
        for bits in 1..=MAX_BITS {
            code = (code + bl_count[bits - 1] as u32) << 1;
            next_code[bits] = code as u16;
        }

        let mut primary_single = [0u32; LITLEN_PRIMARY_SIZE];
        let mut sub_max_len = [0u8; LITLEN_PRIMARY_SIZE];
        let mut sym_codes = Vec::with_capacity(non_zero);

        for (sym, &len_u8) in lengths.iter().enumerate() {
            let len = len_u8 as usize;
            if len == 0 {
                continue;
            }
            let canonical = next_code[len];
            next_code[len] += 1;
            let rev = canonical.reverse_bits() >> (16 - len);
            sym_codes.push((sym as u16, len as u8, rev as usize));
            if len > LITLEN_PRIMARY_BITS {
                let prefix = (rev as usize) & (LITLEN_PRIMARY_SIZE - 1);
                let extra = (len - LITLEN_PRIMARY_BITS) as u8;
                if extra > sub_max_len[prefix] {
                    sub_max_len[prefix] = extra;
                }
            }
        }

        let mut secondary = Vec::new();
        for prefix in 0..LITLEN_PRIMARY_SIZE {
            let sub_bits = sub_max_len[prefix];
            if sub_bits > 0 {
                let sub_offset = secondary.len();
                secondary.resize(sub_offset + (1usize << sub_bits), 0);
                primary_single[prefix] =
                    0x8000_0000 | ((sub_bits as u32) << 24) | (sub_offset as u32);
            }
        }

        for &(sym, len, rev) in &sym_codes {
            if (len as usize) <= LITLEN_PRIMARY_BITS {
                let step = 1usize << len;
                let entry = ((len as u32) << 16) | (sym as u32);
                let mut idx = rev;
                while idx < LITLEN_PRIMARY_SIZE {
                    primary_single[idx] = entry;
                    idx += step;
                }
            } else {
                let prefix = rev & (LITLEN_PRIMARY_SIZE - 1);
                let p_entry = primary_single[prefix];
                let sub_bits = ((p_entry >> 24) & 0x0F) as usize;
                let sub_offset = (p_entry & 0x00FF_FFFF) as usize;
                let sub_len = (len as usize) - LITLEN_PRIMARY_BITS;
                let sub_step = 1usize << sub_len;
                let sub_size = 1usize << sub_bits;
                let entry = ((len as u32) << 16) | (sym as u32);
                let mut idx = rev >> LITLEN_PRIMARY_BITS;
                while idx < sub_size {
                    secondary[sub_offset + idx] = entry;
                    idx += sub_step;
                }
            }
        }

        // Pack pairs of short literals (sum of code lengths <= 11 bits) into one lookup entry.
        let mut primary_packed = primary_single;
        for idx in 0..LITLEN_PRIMARY_SIZE {
            let e1 = primary_single[idx];
            if e1 != 0 && (e1 & 0x8000_0000) == 0 {
                let sym1 = e1 & 0xFFFF;
                let len1 = (e1 >> 16) as usize;
                if sym1 < 256 && len1 < LITLEN_PRIMARY_BITS {
                    let e2 = primary_single[idx >> len1];
                    if e2 != 0 && (e2 & 0x8000_0000) == 0 {
                        let sym2 = e2 & 0xFFFF;
                        let len2 = (e2 >> 16) as usize;
                        if sym2 < 256 && len1 + len2 <= LITLEN_PRIMARY_BITS {
                            primary_packed[idx] =
                                0x4000_0000 | (((len1 + len2) as u32) << 16) | (sym2 << 8) | sym1;
                        }
                    }
                }
            }
        }

        Ok(Self {
            primary_packed,
            primary_single,
            secondary,
        })
    }

    #[inline(always)]
    fn decode_single_safe(&self, reader: &mut BitReader<'_>) -> Result<u16, ()> {
        if reader.bits < MAX_BITS as u32 {
            reader.refill();
        }
        let peek = (reader.buf & LITLEN_PRIMARY_MASK) as usize;
        let entry = self.primary_single[peek];
        if entry == 0 {
            return Err(());
        }
        if (entry & 0x8000_0000) == 0 {
            let len = entry >> 16;
            if reader.bits < len {
                return Err(());
            }
            reader.buf >>= len;
            reader.bits -= len;
            return Ok((entry & 0xFFFF) as u16);
        }
        let sub_bits = (entry >> 24) & 0x0F;
        let sub_offset = (entry & 0x00FF_FFFF) as usize;
        let sub_idx = ((reader.buf >> LITLEN_PRIMARY_BITS) & ((1u64 << sub_bits) - 1)) as usize;
        let sub_entry = self.secondary[sub_offset + sub_idx];
        if sub_entry == 0 {
            return Err(());
        }
        let total_len = sub_entry >> 16;
        if reader.bits < total_len {
            return Err(());
        }
        reader.buf >>= total_len;
        reader.bits -= total_len;
        Ok((sub_entry & 0xFFFF) as u16)
    }

    #[inline(always)]
    fn decode_subtable_fast(&self, reader: &mut BitReader<'_>, entry: u32) -> Result<u16, ()> {
        let sub_bits = (entry >> 24) & 0x0F;
        let sub_offset = (entry & 0x00FF_FFFF) as usize;
        let sub_idx = ((reader.buf >> LITLEN_PRIMARY_BITS) & ((1u64 << sub_bits) - 1)) as usize;
        let sub_entry = self.secondary[sub_offset + sub_idx];
        if sub_entry == 0 {
            return Err(());
        }
        let total_len = sub_entry >> 16;
        reader.buf >>= total_len;
        reader.bits -= total_len;
        Ok((sub_entry & 0xFFFF) as u16)
    }
}

fn fixed_tables() -> &'static (LitLenTable, HuffmanTable) {
    static FIXED: OnceLock<(LitLenTable, HuffmanTable)> = OnceLock::new();
    FIXED.get_or_init(|| {
        let mut lit_lens = [0u8; 288];
        lit_lens[..=143].fill(8);
        lit_lens[144..=255].fill(9);
        lit_lens[256..=279].fill(7);
        lit_lens[280..=287].fill(8);
        let dist_lens = [5u8; 32];
        (
            LitLenTable::build(&lit_lens, true).expect("fixed litlen table"),
            HuffmanTable::build(&dist_lens, true).expect("fixed dist table"),
        )
    })
}

#[inline]
fn build_cl_table_stack(cl_lengths: &[u8; 19]) -> Result<[u16; 128], ()> {
    let mut bl_count = [0u8; 8];
    let mut non_zero = 0usize;
    for &len in cl_lengths {
        if len > 7 {
            return Err(());
        }
        if len > 0 {
            bl_count[len as usize] += 1;
            non_zero += 1;
        }
    }
    if non_zero == 0 {
        return Err(());
    }

    let mut left = 1i32;
    for &cnt in &bl_count[1..=7] {
        left <<= 1;
        left -= cnt as i32;
        if left < 0 {
            return Err(());
        }
    }

    let mut next_code = [0u16; 8];
    let mut code = 0u16;
    for bits in 1..=7 {
        code = (code + u16::from(bl_count[bits - 1])) << 1;
        next_code[bits] = code;
    }

    let mut table = [0u16; 128];
    for (sym, &len_u8) in cl_lengths.iter().enumerate() {
        let len = len_u8 as usize;
        if len == 0 {
            continue;
        }
        let canonical = next_code[len];
        next_code[len] += 1;
        let rev = (canonical.reverse_bits() >> (16 - len)) as usize;
        let step = 1usize << len;
        let entry = ((len as u16) << 8) | (sym as u16);
        let mut idx = rev;
        while idx < 128 {
            table[idx] = entry;
            idx += step;
        }
    }
    Ok(table)
}

#[inline(always)]
fn decode_cl_stack(table: &[u16; 128], reader: &mut BitReader<'_>) -> Result<u8, ()> {
    if reader.bits < 7 {
        reader.refill();
    }
    let entry = table[(reader.buf & 0x7F) as usize];
    if entry == 0 {
        return Err(());
    }
    let len = u32::from(entry >> 8);
    if reader.bits < len {
        return Err(());
    }
    reader.buf >>= len;
    reader.bits -= len;
    Ok((entry & 0xFF) as u8)
}

#[inline]
fn validate_huffman_kraft(lengths: &[u8], require_complete: bool, allow_empty: bool) -> bool {
    let mut bl_count = [0u16; MAX_BITS + 1];
    let mut non_zero = 0usize;
    for &len in lengths {
        let l = len as usize;
        if l > MAX_BITS {
            return false;
        }
        if l > 0 {
            bl_count[l] += 1;
            non_zero += 1;
        }
    }
    if non_zero == 0 {
        return allow_empty;
    }
    let mut left = 1i32;
    for bits in 1..=MAX_BITS {
        left <<= 1;
        left -= bl_count[bits] as i32;
        if left < 0 {
            return false;
        }
    }
    !require_complete || left == 0
}

fn read_dynamic_lengths(
    reader: &mut BitReader<'_>,
    lengths: &mut [u8; 320],
    require_complete_litlen: bool,
) -> Result<(usize, usize), ()> {
    let hlit = reader.read_bits(5)? as usize + 257;
    if hlit > 286 {
        return Err(());
    }
    let hdist = reader.read_bits(5)? as usize + 1;
    let hclen = reader.read_bits(4)? as usize + 4;

    let mut cl_lengths = [0u8; 19];
    for &cl_idx in CODELEN_ORDER.iter().take(hclen) {
        cl_lengths[cl_idx] = reader.read_bits(3)? as u8;
    }
    let cl_table = build_cl_table_stack(&cl_lengths)?;

    let total = hlit + hdist;
    let mut i = 0usize;
    while i < total {
        let sym = decode_cl_stack(&cl_table, reader)?;
        match sym {
            0..=15 => {
                lengths[i] = sym;
                i += 1;
            }
            16 => {
                if i == 0 {
                    return Err(());
                }
                let prev = lengths[i - 1];
                let rep = reader.read_bits(2)? as usize + 3;
                if i + rep > total {
                    return Err(());
                }
                lengths[i..i + rep].fill(prev);
                i += rep;
            }
            17 => {
                let rep = reader.read_bits(3)? as usize + 3;
                if i + rep > total {
                    return Err(());
                }
                lengths[i..i + rep].fill(0);
                i += rep;
            }
            18 => {
                let rep = reader.read_bits(7)? as usize + 11;
                if i + rep > total {
                    return Err(());
                }
                lengths[i..i + rep].fill(0);
                i += rep;
            }
            _ => return Err(()),
        }
    }

    if lengths[256] == 0 {
        return Err(());
    }
    if !validate_huffman_kraft(&lengths[..hlit], require_complete_litlen, false) {
        return Err(());
    }
    if !validate_huffman_kraft(&lengths[hlit..total], false, true) {
        return Err(());
    }
    Ok((hlit, total))
}

fn read_dynamic_tables(reader: &mut BitReader<'_>) -> Result<(LitLenTable, HuffmanTable), ()> {
    let mut lengths = [0u8; 320];
    let (hlit, total) = read_dynamic_lengths(reader, &mut lengths, false)?;
    let litlen = LitLenTable::build(&lengths[..hlit], false)?;
    let dist = HuffmanTable::build(&lengths[hlit..total], false)?;
    Ok((litlen, dist))
}

/// Fast bit-level precheck + stack-validated dynamic header + trial decode for candidate `BTYPE=10` block start.
fn verify_dynamic_block_candidate(deflate_data: &[u8], bit_pos: usize) -> bool {
    let mut reader = BitReader::new_at_bit(deflate_data, bit_pos);
    let Ok(header) = reader.read_bits(3) else {
        return false;
    };
    if header != 0b100 {
        return false;
    }

    let mut lengths = [0u8; 320];
    let Ok((hlit, total)) = read_dynamic_lengths(&mut reader, &mut lengths, true) else {
        return false;
    };
    let Ok(litlen) = LitLenTable::build(&lengths[..hlit], true) else {
        return false;
    };
    let Ok(dist) = HuffmanTable::build(&lengths[hlit..total], false) else {
        return false;
    };

    let mut emitted = 0usize;
    loop {
        if emitted >= RAPID_TRIAL_VERIFY_BYTES {
            return true;
        }
        let Ok(sym) = litlen.decode_single_safe(&mut reader) else {
            return false;
        };
        if sym < 256 {
            emitted += 1;
        } else if sym == 256 {
            let Ok(next_hdr) = reader.read_bits(3) else {
                return false;
            };
            let next_btype = next_hdr >> 1;
            if next_btype == 3 {
                return false;
            }
            if next_btype == 0 {
                let Ok(hdr_bytes) = reader.read_aligned_slice(4) else {
                    return false;
                };
                let len = u16::from_le_bytes([hdr_bytes[0], hdr_bytes[1]]);
                let nlen = u16::from_le_bytes([hdr_bytes[2], hdr_bytes[3]]);
                return len ^ nlen == 0xFFFF;
            }
            if next_btype == 2 {
                return read_dynamic_tables(&mut reader).is_ok();
            }
            return true;
        } else {
            let len_idx = (sym as usize).saturating_sub(257);
            if len_idx >= LEN_BASE.len() {
                return false;
            }
            let Ok(add_len) = reader.read_bits(LEN_EXTRA[len_idx] as u32) else {
                return false;
            };
            let match_len = LEN_BASE[len_idx] as usize + add_len as usize;

            let Ok(dsym) = dist.decode(&mut reader) else {
                return false;
            };
            let dist_idx = dsym as usize;
            if dist_idx >= DIST_BASE.len() {
                return false;
            }
            let Ok(add_dist) = reader.read_bits(DIST_EXTRA[dist_idx] as u32) else {
                return false;
            };
            let distance = DIST_BASE[dist_idx] as usize + add_dist as usize;
            if distance > emitted + DEFLATE_WINDOW_BYTES {
                return false;
            }
            emitted += match_len;
        }
    }
}

fn find_block_near_byte(
    deflate_data: &[u8],
    target_byte: usize,
    end_limit_byte: usize,
) -> Option<usize> {
    let search_end = (target_byte + RAPID_SEARCH_WINDOW_BYTES).min(end_limit_byte);
    for byte_idx in target_byte..search_end {
        let word = peek_u32_unaligned_le(deflate_data, byte_idx);
        for bit_in_byte in 0..8usize {
            let shifted = word >> bit_in_byte;
            if (shifted & 0x07) != 0b100 {
                continue;
            }
            if ((shifted >> 3) & 0x1F) > 29 || ((shifted >> 8) & 0x1F) > 29 {
                continue;
            }
            let bit_pos = byte_idx * 8 + bit_in_byte;
            if verify_dynamic_block_candidate(deflate_data, bit_pos) {
                return Some(bit_pos);
            }
        }
    }
    None
}

/// Finds sorted chunk start bit-offsets `[0, b_1, ..., b_k]` across a raw DEFLATE stream.
fn find_parallel_block_points(deflate_data: &[u8], target_chunks: usize) -> Vec<usize> {
    if deflate_data.len() < RAPID_MIN_DEFLATE_BYTES || target_chunks < 2 {
        return vec![0];
    }
    let chunk_count = target_chunks.max(2);
    let step = deflate_data.len() / chunk_count;
    if step < 128 * 1024 {
        return vec![0];
    }

    let targets: Vec<usize> = (1..chunk_count).map(|i| i * step).collect();
    let found: Vec<Option<usize>> = targets
        .par_iter()
        .enumerate()
        .map(|(idx, &target)| {
            let next_limit = if idx + 1 < targets.len() {
                targets[idx + 1]
            } else {
                deflate_data.len().saturating_sub(16 * 1024)
            };
            find_block_near_byte(deflate_data, target, next_limit)
        })
        .collect();

    let min_gap_bits = (step / 4).max(32 * 1024) * 8;
    let mut points = vec![0usize];
    for pt_opt in found {
        if let Some(pt) = pt_opt
            && pt > *points.last().unwrap() + min_gap_bits
        {
            points.push(pt);
        }
    }
    points
}

/// Wildcopy (`u128` 16-byte) + multiplicative broadcast RLE for concrete LZ77 matches.
#[inline(always)]
fn copy_match_u8_wild(out: &mut Vec<u8>, distance: usize, match_len: usize) {
    let cur_len = out.len();
    out.reserve(match_len + 16);
    unsafe {
        let base = out.as_mut_ptr();
        let mut dst = base.add(cur_len);
        let end = dst.add(match_len);

        if distance >= 16 {
            let mut src = base.add(cur_len - distance);
            while dst < end {
                let v = (src as *const u128).read_unaligned();
                (dst as *mut u128).write_unaligned(v);
                src = src.add(16);
                dst = dst.add(16);
            }
        } else if distance == 1 {
            let pat = u64::from(*base.add(cur_len - 1)).wrapping_mul(0x0101_0101_0101_0101u64);
            while dst < end {
                (dst as *mut u64).write_unaligned(pat);
                dst = dst.add(8);
            }
        } else if distance == 2 {
            let p2 = (base.add(cur_len - 2) as *const u16).read_unaligned();
            let pat = u64::from(p2).wrapping_mul(0x0001_0001_0001_0001u64);
            while dst < end {
                (dst as *mut u64).write_unaligned(pat);
                dst = dst.add(8);
            }
        } else if distance == 4 {
            let p4 = (base.add(cur_len - 4) as *const u32).read_unaligned();
            let pat = (u64::from(p4) << 32) | u64::from(p4);
            while dst < end {
                (dst as *mut u64).write_unaligned(pat);
                dst = dst.add(8);
            }
        } else if distance == 8 {
            let pat = (base.add(cur_len - 8) as *const u64).read_unaligned();
            while dst < end {
                (dst as *mut u64).write_unaligned(pat);
                dst = dst.add(8);
            }
        } else {
            let mut src = base.add(cur_len - distance);
            while dst < end {
                *dst = *src;
                src = src.add(1);
                dst = dst.add(1);
            }
        }
        out.set_len(cur_len + match_len);
    }
}

/// Wildcopy (`u128` 8-u16) + broadcast RLE for speculative `u16` LZ77 matches.
#[inline(always)]
fn copy_match_u16_wild(out: &mut Vec<u16>, distance: usize, match_len: usize) {
    let cur_len = out.len();
    out.reserve(match_len + 8);
    unsafe {
        let base = out.as_mut_ptr();
        let mut dst = base.add(cur_len);
        let end = dst.add(match_len);

        if distance >= 8 {
            let mut src = base.add(cur_len - distance);
            while dst < end {
                let v = (src as *const u128).read_unaligned();
                (dst as *mut u128).write_unaligned(v);
                src = src.add(8);
                dst = dst.add(8);
            }
        } else if distance == 1 {
            let v16 = *base.add(cur_len - 1);
            let pat = u64::from(v16).wrapping_mul(0x0001_0001_0001_0001u64);
            while dst < end {
                (dst as *mut u64).write_unaligned(pat);
                dst = dst.add(4);
            }
        } else {
            let mut src = base.add(cur_len - distance);
            while dst < end {
                *dst = *src;
                src = src.add(1);
                dst = dst.add(1);
            }
        }
        out.set_len(cur_len + match_len);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChunkDecodeError {
    Corrupt,
    BudgetExceeded,
    Canceled,
}

impl ChunkDecodeError {
    fn map_io(self) -> io::Error {
        match self {
            Self::Canceled => io::Error::new(io::ErrorKind::Interrupted, "Operation canceled"),
            Self::BudgetExceeded => io::Error::other("Speculative DEFLATE byte budget exceeded"),
            Self::Corrupt => io::Error::new(
                io::ErrorKind::InvalidData,
                "RapidGzipReader speculative DEFLATE decode failed",
            ),
        }
    }
}

impl From<()> for ChunkDecodeError {
    fn from(_: ()) -> Self {
        Self::Corrupt
    }
}

struct ChunkDecodeOutput<T> {
    payload: T,
    end_pos: usize,
    hit_bfinal: bool,
}

#[inline(always)]
fn check_decode_limits(
    out_len: usize,
    max_out_bytes: usize,
    cancel: &AtomicBool,
) -> Result<(), ChunkDecodeError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ChunkDecodeError::Canceled);
    }
    if out_len > max_out_bytes {
        return Err(ChunkDecodeError::BudgetExceeded);
    }
    Ok(())
}

fn decode_concrete_from_reader(
    reader: &mut BitReader<'_>,
    stop_bit_opt: Option<usize>,
    out: &mut Vec<u8>,
    max_out_bytes: usize,
    cancel: &AtomicBool,
) -> Result<(usize, bool), ChunkDecodeError> {
    let fast_limit = reader.data.len().saturating_sub(16);

    loop {
        check_decode_limits(out.len(), max_out_bytes, cancel)?;
        if let Some(stop_bit) = stop_bit_opt {
            let pos = reader.current_bit_pos();
            if pos == stop_bit {
                return Ok((pos, false));
            }
            if pos > stop_bit {
                return Err(ChunkDecodeError::Corrupt);
            }
        }

        let hdr = reader.read_bits(3)?;
        let bfinal = (hdr & 1) != 0;
        let btype = hdr >> 1;

        match btype {
            0 => {
                let len_bytes = reader.read_aligned_slice(4)?;
                let len = u16::from_le_bytes([len_bytes[0], len_bytes[1]]);
                let nlen = u16::from_le_bytes([len_bytes[2], len_bytes[3]]);
                if len ^ nlen != 0xFFFF {
                    return Err(ChunkDecodeError::Corrupt);
                }
                check_decode_limits(
                    out.len().saturating_add(len as usize),
                    max_out_bytes,
                    cancel,
                )?;
                let raw = reader.read_aligned_slice(len as usize)?;
                out.extend_from_slice(raw);
            }
            1 | 2 => {
                let owned_dyn;
                let (litlen, dist) = if btype == 1 {
                    let (fl, fd) = fixed_tables();
                    (fl, fd)
                } else {
                    owned_dyn = read_dynamic_tables(reader)?;
                    (&owned_dyn.0, &owned_dyn.1)
                };

                // Fast loop: 0 refill branches, double-literal 11-bit LUT, wildcopy LZ77.
                let mut hit_eob = false;
                let mut iter_count = 0u32;
                while reader.byte_pos < fast_limit {
                    iter_count = iter_count.wrapping_add(1);
                    if (iter_count & 0x3FFF) == 0 {
                        check_decode_limits(out.len(), max_out_bytes, cancel)?;
                    }
                    reader.refill_fast();
                    let entry = litlen.primary_packed[(reader.buf & LITLEN_PRIMARY_MASK) as usize];
                    if (entry & 0x4000_0000) != 0 {
                        let total_len = (entry >> 16) & 0xFF;
                        out.push(entry as u8);
                        out.push((entry >> 8) as u8);
                        reader.buf >>= total_len;
                        reader.bits -= total_len;
                        continue;
                    }

                    let sym = if (entry & 0x8000_0000) == 0 {
                        if entry == 0 {
                            return Err(ChunkDecodeError::Corrupt);
                        }
                        let len = entry >> 16;
                        reader.buf >>= len;
                        reader.bits -= len;
                        (entry & 0xFFFF) as u16
                    } else {
                        litlen.decode_subtable_fast(reader, entry)?
                    };

                    if sym < 256 {
                        out.push(sym as u8);
                    } else if sym == 256 {
                        hit_eob = true;
                        break;
                    } else {
                        let len_idx = (sym as usize).saturating_sub(257);
                        if len_idx >= LEN_BASE.len() {
                            return Err(ChunkDecodeError::Corrupt);
                        }
                        let add_len = reader.read_bits_unchecked(LEN_EXTRA[len_idx] as u32);
                        let match_len = LEN_BASE[len_idx] as usize + add_len as usize;

                        let dsym = dist.decode_fast(reader)?;
                        let dist_idx = dsym as usize;
                        if dist_idx >= DIST_BASE.len() {
                            return Err(ChunkDecodeError::Corrupt);
                        }
                        let add_dist = reader.read_bits_unchecked(DIST_EXTRA[dist_idx] as u32);
                        let distance = DIST_BASE[dist_idx] as usize + add_dist as usize;
                        if distance > out.len() {
                            return Err(ChunkDecodeError::Corrupt);
                        }
                        check_decode_limits(
                            out.len().saturating_add(match_len),
                            max_out_bytes,
                            cancel,
                        )?;
                        copy_match_u8_wild(out, distance, match_len);
                    }
                }

                // Tail slow path: exact bit bounds near end of stream.
                if !hit_eob {
                    let mut slow_iter = 0u32;
                    loop {
                        slow_iter = slow_iter.wrapping_add(1);
                        if (slow_iter & 0xFFF) == 0 {
                            check_decode_limits(out.len(), max_out_bytes, cancel)?;
                        }
                        let sym = litlen.decode_single_safe(reader)?;
                        if sym < 256 {
                            out.push(sym as u8);
                        } else if sym == 256 {
                            break;
                        } else {
                            let len_idx = (sym as usize).saturating_sub(257);
                            if len_idx >= LEN_BASE.len() {
                                return Err(ChunkDecodeError::Corrupt);
                            }
                            let add_len = reader.read_bits(LEN_EXTRA[len_idx] as u32)?;
                            let match_len = LEN_BASE[len_idx] as usize + add_len as usize;

                            let dsym = dist.decode(reader)?;
                            let dist_idx = dsym as usize;
                            if dist_idx >= DIST_BASE.len() {
                                return Err(ChunkDecodeError::Corrupt);
                            }
                            let add_dist = reader.read_bits(DIST_EXTRA[dist_idx] as u32)?;
                            let distance = DIST_BASE[dist_idx] as usize + add_dist as usize;
                            if distance > out.len() {
                                return Err(ChunkDecodeError::Corrupt);
                            }
                            check_decode_limits(
                                out.len().saturating_add(match_len),
                                max_out_bytes,
                                cancel,
                            )?;
                            copy_match_u8_wild(out, distance, match_len);
                        }
                    }
                }
            }
            _ => return Err(ChunkDecodeError::Corrupt),
        }

        if bfinal {
            reader.align_to_byte();
            return Ok((reader.current_bit_pos() / 8, true));
        }
    }
}

fn decode_concrete_chunk(
    deflate_data: &[u8],
    start_bit: usize,
    stop_bit_opt: Option<usize>,
    max_out_bytes: usize,
    cancel: &AtomicBool,
) -> Result<ChunkDecodeOutput<Vec<u8>>, ChunkDecodeError> {
    let mut reader = BitReader::new_at_bit(deflate_data, start_bit);
    let est_cap = match stop_bit_opt {
        Some(stop_bit) => ((stop_bit - start_bit) / 8)
            .saturating_mul(3)
            .max(64 * 1024),
        None => ((deflate_data.len() - start_bit / 8) * 3).max(64 * 1024),
    };
    let mut out = Vec::with_capacity(est_cap.min(max_out_bytes).min(16 * 1024 * 1024));
    let (end_pos, hit_bfinal) =
        decode_concrete_from_reader(&mut reader, stop_bit_opt, &mut out, max_out_bytes, cancel)?;
    Ok(ChunkDecodeOutput {
        payload: out,
        end_pos,
        hit_bfinal,
    })
}

struct SpeculativeChunk {
    prefix_u16: Vec<u16>,
    suffix_u8: Vec<u8>,
    suffix_seed_len: usize,
}

impl SpeculativeChunk {
    fn suffix_concrete(&self) -> &[u8] {
        &self.suffix_u8[self.suffix_seed_len..]
    }

    fn total_len(&self) -> usize {
        self.prefix_u16.len() + self.suffix_concrete().len()
    }
}

/// Stage 1 speculative decode for chunk `i > 0`: decodes `u16` (`0x8000 | win_idx`) only until
/// all window placeholders fall behind the 32 KiB sliding history, then switches early into the
/// pure `u8` branchless double-literal + wildcopy kernel for the rest of the chunk.
fn decode_speculative_chunk(
    deflate_data: &[u8],
    start_bit: usize,
    stop_bit_opt: Option<usize>,
    max_out_bytes: usize,
    cancel: &AtomicBool,
) -> Result<ChunkDecodeOutput<SpeculativeChunk>, ChunkDecodeError> {
    let mut reader = BitReader::new_at_bit(deflate_data, start_bit);
    let fast_limit = deflate_data.len().saturating_sub(16);
    let est_cap = match stop_bit_opt {
        Some(stop_bit) => ((stop_bit - start_bit) / 8)
            .saturating_mul(3)
            .max(64 * 1024),
        None => ((deflate_data.len() - start_bit / 8) * 3).max(64 * 1024),
    };
    let mut out = Vec::with_capacity(est_cap.min(max_out_bytes).min(16 * 1024 * 1024));
    let mut last_unknown_idx: Option<usize> = None;

    loop {
        check_decode_limits(out.len(), max_out_bytes, cancel)?;
        if let Some(stop_bit) = stop_bit_opt {
            let pos = reader.current_bit_pos();
            if pos == stop_bit {
                return Ok(ChunkDecodeOutput {
                    payload: SpeculativeChunk {
                        prefix_u16: out,
                        suffix_u8: Vec::new(),
                        suffix_seed_len: 0,
                    },
                    end_pos: pos,
                    hit_bfinal: false,
                });
            }
            if pos > stop_bit {
                return Err(ChunkDecodeError::Corrupt);
            }
        }

        // Once the last unknown window placeholder is > 32 KiB back, switch early to the u8 kernel.
        if out.len() >= DEFLATE_WINDOW_BYTES
            && last_unknown_idx.is_none_or(|u| u + DEFLATE_WINDOW_BYTES < out.len())
        {
            let seed_start = out.len() - DEFLATE_WINDOW_BYTES;
            let mut suffix_u8 = Vec::with_capacity(DEFLATE_WINDOW_BYTES + 64 * 1024);
            for &sym in &out[seed_start..] {
                debug_assert!(sym < 256);
                suffix_u8.push(sym as u8);
            }
            let remaining_budget = max_out_bytes
                .saturating_sub(out.len())
                .saturating_add(DEFLATE_WINDOW_BYTES);
            let (end_pos, hit_bfinal) = decode_concrete_from_reader(
                &mut reader,
                stop_bit_opt,
                &mut suffix_u8,
                remaining_budget,
                cancel,
            )?;
            return Ok(ChunkDecodeOutput {
                payload: SpeculativeChunk {
                    prefix_u16: out,
                    suffix_u8,
                    suffix_seed_len: DEFLATE_WINDOW_BYTES,
                },
                end_pos,
                hit_bfinal,
            });
        }

        let hdr = reader.read_bits(3)?;
        let bfinal = (hdr & 1) != 0;
        let btype = hdr >> 1;

        match btype {
            0 => {
                let len_bytes = reader.read_aligned_slice(4)?;
                let len = u16::from_le_bytes([len_bytes[0], len_bytes[1]]);
                let nlen = u16::from_le_bytes([len_bytes[2], len_bytes[3]]);
                if len ^ nlen != 0xFFFF {
                    return Err(ChunkDecodeError::Corrupt);
                }
                check_decode_limits(
                    out.len().saturating_add(len as usize),
                    max_out_bytes,
                    cancel,
                )?;
                let raw = reader.read_aligned_slice(len as usize)?;
                out.reserve(raw.len());
                for &b in raw {
                    out.push(b as u16);
                }
            }
            1 | 2 => {
                let owned_dyn;
                let (litlen, dist) = if btype == 1 {
                    let (fl, fd) = fixed_tables();
                    (fl, fd)
                } else {
                    owned_dyn = read_dynamic_tables(&mut reader)?;
                    (&owned_dyn.0, &owned_dyn.1)
                };

                let mut hit_eob = false;
                let mut iter_count = 0u32;
                while reader.byte_pos < fast_limit {
                    iter_count = iter_count.wrapping_add(1);
                    if (iter_count & 0x3FFF) == 0 {
                        check_decode_limits(out.len(), max_out_bytes, cancel)?;
                    }
                    reader.refill_fast();
                    let entry = litlen.primary_packed[(reader.buf & LITLEN_PRIMARY_MASK) as usize];
                    if (entry & 0x4000_0000) != 0 {
                        let total_len = (entry >> 16) & 0xFF;
                        out.push((entry & 0xFF) as u16);
                        out.push(((entry >> 8) & 0xFF) as u16);
                        reader.buf >>= total_len;
                        reader.bits -= total_len;
                        continue;
                    }

                    let sym = if (entry & 0x8000_0000) == 0 {
                        if entry == 0 {
                            return Err(ChunkDecodeError::Corrupt);
                        }
                        let len = entry >> 16;
                        reader.buf >>= len;
                        reader.bits -= len;
                        (entry & 0xFFFF) as u16
                    } else {
                        litlen.decode_subtable_fast(&mut reader, entry)?
                    };

                    if sym < 256 {
                        out.push(sym);
                    } else if sym == 256 {
                        hit_eob = true;
                        break;
                    } else {
                        let len_idx = (sym as usize).saturating_sub(257);
                        if len_idx >= LEN_BASE.len() {
                            return Err(ChunkDecodeError::Corrupt);
                        }
                        let add_len = reader.read_bits_unchecked(LEN_EXTRA[len_idx] as u32);
                        let match_len = LEN_BASE[len_idx] as usize + add_len as usize;

                        let dsym = dist.decode_fast(&mut reader)?;
                        let dist_idx = dsym as usize;
                        if dist_idx >= DIST_BASE.len() {
                            return Err(ChunkDecodeError::Corrupt);
                        }
                        let add_dist = reader.read_bits_unchecked(DIST_EXTRA[dist_idx] as u32);
                        let distance = DIST_BASE[dist_idx] as usize + add_dist as usize;
                        if distance > out.len() + DEFLATE_WINDOW_BYTES {
                            return Err(ChunkDecodeError::Corrupt);
                        }
                        check_decode_limits(
                            out.len().saturating_add(match_len),
                            max_out_bytes,
                            cancel,
                        )?;

                        let mut rem = match_len;
                        if distance > out.len() {
                            let unknown_back = distance - out.len();
                            let win_start = DEFLATE_WINDOW_BYTES - unknown_back;
                            let take_from_win = rem.min(unknown_back);
                            for offset in 0..take_from_win {
                                out.push(0x8000 | ((win_start + offset) as u16));
                            }
                            last_unknown_idx = Some(out.len() - 1);
                            rem -= take_from_win;
                        } else if last_unknown_idx.is_some_and(|u| out.len() - distance <= u) {
                            last_unknown_idx = Some(out.len() + rem - 1);
                        }
                        if rem > 0 {
                            copy_match_u16_wild(&mut out, distance, rem);
                        }
                    }
                }

                if !hit_eob {
                    let mut slow_iter = 0u32;
                    loop {
                        slow_iter = slow_iter.wrapping_add(1);
                        if (slow_iter & 0xFFF) == 0 {
                            check_decode_limits(out.len(), max_out_bytes, cancel)?;
                        }
                        let sym = litlen.decode_single_safe(&mut reader)?;
                        if sym < 256 {
                            out.push(sym);
                        } else if sym == 256 {
                            break;
                        } else {
                            let len_idx = (sym as usize).saturating_sub(257);
                            if len_idx >= LEN_BASE.len() {
                                return Err(ChunkDecodeError::Corrupt);
                            }
                            let add_len = reader.read_bits(LEN_EXTRA[len_idx] as u32)?;
                            let match_len = LEN_BASE[len_idx] as usize + add_len as usize;

                            let dsym = dist.decode(&mut reader)?;
                            let dist_idx = dsym as usize;
                            if dist_idx >= DIST_BASE.len() {
                                return Err(ChunkDecodeError::Corrupt);
                            }
                            let add_dist = reader.read_bits(DIST_EXTRA[dist_idx] as u32)?;
                            let distance = DIST_BASE[dist_idx] as usize + add_dist as usize;
                            if distance > out.len() + DEFLATE_WINDOW_BYTES {
                                return Err(ChunkDecodeError::Corrupt);
                            }
                            check_decode_limits(
                                out.len().saturating_add(match_len),
                                max_out_bytes,
                                cancel,
                            )?;

                            let mut rem = match_len;
                            if distance > out.len() {
                                let unknown_back = distance - out.len();
                                let win_start = DEFLATE_WINDOW_BYTES - unknown_back;
                                let take_from_win = rem.min(unknown_back);
                                for offset in 0..take_from_win {
                                    out.push(0x8000 | ((win_start + offset) as u16));
                                }
                                last_unknown_idx = Some(out.len() - 1);
                                rem -= take_from_win;
                            } else if last_unknown_idx.is_some_and(|u| out.len() - distance <= u) {
                                last_unknown_idx = Some(out.len() + rem - 1);
                            }
                            if rem > 0 {
                                copy_match_u16_wild(&mut out, distance, rem);
                            }
                        }
                    }
                }
            }
            _ => return Err(ChunkDecodeError::Corrupt),
        }

        if bfinal {
            reader.align_to_byte();
            return Ok(ChunkDecodeOutput {
                payload: SpeculativeChunk {
                    prefix_u16: out,
                    suffix_u8: Vec::new(),
                    suffix_seed_len: 0,
                },
                end_pos: reader.current_bit_pos() / 8,
                hit_bfinal: true,
            });
        }
    }
}

#[derive(Clone, Copy)]
struct WindowRing {
    buf: [u8; DEFLATE_WINDOW_BYTES],
}

impl WindowRing {
    fn zeroed() -> Self {
        Self {
            buf: [0u8; DEFLATE_WINDOW_BYTES],
        }
    }

    fn advance_concrete(&mut self, data: &[u8]) {
        if data.len() >= DEFLATE_WINDOW_BYTES {
            self.buf
                .copy_from_slice(&data[data.len() - DEFLATE_WINDOW_BYTES..]);
        } else if !data.is_empty() {
            let keep = DEFLATE_WINDOW_BYTES - data.len();
            self.buf.copy_within(data.len().., 0);
            self.buf[keep..].copy_from_slice(data);
        }
    }

    fn advance_speculative(&mut self, spec: &[u16]) {
        let mut next = [0u8; DEFLATE_WINDOW_BYTES];
        if spec.len() >= DEFLATE_WINDOW_BYTES {
            let tail = &spec[spec.len() - DEFLATE_WINDOW_BYTES..];
            for (dst, &sym) in next.iter_mut().zip(tail.iter()) {
                *dst = if sym < 256 {
                    sym as u8
                } else {
                    self.buf[(sym & 0x7FFF) as usize]
                };
            }
        } else {
            let keep = DEFLATE_WINDOW_BYTES - spec.len();
            next[..keep].copy_from_slice(&self.buf[spec.len()..]);
            for (dst, &sym) in next[keep..].iter_mut().zip(spec.iter()) {
                *dst = if sym < 256 {
                    sym as u8
                } else {
                    self.buf[(sym & 0x7FFF) as usize]
                };
            }
        }
        self.buf = next;
    }

    fn advance_speculative_chunk(&mut self, chunk: &SpeculativeChunk) {
        let suffix = chunk.suffix_concrete();
        if suffix.len() >= DEFLATE_WINDOW_BYTES {
            self.advance_concrete(suffix);
        } else {
            self.advance_speculative(&chunk.prefix_u16);
            self.advance_concrete(suffix);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn resolve_speculative_avx2(spec: &[u16], win: &[u8; DEFLATE_WINDOW_BYTES], out: &mut [u8]) {
    use std::arch::x86_64::*;

    let mut i = 0usize;
    let n = spec.len();
    let spec_ptr = spec.as_ptr();
    let out_ptr = out.as_mut_ptr();

    while i + 16 <= n {
        let v = unsafe { _mm256_loadu_si256(spec_ptr.add(i) as *const __m256i) };
        // Sign bit of each u16 sits at odd bytes -> bitmask 0xAAAA_AAAA tests placeholder presence.
        let sign_mask = _mm256_movemask_epi8(v) as u32;
        if (sign_mask & 0xAAAA_AAAA) == 0 {
            let packed = _mm256_packus_epi16(v, v);
            let ordered = _mm256_permute4x64_epi64(packed, 0xD8);
            let low = _mm256_castsi256_si128(ordered);
            unsafe { _mm_storeu_si128(out_ptr.add(i) as *mut __m128i, low) };
        } else {
            for k in 0..16 {
                let sym = spec[i + k];
                out[i + k] = if sym < 256 {
                    sym as u8
                } else {
                    win[(sym & 0x7FFF) as usize]
                };
            }
        }
        i += 16;
    }

    while i < n {
        let sym = spec[i];
        out[i] = if sym < 256 {
            sym as u8
        } else {
            win[(sym & 0x7FFF) as usize]
        };
        i += 1;
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn resolve_speculative_neon(spec: &[u16], win: &[u8; DEFLATE_WINDOW_BYTES], out: &mut [u8]) {
    use std::arch::aarch64::*;

    let mut i = 0usize;
    let n = spec.len();
    let spec_ptr = spec.as_ptr();
    let out_ptr = out.as_mut_ptr();

    while i + 8 <= n {
        let v = unsafe { vld1q_u16(spec_ptr.add(i)) };
        if vmaxvq_u16(v) < 256 {
            let packed = vmovn_u16(v);
            unsafe { vst1_u8(out_ptr.add(i), packed) };
        } else {
            for k in 0..8 {
                let sym = spec[i + k];
                out[i + k] = if sym < 256 {
                    sym as u8
                } else {
                    win[(sym & 0x7FFF) as usize]
                };
            }
        }
        i += 8;
    }

    while i < n {
        let sym = spec[i];
        out[i] = if sym < 256 {
            sym as u8
        } else {
            win[(sym & 0x7FFF) as usize]
        };
        i += 1;
    }
}

fn resolve_speculative_into(spec: &[u16], initial_win: &WindowRing, out: &mut [u8]) {
    debug_assert_eq!(spec.len(), out.len());
    #[cfg(target_arch = "x86_64")]
    if std::is_x86_feature_detected!("avx2") && spec.len() >= 64 {
        unsafe {
            resolve_speculative_avx2(spec, &initial_win.buf, out);
        }
        return;
    }
    #[cfg(target_arch = "aarch64")]
    if spec.len() >= 32 {
        unsafe {
            resolve_speculative_neon(spec, &initial_win.buf, out);
        }
        return;
    }

    let win = &initial_win.buf;
    for (dst, &sym) in out.iter_mut().zip(spec.iter()) {
        *dst = if sym < 256 {
            sym as u8
        } else {
            win[(sym & 0x7FFF) as usize]
        };
    }
}

fn resolve_speculative_chunk_into(
    chunk: &SpeculativeChunk,
    initial_win: &WindowRing,
    out: &mut [u8],
) {
    debug_assert_eq!(chunk.total_len(), out.len());
    let pre_len = chunk.prefix_u16.len();
    resolve_speculative_into(&chunk.prefix_u16, initial_win, &mut out[..pre_len]);
    out[pre_len..].copy_from_slice(chunk.suffix_concrete());
}

enum DecodedWaveChunk {
    Concrete(Vec<u8>),
    Speculative(SpeculativeChunk),
}

impl DecodedWaveChunk {
    fn len(&self) -> usize {
        match self {
            Self::Concrete(v) => v.len(),
            Self::Speculative(s) => s.total_len(),
        }
    }
}

/// Parses RFC 1952 single-member header starting at `offset` -> `deflate_start`.
fn parse_gzip_member_header(data: &[u8], offset: usize) -> Option<usize> {
    if data.len().saturating_sub(offset) < 18 {
        return None;
    }
    if data[offset] != 0x1F || data[offset + 1] != 0x8B || data[offset + 2] != 0x08 {
        return None;
    }
    let flg = data[offset + 3];
    if flg & 0xE0 != 0 {
        return None;
    }
    let mut pos = offset + 10;
    if flg & 0x04 != 0 {
        if pos + 2 > data.len() {
            return None;
        }
        let xlen = u16::from_le_bytes([data[pos], data[pos + 1]]) as usize;
        pos = pos.checked_add(2 + xlen)?;
    }
    if flg & 0x08 != 0 {
        let nul = memchr::memchr(0, data.get(pos..)?)?;
        pos = pos.checked_add(nul + 1)?;
    }
    if flg & 0x10 != 0 {
        let nul = memchr::memchr(0, data.get(pos..)?)?;
        pos = pos.checked_add(nul + 1)?;
    }
    if flg & 0x02 != 0 {
        pos = pos.checked_add(2)?;
    }
    if pos + 8 > data.len() {
        return None;
    }
    Some(pos)
}

fn prepare_deflate_chunks(
    deflate_data: &[u8],
    threads: usize,
) -> Option<Vec<(usize, Option<usize>)>> {
    if deflate_data.len() < RAPID_MIN_DEFLATE_BYTES || threads <= 1 {
        return None;
    }
    let first_hdr = deflate_data[0] & 0b111;
    if first_hdr == 0b011 || first_hdr == 0b001 {
        return None;
    }
    let max_chunks = (deflate_data.len() / RAPID_MIN_CHUNK_BYTES).max(1);
    let target_chunks = (deflate_data.len() / RAPID_TARGET_CHUNK_BYTES)
        .max(threads.min(max_chunks))
        .min(max_chunks)
        .min(512);
    if max_chunks < 2 || target_chunks < 2 {
        return None;
    }
    let points = find_parallel_block_points(deflate_data, target_chunks);
    if points.len() < 2 {
        return None;
    }
    let mut ranges = Vec::with_capacity(points.len());
    for i in 0..points.len() {
        let start_bit = points[i];
        let stop_bit = points.get(i + 1).copied();
        ranges.push((start_bit, stop_bit));
    }
    Some(ranges)
}

enum RapidWaveError {
    Fallback,
    Io(io::Error),
}

struct Stage1WaveResult {
    chunks: Vec<DecodedWaveChunk>,
    deflate_end_byte: Option<usize>,
    chunks_consumed: usize,
}

fn per_chunk_byte_budget(wave_len: usize) -> usize {
    (RAPID_MAX_INFLIGHT_BYTES / wave_len.max(1))
        .clamp(RAPID_MIN_CHUNK_DECODED_BYTES, RAPID_MAX_CHUNK_DECODED_BYTES)
}

fn run_stage1_wave(
    deflate_data: &[u8],
    ranges: &[(usize, Option<usize>)],
    is_first_global: bool,
    max_chunk_bytes: usize,
    cancel: &AtomicBool,
) -> Result<Stage1WaveResult, ChunkDecodeError> {
    let raw_results: Vec<Result<ChunkDecodeOutput<DecodedWaveChunk>, ChunkDecodeError>> = ranges
        .par_iter()
        .enumerate()
        .map(|(local_idx, &(start_bit, stop_bit))| {
            if cancel.load(Ordering::Relaxed) {
                return Err(ChunkDecodeError::Canceled);
            }
            if is_first_global && local_idx == 0 {
                decode_concrete_chunk(deflate_data, start_bit, stop_bit, max_chunk_bytes, cancel)
                    .map(|out| ChunkDecodeOutput {
                        payload: DecodedWaveChunk::Concrete(out.payload),
                        end_pos: out.end_pos,
                        hit_bfinal: out.hit_bfinal,
                    })
            } else {
                decode_speculative_chunk(deflate_data, start_bit, stop_bit, max_chunk_bytes, cancel)
                    .map(|out| ChunkDecodeOutput {
                        payload: DecodedWaveChunk::Speculative(out.payload),
                        end_pos: out.end_pos,
                        hit_bfinal: out.hit_bfinal,
                    })
            }
        })
        .collect();

    let mut chunks = Vec::with_capacity(raw_results.len());
    let mut deflate_end_byte = None;
    let mut chunks_consumed = raw_results.len();
    for (idx, item_res) in raw_results.into_iter().enumerate() {
        let item = item_res?;
        chunks.push(item.payload);
        if item.hit_bfinal {
            deflate_end_byte = Some(item.end_pos);
            chunks_consumed = idx + 1;
            break;
        }
    }
    Ok(Stage1WaveResult {
        chunks,
        deflate_end_byte,
        chunks_consumed,
    })
}

fn next_adaptive_wave_size(current: usize, observed_wave_bytes: usize, max_chunks: usize) -> usize {
    if observed_wave_bytes > RAPID_MAX_INFLIGHT_BYTES / 2 {
        (current / 2).max(2)
    } else if observed_wave_bytes < RAPID_MAX_INFLIGHT_BYTES / 6 && current < max_chunks {
        (current * 2).min(max_chunks)
    } else {
        current
    }
}

struct RapidWaveDecoder<'a> {
    deflate_data: &'a [u8],
    ranges: Vec<(usize, Option<usize>)>,
    cursor: usize,
    wave_size: usize,
    max_wave_size: usize,
    window: WindowRing,
    deflate_end_byte: Option<usize>,
}

impl<'a> RapidWaveDecoder<'a> {
    fn new(deflate_data: &'a [u8], threads: usize) -> Option<Self> {
        let ranges = prepare_deflate_chunks(deflate_data, threads)?;
        let max_wave_size = threads.clamp(2, RAPID_MAX_WAVE_CHUNKS);
        Some(Self {
            deflate_data,
            ranges,
            cursor: 0,
            wave_size: max_wave_size,
            max_wave_size,
            window: WindowRing::zeroed(),
            deflate_end_byte: None,
        })
    }

    /// Decodes the next wave under an explicit in-flight byte budget and resolves all speculative
    /// symbols into concrete `Vec<u8>`s alongside per-chunk CRCs computed in parallel across all cores.
    fn next_wave(
        &mut self,
        should_cancel: &mut impl FnMut() -> bool,
    ) -> Result<Option<Vec<(Vec<u8>, Crc32Hasher)>>, RapidWaveError> {
        if self.cursor >= self.ranges.len() {
            return Ok(None);
        }
        if should_cancel() {
            return Err(RapidWaveError::Io(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            )));
        }

        let end = (self.cursor + self.wave_size).min(self.ranges.len());
        let wave_ranges = &self.ranges[self.cursor..end];
        let is_first_global = self.cursor == 0;
        let max_chunk_bytes = per_chunk_byte_budget(wave_ranges.len());
        let cancel = AtomicBool::new(false);

        let stage1 = match run_stage1_wave(
            self.deflate_data,
            wave_ranges,
            is_first_global,
            max_chunk_bytes,
            &cancel,
        ) {
            Ok(v) => v,
            Err(ChunkDecodeError::Canceled) => {
                return Err(RapidWaveError::Io(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Operation canceled",
                )));
            }
            Err(ChunkDecodeError::Corrupt | ChunkDecodeError::BudgetExceeded) => {
                return Err(RapidWaveError::Fallback);
            }
        };

        if should_cancel() {
            return Err(RapidWaveError::Io(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            )));
        }

        if let Some(end_pos) = stage1.deflate_end_byte {
            self.deflate_end_byte = Some(end_pos);
            self.cursor = self.ranges.len();
        } else {
            self.cursor += stage1.chunks_consumed;
        }

        let mut wave_bytes = 0usize;
        let mut initial_wins = Vec::with_capacity(stage1.chunks.len());
        for chunk in &stage1.chunks {
            wave_bytes = wave_bytes.saturating_add(chunk.len());
            initial_wins.push(self.window);
            match chunk {
                DecodedWaveChunk::Concrete(bytes) => self.window.advance_concrete(bytes),
                DecodedWaveChunk::Speculative(spec) => self.window.advance_speculative_chunk(spec),
            }
        }
        if wave_bytes > RAPID_MAX_INFLIGHT_BYTES {
            return Err(RapidWaveError::Fallback);
        }

        let resolved: Vec<(Vec<u8>, Crc32Hasher)> = stage1
            .chunks
            .into_par_iter()
            .zip(initial_wins.into_par_iter())
            .map(|(chunk, win)| match chunk {
                DecodedWaveChunk::Concrete(bytes) => {
                    let mut h = Crc32Hasher::new();
                    h.update(&bytes);
                    (bytes, h)
                }
                DecodedWaveChunk::Speculative(spec) => {
                    let mut bytes = vec![0u8; spec.total_len()];
                    resolve_speculative_chunk_into(&spec, &win, &mut bytes);
                    let mut h = Crc32Hasher::new();
                    h.update(&bytes);
                    (bytes, h)
                }
            })
            .collect();

        self.wave_size = next_adaptive_wave_size(self.wave_size, wave_bytes, self.max_wave_size);
        Ok(Some(resolved))
    }
}

fn decode_all_crc_total(decoder: &mut RapidWaveDecoder<'_>) -> Result<(u64, u32), RapidWaveError> {
    let mut total_bytes = 0u64;
    let mut total_crc = Crc32Hasher::new();
    while let Some(wave) = decoder.next_wave(&mut || false)? {
        for (chunk_bytes, chunk_crc) in wave {
            total_bytes += chunk_bytes.len() as u64;
            total_crc.combine(&chunk_crc);
        }
    }
    Ok((total_bytes, total_crc.finalize()))
}

fn verify_gzip_member_trailer(
    mmap: &[u8],
    deflate_start: usize,
    deflate_end_byte: Option<usize>,
    member_bytes: u64,
    actual_crc: u32,
) -> io::Result<usize> {
    let Some(end_rel) = deflate_end_byte else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Incomplete DEFLATE stream in GZIP archive",
        ));
    };
    let trailer_start = deflate_start + end_rel;
    let member_end = trailer_start + 8;
    if member_end > mmap.len() {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "GZIP stream truncated before trailer",
        ));
    }
    let trailer = &mmap[trailer_start..member_end];
    let expected_crc = u32::from_le_bytes(trailer[..4].try_into().unwrap());
    let expected_isize = u32::from_le_bytes(trailer[4..8].try_into().unwrap());
    if actual_crc != expected_crc {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "GZIP CRC32 mismatch",
        ));
    }
    if (member_bytes & 0xffff_ffff) as u32 != expected_isize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "GZIP ISIZE mismatch",
        ));
    }
    Ok(member_end)
}

/// Tests an arbitrary single- or multi-member `.gz` stream via 2-stage speculative parallel Inflate.
pub(crate) fn try_test_external_gzip_rapid(mmap: &[u8]) -> Option<io::Result<u64>> {
    let threads = crate::archive::parallel_stream::parallel_decode_threads();
    let deflate_start = parse_gzip_member_header(mmap, 0)?;
    let deflate_slice = &mmap[deflate_start..mmap.len() - 8];
    let mut decoder = RapidWaveDecoder::new(deflate_slice, threads)?;

    let (mut total_bytes, actual_crc) = match decode_all_crc_total(&mut decoder) {
        Ok(res) => res,
        Err(RapidWaveError::Fallback) => return None,
        Err(RapidWaveError::Io(err)) => return Some(Err(err)),
    };

    let member_end = match verify_gzip_member_trailer(
        mmap,
        deflate_start,
        decoder.deflate_end_byte,
        total_bytes,
        actual_crc,
    ) {
        Ok(end) => end,
        Err(err) => return Some(Err(err)),
    };

    if member_end < mmap.len() {
        let mut tail = MultiGzDecoder::new(io::Cursor::new(&mmap[member_end..]));
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            match tail.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => total_bytes = total_bytes.saturating_add(n as u64),
                Err(err) => return Some(Err(err)),
            }
        }
    }

    Some(Ok(total_bytes))
}

/// Extracts an arbitrary single- or multi-member `.gz` stream to `destination` via 2-stage
/// speculative parallel Inflate overlapped with a byte-budgeted sequential disk writer thread.
pub(crate) fn try_extract_external_gzip_rapid(
    mmap: &[u8],
    destination: &Path,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<io::Result<u64>> {
    struct WriterByteBudget {
        queued_bytes: usize,
        closed: bool,
    }

    const WRITER_MAX_QUEUED_BYTES: usize = RAPID_MAX_INFLIGHT_BYTES / 2;

    let threads = crate::archive::parallel_stream::parallel_decode_threads();
    let deflate_start = parse_gzip_member_header(mmap, 0)?;
    let deflate_slice = &mmap[deflate_start..mmap.len() - 8];
    let mut decoder = RapidWaveDecoder::new(deflate_slice, threads)?;

    let first_wave = match decoder.next_wave(should_cancel) {
        Ok(Some(w)) => w,
        Ok(None) | Err(RapidWaveError::Fallback) => return None,
        Err(RapidWaveError::Io(err)) => return Some(Err(err)),
    };

    let out_file = match platform::create_output_file(destination, 0) {
        Ok(f) => f,
        Err(err) => return Some(Err(err)),
    };

    let budget = Arc::new((
        Mutex::new(WriterByteBudget {
            queued_bytes: 0,
            closed: false,
        }),
        Condvar::new(),
    ));
    let budget_worker = Arc::clone(&budget);
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let writer_handle = thread::spawn(move || -> io::Result<io::BufWriter<std::fs::File>> {
        let mut writer = io::BufWriter::with_capacity(4 * 1024 * 1024, out_file);
        while let Ok(buf) = rx.recv() {
            let len = buf.len();
            let write_res = writer.write_all(&buf);
            let (lock, cvar) = &*budget_worker;
            if let Ok(mut guard) = lock.lock() {
                guard.queued_bytes = guard.queued_bytes.saturating_sub(len);
                cvar.notify_one();
            }
            if let Err(err) = write_res {
                if let Ok(mut guard) = lock.lock() {
                    guard.closed = true;
                    cvar.notify_all();
                }
                return Err(err);
            }
        }
        Ok(writer)
    });

    let mut total_bytes = 0u64;
    let mut total_crc = Crc32Hasher::new();
    let mut run_res: Result<(), RapidWaveError> = Ok(());

    let mut submit_wave = |wave: Vec<(Vec<u8>, Crc32Hasher)>,
                           should_cancel: &mut dyn FnMut() -> bool|
     -> Result<(), RapidWaveError> {
        for (bytes, chunk_crc) in wave {
            let chunk_len = bytes.len();
            let (lock, cvar) = &*budget;
            let mut guard = lock
                .lock()
                .map_err(|_| RapidWaveError::Io(io::Error::other("GZIP writer budget poisoned")))?;
            while guard.queued_bytes > 0
                && guard.queued_bytes.saturating_add(chunk_len) > WRITER_MAX_QUEUED_BYTES
                && !guard.closed
            {
                if should_cancel() {
                    return Err(RapidWaveError::Io(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "Operation canceled",
                    )));
                }
                guard = cvar
                    .wait_timeout(guard, Duration::from_millis(12))
                    .map_err(|_| {
                        RapidWaveError::Io(io::Error::other("GZIP writer budget wait poisoned"))
                    })?
                    .0;
            }
            if guard.closed {
                return Err(RapidWaveError::Io(io::Error::other(
                    "GZIP writer thread terminated unexpectedly",
                )));
            }
            guard.queued_bytes = guard.queued_bytes.saturating_add(chunk_len);
            drop(guard);

            total_bytes += chunk_len as u64;
            total_crc.combine(&chunk_crc);
            if tx.send(bytes).is_err() {
                if let Ok(mut g) = lock.lock() {
                    g.queued_bytes = g.queued_bytes.saturating_sub(chunk_len);
                    cvar.notify_all();
                }
                return Err(RapidWaveError::Io(io::Error::other(
                    "GZIP writer thread terminated unexpectedly",
                )));
            }
        }
        Ok(())
    };

    if let Err(err) = submit_wave(first_wave, should_cancel) {
        run_res = Err(err);
    }
    while run_res.is_ok() {
        match decoder.next_wave(should_cancel) {
            Ok(Some(wave)) => {
                if let Err(err) = submit_wave(wave, should_cancel) {
                    run_res = Err(err);
                    break;
                }
            }
            Ok(None) => break,
            Err(err) => {
                run_res = Err(err);
                break;
            }
        }
    }

    drop(tx);
    let writer_res = writer_handle
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("GZIP writer thread panicked")));

    match (run_res, writer_res) {
        (Err(RapidWaveError::Fallback), _) => {
            let _ = std::fs::remove_file(destination);
            return None;
        }
        (Err(RapidWaveError::Io(err)), _) => {
            let _ = std::fs::remove_file(destination);
            return Some(Err(err));
        }
        (Ok(()), Err(err)) => {
            let _ = std::fs::remove_file(destination);
            return Some(Err(err));
        }
        (Ok(()), Ok(mut writer)) => {
            let member_end = match verify_gzip_member_trailer(
                mmap,
                deflate_start,
                decoder.deflate_end_byte,
                total_bytes,
                total_crc.finalize(),
            ) {
                Ok(end) => end,
                Err(err) => {
                    drop(writer);
                    let _ = std::fs::remove_file(destination);
                    return Some(Err(err));
                }
            };

            if member_end < mmap.len() {
                let mut tail = MultiGzDecoder::new(io::Cursor::new(&mmap[member_end..]));
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    if should_cancel() {
                        drop(writer);
                        let _ = std::fs::remove_file(destination);
                        return Some(Err(io::Error::new(
                            io::ErrorKind::Interrupted,
                            "Operation canceled",
                        )));
                    }
                    match tail.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Err(err) = writer.write_all(&buf[..n]) {
                                drop(writer);
                                let _ = std::fs::remove_file(destination);
                                return Some(Err(err));
                            }
                            total_bytes = total_bytes.saturating_add(n as u64);
                        }
                        Err(err) => {
                            drop(writer);
                            let _ = std::fs::remove_file(destination);
                            return Some(Err(err));
                        }
                    }
                }
            }

            if let Err(err) = writer.flush() {
                drop(writer);
                let _ = std::fs::remove_file(destination);
                return Some(Err(err));
            }
            Some(Ok(total_bytes))
        }
    }
}

/// Tests an external (non-indexed) raw ZIP DEFLATE stream via 2-stage speculative parallel Inflate.
pub(crate) fn try_test_zip_deflate_rapid(
    deflate_slice: &[u8],
    expected_uncomp: u64,
    expected_crc: u32,
) -> Option<io::Result<()>> {
    let threads = crate::archive::parallel_stream::parallel_decode_threads();
    let mut decoder = RapidWaveDecoder::new(deflate_slice, threads)?;
    let (total_bytes, actual_crc) = match decode_all_crc_total(&mut decoder) {
        Ok(res) => res,
        Err(RapidWaveError::Fallback) => return None,
        Err(RapidWaveError::Io(err)) => return Some(Err(err)),
    };
    if total_bytes != expected_uncomp {
        return Some(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "ZIP decompressed size mismatch (expected {expected_uncomp}, got {total_bytes})"
            ),
        )));
    }
    if actual_crc != expected_crc {
        return Some(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP CRC32 mismatch",
        )));
    }
    Some(Ok(()))
}

/// Extracts an external (non-indexed) raw ZIP DEFLATE stream to `destination` via 2-stage
/// speculative parallel Inflate with `#[cfg(not(unix))] MmapMut` / `#[cfg(unix)] ParallelFileSink`
/// and sparse zero-page elision.
pub(crate) fn try_extract_zip_deflate_rapid(
    deflate_slice: &[u8],
    expected_uncomp: u64,
    expected_crc: u32,
    destination: &Path,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<io::Result<()>> {
    if expected_uncomp == 0 || expected_uncomp > isize::MAX as u64 {
        return None;
    }
    let threads = crate::archive::parallel_stream::parallel_decode_threads();
    let ranges = prepare_deflate_chunks(deflate_slice, threads)?;
    let max_wave_size = threads.clamp(2, RAPID_MAX_WAVE_CHUNKS);
    let mut wave_size = max_wave_size;

    #[cfg(not(unix))]
    let mut out_mmap = {
        let normalized = platform::normalize_fs_path(destination);
        let file = match std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(true)
            .open(normalized.as_ref())
        {
            Ok(f) => f,
            Err(err) => return Some(Err(err)),
        };
        if let Err(err) = file.set_len(expected_uncomp) {
            let _ = std::fs::remove_file(destination);
            return Some(Err(err));
        }
        match unsafe { MmapMut::map_mut(&file) } {
            Ok(m) => m,
            Err(err) => {
                let _ = std::fs::remove_file(destination);
                return Some(Err(err));
            }
        }
    };

    #[cfg(unix)]
    let out_sink = match platform::ParallelFileSink::open(destination, expected_uncomp) {
        Ok(s) => s,
        Err(err) => return Some(Err(err)),
    };

    let mut cursor = 0usize;
    let mut window = WindowRing::zeroed();
    let mut written_offset = 0u64;
    let mut total_crc = Crc32Hasher::new();

    while cursor < ranges.len() {
        if should_cancel() {
            #[cfg(not(unix))]
            drop(out_mmap);
            #[cfg(unix)]
            drop(out_sink);
            let _ = std::fs::remove_file(destination);
            return Some(Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Operation canceled",
            )));
        }

        let end = (cursor + wave_size).min(ranges.len());
        let is_first = cursor == 0;
        let max_chunk_bytes = per_chunk_byte_budget(end - cursor);
        let cancel = AtomicBool::new(false);
        let stage1 = match run_stage1_wave(
            deflate_slice,
            &ranges[cursor..end],
            is_first,
            max_chunk_bytes,
            &cancel,
        ) {
            Ok(v) => v,
            Err(ChunkDecodeError::Canceled) => {
                #[cfg(not(unix))]
                drop(out_mmap);
                #[cfg(unix)]
                drop(out_sink);
                let _ = std::fs::remove_file(destination);
                return Some(Err(io::Error::new(
                    io::ErrorKind::Interrupted,
                    "Operation canceled",
                )));
            }
            Err(ChunkDecodeError::Corrupt | ChunkDecodeError::BudgetExceeded) => {
                #[cfg(not(unix))]
                drop(out_mmap);
                #[cfg(unix)]
                drop(out_sink);
                let _ = std::fs::remove_file(destination);
                return None;
            }
        };

        let next_cursor = if stage1.deflate_end_byte.is_some() {
            ranges.len()
        } else {
            cursor + stage1.chunks_consumed
        };
        let raw_chunks = stage1.chunks;

        let mut wave_bytes = 0usize;
        let mut placements = Vec::with_capacity(raw_chunks.len());
        for chunk in &raw_chunks {
            let chunk_len = chunk.len();
            wave_bytes = wave_bytes.saturating_add(chunk_len);
            let next_offset = written_offset.saturating_add(chunk_len as u64);
            if next_offset > expected_uncomp {
                #[cfg(not(unix))]
                drop(out_mmap);
                #[cfg(unix)]
                drop(out_sink);
                let _ = std::fs::remove_file(destination);
                return Some(Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "ZIP decompressed size exceeds central directory header",
                )));
            }
            placements.push((written_offset, chunk_len, window));
            written_offset = next_offset;
            match chunk {
                DecodedWaveChunk::Concrete(b) => window.advance_concrete(b),
                DecodedWaveChunk::Speculative(s) => window.advance_speculative_chunk(s),
            }
        }
        if wave_bytes > RAPID_MAX_INFLIGHT_BYTES {
            #[cfg(not(unix))]
            drop(out_mmap);
            #[cfg(unix)]
            drop(out_sink);
            let _ = std::fs::remove_file(destination);
            return None;
        }
        wave_size = next_adaptive_wave_size(wave_size, wave_bytes, max_wave_size);

        #[cfg(not(unix))]
        let write_wave_res: io::Result<Vec<Crc32Hasher>> = {
            let base_offset = placements[0].0 as usize;
            let wave_bytes = (written_offset - placements[0].0) as usize;
            let mut rest = &mut out_mmap[base_offset..base_offset + wave_bytes];
            let mut slice_refs = Vec::with_capacity(placements.len());
            for &(_, len, _) in &placements {
                let (head, tail) = rest.split_at_mut(len);
                slice_refs.push(head);
                rest = tail;
            }

            let crcs: Vec<Crc32Hasher> = raw_chunks
                .into_par_iter()
                .zip(placements.into_par_iter())
                .zip(slice_refs.into_par_iter())
                .map(|((chunk, (_, _, win)), out_slice)| {
                    let mut h = Crc32Hasher::new();
                    match chunk {
                        DecodedWaveChunk::Concrete(bytes) => {
                            h.update(&bytes);
                            if !platform::is_all_zero(&bytes) {
                                out_slice.copy_from_slice(&bytes);
                            }
                        }
                        DecodedWaveChunk::Speculative(spec) => {
                            resolve_speculative_chunk_into(&spec, &win, out_slice);
                            h.update(out_slice);
                        }
                    }
                    h
                })
                .collect();
            Ok(crcs)
        };

        #[cfg(unix)]
        let write_wave_res: io::Result<Vec<Crc32Hasher>> = raw_chunks
            .into_par_iter()
            .zip(placements.into_par_iter())
            .map(|(chunk, (offset, len, win))| -> io::Result<Crc32Hasher> {
                let bytes = match chunk {
                    DecodedWaveChunk::Concrete(b) => b,
                    DecodedWaveChunk::Speculative(spec) => {
                        let mut b = vec![0u8; len];
                        resolve_speculative_chunk_into(&spec, &win, &mut b);
                        b
                    }
                };
                if !platform::is_all_zero(&bytes) {
                    out_sink.write_chunk(offset, &bytes)?;
                }
                let mut h = Crc32Hasher::new();
                h.update(&bytes);
                Ok(h)
            })
            .collect();

        match write_wave_res {
            Ok(crcs) => {
                for crc in crcs {
                    total_crc.combine(&crc);
                }
            }
            Err(err) => {
                #[cfg(not(unix))]
                drop(out_mmap);
                #[cfg(unix)]
                drop(out_sink);
                let _ = std::fs::remove_file(destination);
                return Some(Err(err));
            }
        }

        cursor = next_cursor;
    }

    #[cfg(not(unix))]
    drop(out_mmap);
    #[cfg(unix)]
    drop(out_sink);

    if written_offset != expected_uncomp {
        let _ = std::fs::remove_file(destination);
        return Some(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "ZIP decompressed size mismatch (expected {expected_uncomp}, got {written_offset})"
            ),
        )));
    }
    if total_crc.finalize() != expected_crc {
        let _ = std::fs::remove_file(destination);
        return Some(Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ZIP CRC32 mismatch",
        )));
    }
    Some(Ok(()))
}

struct MmapTailReader {
    mmap: Arc<Mmap>,
    pos: usize,
}

impl Read for MmapTailReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let avail = &self.mmap[self.pos..];
        let n = avail.len().min(buf.len());
        buf[..n].copy_from_slice(&avail[..n]);
        self.pos += n;
        Ok(n)
    }
}

/// Streaming multi-threaded GZIP reader powered by `rapidgzip`-style speculative parallel Inflate
/// for arbitrary external `.tar.gz` / `.gz` streams, automatically chaining trailing concatenated
/// GZIP members via `MultiGzDecoder` when encountered.
pub(crate) struct RapidGzipReader {
    mmap: Arc<Mmap>,
    deflate_start: usize,
    ranges: Vec<(usize, Option<usize>)>,
    cursor: usize,
    threads: usize,
    wave_size: usize,
    window: WindowRing,
    total_bytes: u64,
    total_crc: Crc32Hasher,
    deflate_end_byte: Option<usize>,
    ready: std::collections::VecDeque<Vec<u8>>,
    current: Vec<u8>,
    current_pos: usize,
    tail_decoder: Option<MultiGzDecoder<MmapTailReader>>,
    finished: bool,
}

impl RapidGzipReader {
    pub(crate) fn try_from_mmap(mmap: Arc<Mmap>, threads: usize) -> Option<Self> {
        let deflate_start = parse_gzip_member_header(&mmap, 0)?;
        let deflate_slice = &mmap[deflate_start..mmap.len() - 8];
        let ranges = prepare_deflate_chunks(deflate_slice, threads)?;
        let wave_size = threads.clamp(2, RAPID_MAX_WAVE_CHUNKS);

        let mut reader = Self {
            mmap,
            deflate_start,
            ranges,
            cursor: 0,
            threads,
            wave_size,
            window: WindowRing::zeroed(),
            total_bytes: 0,
            total_crc: Crc32Hasher::new(),
            deflate_end_byte: None,
            ready: std::collections::VecDeque::new(),
            current: Vec::new(),
            current_pos: 0,
            tail_decoder: None,
            finished: false,
        };
        if reader.fill_next_wave().is_err() || (reader.ready.is_empty() && !reader.finished) {
            return None;
        }
        Some(reader)
    }

    fn fill_next_wave(&mut self) -> io::Result<()> {
        if self.cursor >= self.ranges.len() {
            return Ok(());
        }
        let deflate_slice = &self.mmap[self.deflate_start..self.mmap.len() - 8];
        let end = (self.cursor + self.wave_size).min(self.ranges.len());
        let is_first = self.cursor == 0;
        let max_chunk_bytes = per_chunk_byte_budget(end - self.cursor);
        let cancel = AtomicBool::new(false);
        let stage1 = run_stage1_wave(
            deflate_slice,
            &self.ranges[self.cursor..end],
            is_first,
            max_chunk_bytes,
            &cancel,
        )
        .map_err(ChunkDecodeError::map_io)?;

        if let Some(end_pos) = stage1.deflate_end_byte {
            self.deflate_end_byte = Some(end_pos);
            self.cursor = self.ranges.len();
        } else {
            self.cursor += stage1.chunks_consumed;
        }

        let mut wave_bytes = 0usize;
        let mut initial_wins = Vec::with_capacity(stage1.chunks.len());
        for chunk in &stage1.chunks {
            wave_bytes = wave_bytes.saturating_add(chunk.len());
            initial_wins.push(self.window);
            match chunk {
                DecodedWaveChunk::Concrete(b) => self.window.advance_concrete(b),
                DecodedWaveChunk::Speculative(s) => self.window.advance_speculative_chunk(s),
            }
        }
        if wave_bytes > RAPID_MAX_INFLIGHT_BYTES {
            return Err(ChunkDecodeError::BudgetExceeded.map_io());
        }

        let resolved: Vec<(Vec<u8>, Crc32Hasher)> = stage1
            .chunks
            .into_par_iter()
            .zip(initial_wins.into_par_iter())
            .map(|(chunk, win)| match chunk {
                DecodedWaveChunk::Concrete(b) => {
                    let mut h = Crc32Hasher::new();
                    h.update(&b);
                    (b, h)
                }
                DecodedWaveChunk::Speculative(spec) => {
                    let mut b = vec![0u8; spec.total_len()];
                    resolve_speculative_chunk_into(&spec, &win, &mut b);
                    let mut h = Crc32Hasher::new();
                    h.update(&b);
                    (b, h)
                }
            })
            .collect();

        for (bytes, h) in resolved {
            self.total_bytes += bytes.len() as u64;
            self.total_crc.combine(&h);
            if !bytes.is_empty() {
                self.ready.push_back(bytes);
            }
        }
        self.wave_size = next_adaptive_wave_size(
            self.wave_size,
            wave_bytes,
            self.threads.clamp(2, RAPID_MAX_WAVE_CHUNKS),
        );

        if self.cursor >= self.ranges.len() {
            self.verify_member_trailer()?;
        }
        Ok(())
    }

    fn verify_member_trailer(&mut self) -> io::Result<()> {
        let Some(end_rel) = self.deflate_end_byte else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "RapidGzipReader incomplete DEFLATE stream",
            ));
        };
        let trailer_start = self.deflate_start + end_rel;
        if trailer_start + 8 > self.mmap.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "GZIP stream truncated before trailer",
            ));
        }
        let trailer = &self.mmap[trailer_start..trailer_start + 8];
        let expected_crc = u32::from_le_bytes(trailer[..4].try_into().unwrap());
        let expected_isize = u32::from_le_bytes(trailer[4..8].try_into().unwrap());
        if self.total_crc.clone().finalize() != expected_crc {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "GZIP CRC32 mismatch",
            ));
        }
        if (self.total_bytes & 0xffff_ffff) as u32 != expected_isize {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "GZIP ISIZE mismatch",
            ));
        }

        let next_pos = trailer_start + 8;
        if next_pos == self.mmap.len() {
            self.finished = true;
        } else if let Some(next_deflate_start) = parse_gzip_member_header(&self.mmap, next_pos)
            && let Some(next_ranges) = prepare_deflate_chunks(
                &self.mmap[next_deflate_start..self.mmap.len() - 8],
                self.threads,
            )
        {
            self.deflate_start = next_deflate_start;
            self.ranges = next_ranges;
            self.cursor = 0;
            self.window = WindowRing::zeroed();
            self.total_bytes = 0;
            self.total_crc = Crc32Hasher::new();
            self.deflate_end_byte = None;
        } else {
            self.tail_decoder = Some(MultiGzDecoder::new(MmapTailReader {
                mmap: Arc::clone(&self.mmap),
                pos: next_pos,
            }));
        }
        Ok(())
    }
}

impl Read for RapidGzipReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if self.current_pos < self.current.len() {
                let avail = &self.current[self.current_pos..];
                let n = avail.len().min(buf.len());
                buf[..n].copy_from_slice(&avail[..n]);
                self.current_pos += n;
                return Ok(n);
            }
            if let Some(next) = self.ready.pop_front() {
                self.current = next;
                self.current_pos = 0;
                continue;
            }
            if self.cursor < self.ranges.len() {
                self.fill_next_wave()?;
                continue;
            }
            if let Some(tail) = self.tail_decoder.as_mut() {
                return tail.read(buf);
            }
            if self.finished {
                return Ok(0);
            }
            self.finished = true;
            return Ok(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::read::DeflateDecoder;
    use flate2::write::{DeflateEncoder, GzEncoder};

    fn make_pseudo_realistic_payload(len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        let phrases: [&[u8]; 4] = [
            b"fastzip-rapidgzip-record|",
            b"module=codecs::deflate|",
            b"status=ok|",
            b"crc=verified|",
        ];
        while out.len() < len {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            if (x & 0xFF) == 0 && out.len() + 256 < len {
                // Sparse zero run + RLE repetitions to exercise dist=1/2/4 wildcopy paths.
                out.extend_from_slice(&[0u8; 64]);
                continue;
            }
            let p = phrases[(x as usize) & 3];
            out.extend_from_slice(p);
            for shift in [0u32, 8, 16, 24, 32, 40, 48, 56] {
                let nibble = ((x >> shift) & 0x0F) as u8;
                out.push(if nibble < 10 {
                    b'0' + nibble
                } else {
                    b'a' + (nibble - 10)
                });
            }
            // Inject some incompressible jitter bits so encoded stream exceeds 2.5 MiB cleanly.
            out.extend_from_slice(&(x.rotate_left(19) as u32).to_le_bytes());
            out.push(b'\n');
        }
        out.truncate(len);
        out
    }

    #[test]
    fn rapid_external_gzip_extract_test_and_reader_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let payload = make_pseudo_realistic_payload(12 * 1024 * 1024 + 777);

        let mut enc = GzEncoder::new(Vec::new(), Compression::new(6));
        enc.write_all(&payload).unwrap();
        let gz_bytes = enc.finish().unwrap();
        assert!(
            gz_bytes.len() > 2 * 1024 * 1024,
            "encoded test gz too small: {}",
            gz_bytes.len()
        );

        assert_eq!(
            try_test_external_gzip_rapid(&gz_bytes).unwrap().unwrap(),
            payload.len() as u64
        );

        let out_path = dir.path().join("external_rapid.bin");
        assert_eq!(
            try_extract_external_gzip_rapid(&gz_bytes, &out_path, &mut || false)
                .unwrap()
                .unwrap(),
            payload.len() as u64
        );
        assert_eq!(std::fs::read(&out_path).unwrap(), payload);

        let extra = b"trailing-concat-member-payload".repeat(200);
        let mut enc2 = GzEncoder::new(Vec::new(), Compression::fast());
        enc2.write_all(&extra).unwrap();
        let mut concat = gz_bytes;
        concat.extend_from_slice(&enc2.finish().unwrap());

        let concat_path = dir.path().join("concat.gz");
        std::fs::write(&concat_path, &concat).unwrap();
        let mmap =
            Arc::new(unsafe { Mmap::map(&std::fs::File::open(&concat_path).unwrap()).unwrap() });
        let mut reader = RapidGzipReader::try_from_mmap(mmap, 4).unwrap();
        let mut streamed = Vec::new();
        reader.read_to_end(&mut streamed).unwrap();

        let mut expected = payload;
        expected.extend_from_slice(&extra);
        assert_eq!(streamed, expected);
    }

    #[test]
    fn rapid_raw_zip_deflate_extract_and_test_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let payload = make_pseudo_realistic_payload(10 * 1024 * 1024 + 555);
        let expected_crc = crc32fast::hash(&payload);

        let mut enc = DeflateEncoder::new(Vec::new(), Compression::new(6));
        enc.write_all(&payload).unwrap();
        let raw_deflate = enc.finish().unwrap();
        assert!(
            raw_deflate.len() > 2 * 1024 * 1024,
            "encoded raw deflate too small: {}",
            raw_deflate.len()
        );

        try_test_zip_deflate_rapid(&raw_deflate, payload.len() as u64, expected_crc)
            .unwrap()
            .unwrap();

        let out_path = dir.path().join("zip_raw_rapid.bin");
        try_extract_zip_deflate_rapid(
            &raw_deflate,
            payload.len() as u64,
            expected_crc,
            &out_path,
            &mut || false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(std::fs::read(&out_path).unwrap(), payload);
    }

    #[test]
    fn rapid_double_literal_wildcopy_and_rle_match_flate2() {
        let mut payload = Vec::with_capacity(2 * 1024 * 1024);
        // Zero sparse block + dist=1/2/4/8/16 runs + varied text.
        payload.extend(std::iter::repeat_n(0u8, 65536));
        payload.extend(std::iter::repeat_n(b'A', 5000));
        for _ in 0..4000 {
            payload.extend_from_slice(b"XY");
        }
        for _ in 0..4000 {
            payload.extend_from_slice(b"ABCD");
        }
        for _ in 0..4000 {
            payload.extend_from_slice(b"01234567");
        }
        for _ in 0..4000 {
            payload.extend_from_slice(b"fastzip_wildcopy");
        }
        payload.extend_from_slice(&make_pseudo_realistic_payload(1024 * 1024));

        let mut enc = DeflateEncoder::new(Vec::new(), Compression::new(6));
        enc.write_all(&payload).unwrap();
        let raw_deflate = enc.finish().unwrap();

        let cancel = AtomicBool::new(false);
        let concrete = decode_concrete_chunk(&raw_deflate, 0, None, usize::MAX, &cancel)
            .unwrap()
            .payload;
        let mut std_out = Vec::new();
        DeflateDecoder::new(&raw_deflate[..])
            .read_to_end(&mut std_out)
            .unwrap();
        assert_eq!(concrete, std_out);
        assert_eq!(concrete, payload);

        // Verify speculative window resolution matches byte-for-byte too.
        let win = WindowRing {
            buf: [0x5Au8; DEFLATE_WINDOW_BYTES],
        };
        let spec: Vec<u16> = (0..137u16)
            .map(|i| {
                if i % 5 == 0 {
                    0x8000 | (i * 7)
                } else {
                    (i + 33) & 0xFF
                }
            })
            .collect();
        let mut resolved = vec![0u8; spec.len()];
        resolve_speculative_into(&spec, &win, &mut resolved);
        for (idx, &sym) in spec.iter().enumerate() {
            let expected = if sym < 256 {
                sym as u8
            } else {
                win.buf[(sym & 0x7FFF) as usize]
            };
            assert_eq!(resolved[idx], expected);
        }
    }

    #[test]
    fn external_gzip_rapid_handles_large_multi_member_consistently_in_test_and_extract() {
        let dir = tempfile::tempdir().unwrap();
        let member1 = make_pseudo_realistic_payload(12 * 1024 * 1024 + 111);
        let member2 = make_pseudo_realistic_payload(9 * 1024 * 1024 + 222);

        let mut enc1 = GzEncoder::new(Vec::new(), Compression::new(6));
        enc1.write_all(&member1).unwrap();
        let mut concat = enc1.finish().unwrap();
        assert!(concat.len() > 2 * 1024 * 1024);

        let mut enc2 = GzEncoder::new(Vec::new(), Compression::fast());
        enc2.write_all(&member2).unwrap();
        let part2 = enc2.finish().unwrap();
        assert!(part2.len() > 2 * 1024 * 1024);
        concat.extend_from_slice(&part2);

        let mut expected = Vec::with_capacity(member1.len() + member2.len());
        expected.extend_from_slice(&member1);
        expected.extend_from_slice(&member2);

        assert_eq!(
            try_test_external_gzip_rapid(&concat).unwrap().unwrap(),
            expected.len() as u64
        );

        let out_path = dir.path().join("multi_member.bin");
        assert_eq!(
            try_extract_external_gzip_rapid(&concat, &out_path, &mut || false)
                .unwrap()
                .unwrap(),
            expected.len() as u64
        );
        assert_eq!(std::fs::read(&out_path).unwrap(), expected);
    }

    #[test]
    fn external_gzip_rapid_rejects_corrupt_second_member_consistently_in_test_and_extract() {
        let dir = tempfile::tempdir().unwrap();
        let member1 = make_pseudo_realistic_payload(12 * 1024 * 1024 + 333);
        let member2 = make_pseudo_realistic_payload(6 * 1024 * 1024 + 444);

        let mut enc1 = GzEncoder::new(Vec::new(), Compression::new(6));
        enc1.write_all(&member1).unwrap();
        let mut concat = enc1.finish().unwrap();

        let mut enc2 = GzEncoder::new(Vec::new(), Compression::fast());
        enc2.write_all(&member2).unwrap();
        let mut part2 = enc2.finish().unwrap();
        let p2_len = part2.len();
        part2[p2_len - 1] ^= 0xFF;
        concat.extend_from_slice(&part2);

        assert!(try_test_external_gzip_rapid(&concat).unwrap().is_err());

        let out_path = dir.path().join("corrupt_second_member.bin");
        assert!(
            try_extract_external_gzip_rapid(&concat, &out_path, &mut || false)
                .unwrap()
                .is_err()
        );
        assert!(!out_path.exists());
    }

    #[test]
    fn external_gzip_rapid_high_ratio_respects_budget_and_succeeds() {
        let dir = tempfile::tempdir().unwrap();
        let mut payload = make_pseudo_realistic_payload(4 * 1024 * 1024);
        payload.extend(std::iter::repeat_n(b'R', 44 * 1024 * 1024));
        payload.extend(make_pseudo_realistic_payload(4 * 1024 * 1024));

        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&payload).unwrap();
        let gz_bytes = enc.finish().unwrap();

        if let Some(res) = try_test_external_gzip_rapid(&gz_bytes) {
            assert_eq!(res.unwrap(), payload.len() as u64);
        }
        let out_path = dir.path().join("high_ratio.bin");
        if let Some(res) = try_extract_external_gzip_rapid(&gz_bytes, &out_path, &mut || false) {
            assert_eq!(res.unwrap(), payload.len() as u64);
            assert_eq!(std::fs::read(&out_path).unwrap(), payload);
        } else {
            let mut decoded = Vec::new();
            MultiGzDecoder::new(io::Cursor::new(&gz_bytes))
                .read_to_end(&mut decoded)
                .unwrap();
            assert_eq!(decoded, payload);
        }
    }
}
