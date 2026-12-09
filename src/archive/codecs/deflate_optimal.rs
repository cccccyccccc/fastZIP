use std::sync::OnceLock;

use rayon::prelude::*;

const HASH_BITS: usize = 15;
const HASH_SIZE: usize = 1 << HASH_BITS;
const HASH_MASK: usize = HASH_SIZE - 1;
const WINDOW_SIZE: usize = 32 * 1024;
const WINDOW_MASK: usize = WINDOW_SIZE - 1;
const MIN_MATCH_LEN: usize = 3;
const MAX_MATCH_LEN: usize = 258;
const OPTIMAL_BLOCK_BYTES: usize = 128 * 1024;
const UNSEEN_SYMBOL_COST: u32 = 9 << 4;

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const CODELEN_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

struct EncodeTables {
    len_sym: [(u16, u8, u16); 259], // (litlen_sym 257..=285, extra_bits, extra_val)
    dist_small: [(u8, u8, u16); 513],
    fixed_litlen_codes: [(u16, u8); 288],
    fixed_dist_codes: [(u16, u8); 30],
}

fn encode_tables() -> &'static EncodeTables {
    static TABLES: OnceLock<EncodeTables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let mut len_sym = [(0u16, 0u8, 0u16); 259];
        for (idx, &base) in LEN_BASE.iter().enumerate() {
            let sym = (257 + idx) as u16;
            let eb = LEN_EXTRA[idx];
            let count = 1usize << eb;
            for extra in 0..count {
                let mlen = base as usize + extra;
                if mlen <= MAX_MATCH_LEN {
                    len_sym[mlen] = (sym, eb, extra as u16);
                }
            }
        }

        let mut dist_small = [(0u8, 0u8, 0u16); 513];
        for dist in 1..=512usize {
            dist_small[dist] = compute_dist_parts(dist);
        }

        let mut fixed_litlen_lens = [0u8; 288];
        for (sym, slot) in fixed_litlen_lens.iter_mut().enumerate() {
            *slot = if sym <= 143 {
                8
            } else if sym <= 255 {
                9
            } else if sym <= 279 {
                7
            } else {
                8
            };
        }
        let fixed_litlen_codes_vec = canonical_codes_from_lengths(&fixed_litlen_lens);
        let mut fixed_litlen_codes = [(0u16, 0u8); 288];
        fixed_litlen_codes.copy_from_slice(&fixed_litlen_codes_vec);

        let fixed_dist_lens = [5u8; 30];
        let fixed_dist_codes_vec = canonical_codes_from_lengths(&fixed_dist_lens);
        let mut fixed_dist_codes = [(0u16, 0u8); 30];
        fixed_dist_codes.copy_from_slice(&fixed_dist_codes_vec);

        EncodeTables {
            len_sym,
            dist_small,
            fixed_litlen_codes,
            fixed_dist_codes,
        }
    })
}

#[inline(always)]
fn compute_dist_parts(dist: usize) -> (u8, u8, u16) {
    debug_assert!((1..=WINDOW_SIZE).contains(&dist));
    let d = (dist - 1) as u32;
    if d < 4 {
        return (d as u8, 0, 0);
    }
    let b = 31 - d.leading_zeros();
    let eb = (b - 1) as u8;
    let code = ((b << 1) + ((d >> eb) & 1)) as u8;
    let ev = (d & ((1u32 << eb) - 1)) as u16;
    (code, eb, ev)
}

#[inline(always)]
fn encode_dist_parts(tables: &EncodeTables, dist: usize) -> (u8, u8, u16) {
    if dist < tables.dist_small.len() {
        tables.dist_small[dist]
    } else {
        compute_dist_parts(dist)
    }
}

#[inline(always)]
fn hash4(slice: &[u8], pos: usize) -> usize {
    let v = u32::from_le_bytes(slice[pos..pos + 4].try_into().unwrap());
    ((v.wrapping_mul(0x1E35_A7BD)) >> (32 - HASH_BITS)) as usize & HASH_MASK
}

#[inline(always)]
fn common_prefix_len_max258(a: &[u8], b: &[u8], max_len: usize) -> usize {
    let limit = max_len.min(a.len()).min(b.len());
    let mut len = 0usize;
    while len + 8 <= limit {
        let va = u64::from_le_bytes(a[len..len + 8].try_into().unwrap());
        let vb = u64::from_le_bytes(b[len..len + 8].try_into().unwrap());
        let diff = va ^ vb;
        if diff != 0 {
            return len + (diff.trailing_zeros() >> 3) as usize;
        }
        len += 8;
    }
    while len < limit && a[len] == b[len] {
        len += 1;
    }
    len
}

struct MatchArena {
    offsets: Vec<u32>,
    pairs: Vec<(u16, u16)>, // strictly increasing (len, dist) per chunk position
}

impl MatchArena {
    fn build(window: &[u8], base: usize, max_chain: usize) -> Self {
        let chunk_len = window.len() - base;
        let mut head3 = vec![u32::MAX; HASH_SIZE];
        let mut head4 = vec![u32::MAX; HASH_SIZE];
        let mut prev = vec![u32::MAX; WINDOW_SIZE];

        let mut pos = 0usize;
        while pos < base && pos + 4 <= window.len() {
            let h3 = (((u32::from(window[pos]) << 16)
                | (u32::from(window[pos + 1]) << 8)
                | u32::from(window[pos + 2]))
            .wrapping_mul(0x1E35_A7BD)
                >> (32 - HASH_BITS)) as usize
                & HASH_MASK;
            head3[h3] = pos as u32;

            let h4 = hash4(window, pos);
            prev[pos & WINDOW_MASK] = head4[h4];
            head4[h4] = pos as u32;
            pos += 1;
        }

        let mut offsets = Vec::with_capacity(chunk_len + 1);
        let mut pairs = Vec::with_capacity(chunk_len / 2);

        for local in 0..chunk_len {
            let abs_pos = base + local;
            offsets.push(pairs.len() as u32);
            if abs_pos + 3 > window.len() {
                continue;
            }
            let max_avail = (window.len() - abs_pos).min(MAX_MATCH_LEN);
            let h3 = (((u32::from(window[abs_pos]) << 16)
                | (u32::from(window[abs_pos + 1]) << 8)
                | u32::from(window[abs_pos + 2]))
            .wrapping_mul(0x1E35_A7BD)
                >> (32 - HASH_BITS)) as usize
                & HASH_MASK;
            let cand3 = head3[h3];
            head3[h3] = abs_pos as u32;

            let mut best_len = MIN_MATCH_LEN - 1;
            if cand3 != u32::MAX {
                let cpos = cand3 as usize;
                let dist = abs_pos - cpos;
                if dist > 0
                    && dist <= 4096
                    && window[cpos] == window[abs_pos]
                    && window[cpos + 1] == window[abs_pos + 1]
                    && window[cpos + 2] == window[abs_pos + 2]
                {
                    let mlen =
                        common_prefix_len_max258(&window[cpos..], &window[abs_pos..], max_avail);
                    if mlen > best_len {
                        best_len = mlen;
                        pairs.push((mlen as u16, dist as u16));
                    }
                }
            }

            if abs_pos + 4 > window.len() {
                continue;
            }
            let h4 = hash4(window, abs_pos);
            let mut cur = head4[h4];
            prev[abs_pos & WINDOW_MASK] = cur;
            head4[h4] = abs_pos as u32;

            if best_len >= max_avail || best_len >= 192 {
                continue;
            }

            let mut steps = 0usize;
            while cur != u32::MAX && steps < max_chain {
                let cpos = cur as usize;
                let dist = abs_pos - cpos;
                if dist == 0 || dist > WINDOW_SIZE {
                    break;
                }
                if window[cpos + best_len] == window[abs_pos + best_len]
                    && window[cpos..cpos + 4] == window[abs_pos..abs_pos + 4]
                {
                    let mlen =
                        common_prefix_len_max258(&window[cpos..], &window[abs_pos..], max_avail);
                    if mlen > best_len {
                        best_len = mlen;
                        pairs.push((mlen as u16, dist as u16));
                        if mlen >= max_avail || mlen >= 192 {
                            break;
                        }
                    }
                }
                cur = prev[cpos & WINDOW_MASK];
                steps += 1;
            }
        }
        offsets.push(pairs.len() as u32);

        Self { offsets, pairs }
    }

    #[inline(always)]
    fn matches_at(&self, local: usize) -> &[(u16, u16)] {
        let s = self.offsets[local] as usize;
        let e = self.offsets[local + 1] as usize;
        &self.pairs[s..e]
    }
}

/// Package-Merge canonical length-limited Huffman code length assignment (`<= max_bits`).
fn length_limited_huffman_lengths(freqs: &[u64], max_bits: usize) -> Vec<u8> {
    let n = freqs.len();
    let mut lengths = vec![0u8; n];
    let mut active: Vec<(u64, u16)> = freqs
        .iter()
        .enumerate()
        .filter_map(|(i, &f)| (f > 0).then_some((f, i as u16)))
        .collect();

    match active.len() {
        0 => return lengths,
        1 => {
            lengths[active[0].1 as usize] = 1;
            return lengths;
        }
        2 => {
            lengths[active[0].1 as usize] = 1;
            lengths[active[1].1 as usize] = 1;
            return lengths;
        }
        _ => {}
    }

    // Clamp active symbols defensively to 2^max_bits capacity invariant (always true for DEFLATE).
    active.sort_unstable_by_key(|&(f, idx)| (f, idx));
    let m = active.len();

    #[derive(Clone, Copy)]
    struct Node {
        weight: u64,
        sym: u16, // u16::MAX means internal package node
        left: i32,
        right: i32,
    }

    let mut nodes: Vec<Node> = Vec::with_capacity(m * max_bits * 2);
    let mut prev_packages: Vec<i32> = Vec::new();
    let mut merged: Vec<i32> = Vec::with_capacity(m * 2);

    for depth in 0..max_bits {
        merged.clear();
        let mut p_idx = 0usize;
        let mut a_idx = 0usize;
        while p_idx < prev_packages.len() && a_idx < active.len() {
            let pn = prev_packages[p_idx];
            if nodes[pn as usize].weight <= active[a_idx].0 {
                merged.push(pn);
                p_idx += 1;
            } else {
                let id = nodes.len() as i32;
                nodes.push(Node {
                    weight: active[a_idx].0,
                    sym: active[a_idx].1,
                    left: -1,
                    right: -1,
                });
                merged.push(id);
                a_idx += 1;
            }
        }
        while p_idx < prev_packages.len() {
            merged.push(prev_packages[p_idx]);
            p_idx += 1;
        }
        while a_idx < active.len() {
            let id = nodes.len() as i32;
            nodes.push(Node {
                weight: active[a_idx].0,
                sym: active[a_idx].1,
                left: -1,
                right: -1,
            });
            merged.push(id);
            a_idx += 1;
        }

        if depth + 1 == max_bits {
            break;
        }

        prev_packages.clear();
        let mut k = 0usize;
        while k + 1 < merged.len() {
            let l_id = merged[k];
            let r_id = merged[k + 1];
            let pkg_id = nodes.len() as i32;
            nodes.push(Node {
                weight: nodes[l_id as usize]
                    .weight
                    .saturating_add(nodes[r_id as usize].weight),
                sym: u16::MAX,
                left: l_id,
                right: r_id,
            });
            prev_packages.push(pkg_id);
            k += 2;
        }
    }

    let select_count = (2 * m - 2).min(merged.len());
    let mut stack = Vec::with_capacity(64);
    for &root in &merged[..select_count] {
        stack.push(root);
        while let Some(id) = stack.pop() {
            let node = nodes[id as usize];
            if node.sym != u16::MAX {
                lengths[node.sym as usize] += 1;
            } else {
                if node.left >= 0 {
                    stack.push(node.left);
                }
                if node.right >= 0 {
                    stack.push(node.right);
                }
            }
        }
    }

    lengths
}

/// Computes canonical LSB-first Huffman codes `(reversed_bits_low, bit_len)`.
fn canonical_codes_from_lengths(lengths: &[u8]) -> Vec<(u16, u8)> {
    let max_bits = lengths.iter().copied().max().unwrap_or(0) as usize;
    let mut codes = vec![(0u16, 0u8); lengths.len()];
    if max_bits == 0 {
        return codes;
    }

    let mut bl_count = [0u16; 16];
    for &len in lengths {
        if len > 0 {
            bl_count[len as usize] += 1;
        }
    }

    let mut next_code = [0u16; 16];
    let mut code = 0u32;
    for bits in 1..=max_bits {
        code = (code + u32::from(bl_count[bits - 1])) << 1;
        next_code[bits] = code as u16;
    }

    for (sym, &len) in lengths.iter().enumerate() {
        if len > 0 {
            let c = next_code[len as usize];
            next_code[len as usize] = c.wrapping_add(1);
            let rev = c.reverse_bits() >> (16 - len);
            codes[sym] = (rev, len);
        }
    }

    codes
}

#[derive(Clone, Copy)]
enum Token {
    Literal(u8),
    Match(u16, u16),
}

struct BitBuf {
    out: Vec<u8>,
    buf: u64,
    bits: u32,
    total_bits: usize,
}

impl BitBuf {
    fn with_capacity(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            buf: 0,
            bits: 0,
            total_bits: 0,
        }
    }

    #[inline(always)]
    fn write_bits(&mut self, val: u32, nbits: u32) {
        self.buf |= (val as u64) << self.bits;
        self.bits += nbits;
        self.total_bits += nbits as usize;
        if self.bits >= 32 {
            self.out.extend_from_slice(&(self.buf as u32).to_le_bytes());
            self.buf >>= 32;
            self.bits -= 32;
        }
    }

    fn finish_bytes(mut self) -> (Vec<u8>, usize) {
        while self.bits >= 8 {
            self.out.push(self.buf as u8);
            self.buf >>= 8;
            self.bits -= 8;
        }
        if self.bits > 0 {
            self.out.push(self.buf as u8);
        }
        (self.out, self.total_bits)
    }
}

fn rle_encode_code_lengths(all_lens: &[u8]) -> Vec<(u8, u8)> {
    // Returns Vec of (codelen_sym 0..=18, extra_val)
    let mut out = Vec::with_capacity(all_lens.len());
    let mut i = 0usize;
    while i < all_lens.len() {
        let cur = all_lens[i];
        let mut run = 1usize;
        while i + run < all_lens.len() && all_lens[i + run] == cur {
            run += 1;
        }
        if cur == 0 {
            while run > 0 {
                if run >= 11 {
                    let take = run.min(138);
                    out.push((18, (take - 11) as u8));
                    i += take;
                    run -= take;
                } else if run >= 3 {
                    let take = run.min(10);
                    out.push((17, (take - 3) as u8));
                    i += take;
                    run -= take;
                } else {
                    for _ in 0..run {
                        out.push((0, 0));
                    }
                    i += run;
                    run = 0;
                }
            }
        } else {
            out.push((cur, 0));
            i += 1;
            run -= 1;
            while run >= 3 {
                let take = run.min(6);
                out.push((16, (take - 3) as u8));
                i += take;
                run -= take;
            }
            for _ in 0..run {
                out.push((cur, 0));
            }
            i += run;
        }
    }
    out
}

fn token_frequencies(tokens: &[Token], tables: &EncodeTables) -> ([u64; 286], [u64; 30]) {
    let mut litlen_freq = [0u64; 286];
    let mut dist_freq = [0u64; 30];
    litlen_freq[256] = 1;
    for &tok in tokens {
        match tok {
            Token::Literal(b) => litlen_freq[b as usize] += 1,
            Token::Match(len, dist) => {
                let (lsym, _, _) = tables.len_sym[len as usize];
                let (dsym, _, _) = encode_dist_parts(tables, dist as usize);
                litlen_freq[lsym as usize] += 1;
                dist_freq[dsym as usize] += 1;
            }
        }
    }
    (litlen_freq, dist_freq)
}

fn emit_dynamic_block(
    tokens: &[Token],
    litlen_lens: &[u8],
    dist_lens: &[u8],
    is_final: bool,
    tables: &EncodeTables,
) -> (Vec<u8>, usize) {
    let hlit = litlen_lens
        .iter()
        .rposition(|&l| l > 0)
        .map(|i| (i + 1).max(257))
        .unwrap_or(257);
    let hdist = dist_lens
        .iter()
        .rposition(|&l| l > 0)
        .map(|i| (i + 1).max(1))
        .unwrap_or(1);

    let mut combined_lens = Vec::with_capacity(hlit + hdist);
    combined_lens.extend_from_slice(&litlen_lens[..hlit]);
    combined_lens.extend_from_slice(&dist_lens[..hdist]);

    let rle = rle_encode_code_lengths(&combined_lens);
    let mut cl_freq = [0u64; 19];
    for &(sym, _) in &rle {
        cl_freq[sym as usize] += 1;
    }
    let cl_lens = length_limited_huffman_lengths(&cl_freq, 7);
    let cl_codes = canonical_codes_from_lengths(&cl_lens);

    let mut hclen = 4usize;
    for (idx, &order_sym) in CODELEN_ORDER.iter().enumerate() {
        if cl_lens[order_sym] > 0 {
            hclen = (idx + 1).max(4);
        }
    }

    let litlen_codes = canonical_codes_from_lengths(litlen_lens);
    let dist_codes = canonical_codes_from_lengths(dist_lens);

    let mut bits = BitBuf::with_capacity(tokens.len() + 128);
    bits.write_bits(u32::from(is_final), 1);
    bits.write_bits(2, 2); // BTYPE = 10 (dynamic)
    bits.write_bits((hlit - 257) as u32, 5);
    bits.write_bits((hdist - 1) as u32, 5);
    bits.write_bits((hclen - 4) as u32, 4);

    for &order_sym in &CODELEN_ORDER[..hclen] {
        bits.write_bits(u32::from(cl_lens[order_sym]), 3);
    }

    for &(sym, extra) in &rle {
        let (c, cl) = cl_codes[sym as usize];
        bits.write_bits(u32::from(c), u32::from(cl));
        match sym {
            16 => bits.write_bits(u32::from(extra), 2),
            17 => bits.write_bits(u32::from(extra), 3),
            18 => bits.write_bits(u32::from(extra), 7),
            _ => {}
        }
    }

    for &tok in tokens {
        match tok {
            Token::Literal(b) => {
                let (c, cl) = litlen_codes[b as usize];
                bits.write_bits(u32::from(c), u32::from(cl));
            }
            Token::Match(len, dist) => {
                let (lsym, leb, lev) = tables.len_sym[len as usize];
                let (lc, lcl) = litlen_codes[lsym as usize];
                bits.write_bits(u32::from(lc), u32::from(lcl));
                if leb > 0 {
                    bits.write_bits(u32::from(lev), u32::from(leb));
                }
                let (dsym, deb, dev) = encode_dist_parts(tables, dist as usize);
                let (dc, dcl) = dist_codes[dsym as usize];
                bits.write_bits(u32::from(dc), u32::from(dcl));
                if deb > 0 {
                    bits.write_bits(u32::from(dev), u32::from(deb));
                }
            }
        }
    }

    let (eob_c, eob_cl) = litlen_codes[256];
    bits.write_bits(u32::from(eob_c), u32::from(eob_cl));
    bits.finish_bytes()
}

fn emit_fixed_block(tokens: &[Token], is_final: bool, tables: &EncodeTables) -> (Vec<u8>, usize) {
    let mut bits = BitBuf::with_capacity(tokens.len() + 64);
    bits.write_bits(u32::from(is_final), 1);
    bits.write_bits(1, 2); // BTYPE = 01 (fixed)
    for &tok in tokens {
        match tok {
            Token::Literal(b) => {
                let (c, cl) = tables.fixed_litlen_codes[b as usize];
                bits.write_bits(u32::from(c), u32::from(cl));
            }
            Token::Match(len, dist) => {
                let (lsym, leb, lev) = tables.len_sym[len as usize];
                let (lc, lcl) = tables.fixed_litlen_codes[lsym as usize];
                bits.write_bits(u32::from(lc), u32::from(lcl));
                if leb > 0 {
                    bits.write_bits(u32::from(lev), u32::from(leb));
                }
                let (dsym, deb, dev) = encode_dist_parts(tables, dist as usize);
                let (dc, dcl) = tables.fixed_dist_codes[dsym as usize];
                bits.write_bits(u32::from(dc), u32::from(dcl));
                if deb > 0 {
                    bits.write_bits(u32::from(dev), u32::from(deb));
                }
            }
        }
    }
    let (eob_c, eob_cl) = tables.fixed_litlen_codes[256];
    bits.write_bits(u32::from(eob_c), u32::from(eob_cl));
    bits.finish_bytes()
}

fn lazy_greedy_tokens(chunk: &[u8], arena: &MatchArena) -> Vec<Token> {
    let n = chunk.len();
    let mut tokens = Vec::with_capacity(n / 2 + 16);
    let mut i = 0usize;
    while i < n {
        let best = arena.matches_at(i).last().copied();
        if let Some((mlen, mdist)) = best {
            let next_best = if i + 1 < n {
                arena.matches_at(i + 1).last().copied()
            } else {
                None
            };
            if let Some((nlen, _)) = next_best
                && nlen > mlen + 1
            {
                tokens.push(Token::Literal(chunk[i]));
                i += 1;
                continue;
            }
            tokens.push(Token::Match(mlen, mdist));
            i += mlen as usize;
        } else {
            tokens.push(Token::Literal(chunk[i]));
            i += 1;
        }
    }
    tokens
}

struct CostModel {
    litlen_fp: [u32; 286],
    dist_fp: [u32; 30],
    len_fp: [u32; 259],
}

impl CostModel {
    fn from_lengths(litlen_lens: &[u8], dist_lens: &[u8], tables: &EncodeTables) -> Self {
        let mut litlen_fp = [UNSEEN_SYMBOL_COST; 286];
        for (i, &l) in litlen_lens.iter().enumerate() {
            if l > 0 {
                litlen_fp[i] = u32::from(l) << 4;
            }
        }
        let mut dist_fp = [UNSEEN_SYMBOL_COST; 30];
        for (i, &l) in dist_lens.iter().enumerate() {
            if l > 0 {
                dist_fp[i] = u32::from(l) << 4;
            }
        }
        let mut len_fp = [UNSEEN_SYMBOL_COST; 259];
        for l in MIN_MATCH_LEN..=MAX_MATCH_LEN {
            let (lsym, leb, _) = tables.len_sym[l];
            len_fp[l] = litlen_fp[lsym as usize] + (u32::from(leb) << 4);
        }
        Self {
            litlen_fp,
            dist_fp,
            len_fp,
        }
    }
}

fn viterbi_shortest_tokens(
    chunk: &[u8],
    arena: &MatchArena,
    model: &CostModel,
    tables: &EncodeTables,
) -> Vec<Token> {
    let n = chunk.len();
    let mut costs = vec![u32::MAX; n + 1];
    let mut best_len = vec![1u16; n + 1];
    let mut best_dist = vec![0u16; n + 1];
    costs[0] = 0;

    for i in 0..n {
        let base_cost = costs[i];
        if base_cost == u32::MAX {
            continue;
        }

        let lit_cost = base_cost + model.litlen_fp[chunk[i] as usize];
        if lit_cost < costs[i + 1] {
            costs[i + 1] = lit_cost;
            best_len[i + 1] = 1;
            best_dist[i + 1] = 0;
        }

        let matches = arena.matches_at(i);
        if matches.is_empty() {
            continue;
        }
        let max_len = matches.last().unwrap().0 as usize;

        // Walk strictly increasing (len, dist) segments, relaxing sub-lengths for optimal
        // Huffman/lookahead alignment (skipping redundant interiors inside RLE `dist == 1, len == 258`).
        let mut prev_hi = MIN_MATCH_LEN - 1;
        for &(seg_hi_u16, dist_u16) in matches {
            let seg_hi = seg_hi_u16 as usize;
            let seg_lo = prev_hi + 1;
            let (dsym, deb, _) = encode_dist_parts(tables, dist_u16 as usize);
            let dcost = model.dist_fp[dsym as usize] + (u32::from(deb) << 4);

            if dist_u16 == 1 && seg_hi >= 128 {
                let c = base_cost + model.len_fp[seg_hi] + dcost;
                let dst = i + seg_hi;
                if c < costs[dst] {
                    costs[dst] = c;
                    best_len[dst] = seg_hi as u16;
                    best_dist[dst] = dist_u16;
                }
            } else {
                for l in seg_lo..=seg_hi {
                    let c = base_cost + model.len_fp[l] + dcost;
                    let dst = i + l;
                    if c < costs[dst] {
                        costs[dst] = c;
                        best_len[dst] = l as u16;
                        best_dist[dst] = dist_u16;
                    }
                }
            }
            if seg_hi == max_len {
                break;
            }
            prev_hi = seg_hi;
        }
    }

    let mut reversed = Vec::with_capacity(n / 2 + 16);
    let mut pos = n;
    while pos > 0 {
        let l = best_len[pos];
        let d = best_dist[pos];
        if l <= 1 {
            pos -= 1;
            reversed.push(Token::Literal(chunk[pos]));
        } else {
            pos -= l as usize;
            reversed.push(Token::Match(l, d));
        }
    }
    reversed.reverse();
    reversed
}

enum EncodedChunk {
    Bitstream {
        bytes: Vec<u8>,
        bits: usize,
        start: usize,
        end: usize,
        is_final: bool,
    },
    RawStored {
        start: usize,
        end: usize,
        is_final: bool,
    },
}

fn encode_chunk_optimal(
    input: &[u8],
    start: usize,
    end: usize,
    is_final: bool,
    iterations: usize,
) -> EncodedChunk {
    let tables = encode_tables();
    let dict_start = start.saturating_sub(WINDOW_SIZE);
    let base = start - dict_start;
    let chunk = &input[start..end];
    let max_chain = if iterations >= 3 { 512 } else { 256 };

    let arena = MatchArena::build(&input[dict_start..end], base, max_chain);

    // Round 0: lazy-greedy seed
    let greedy = lazy_greedy_tokens(chunk, &arena);
    let (mut cur_ll_freq, mut cur_d_freq) = token_frequencies(&greedy, tables);
    let mut best_litlen_lens = length_limited_huffman_lengths(&cur_ll_freq, 15);
    let mut best_dist_lens = length_limited_huffman_lengths(&cur_d_freq, 15);
    let (mut best_bytes, mut best_bits) = emit_dynamic_block(
        &greedy,
        &best_litlen_lens,
        &best_dist_lens,
        is_final,
        tables,
    );

    let (fixed_bytes, fixed_bits) = emit_fixed_block(&greedy, is_final, tables);
    if fixed_bits < best_bits {
        best_bytes = fixed_bytes;
        best_bits = fixed_bits;
    }

    for _ in 0..iterations {
        let model = CostModel::from_lengths(&best_litlen_lens, &best_dist_lens, tables);
        let dp_tokens = viterbi_shortest_tokens(chunk, &arena, &model, tables);
        let (ll_freq, d_freq) = token_frequencies(&dp_tokens, tables);
        let ll_lens = length_limited_huffman_lengths(&ll_freq, 15);
        let d_lens = length_limited_huffman_lengths(&d_freq, 15);
        let (dyn_bytes, dyn_bits) =
            emit_dynamic_block(&dp_tokens, &ll_lens, &d_lens, is_final, tables);
        if dyn_bits < best_bits {
            best_bytes = dyn_bytes;
            best_bits = dyn_bits;
        }
        let (fix_bytes, fix_bits) = emit_fixed_block(&dp_tokens, is_final, tables);
        if fix_bits < best_bits {
            best_bytes = fix_bytes;
            best_bits = fix_bits;
        }
        cur_ll_freq = ll_freq;
        cur_d_freq = d_freq;
        best_litlen_lens = ll_lens;
        best_dist_lens = d_lens;
    }
    let _ = (cur_ll_freq, cur_d_freq);

    // Sub-block worst-case stored overhead for ceil(chunk.len() / 65535) stored blocks (up to 42 bits each).
    let stored_subblocks = chunk.len().div_ceil(65_535).max(1);
    let stored_worst_bits = stored_subblocks * 42 + chunk.len() * 8;
    if best_bits >= stored_worst_bits {
        return EncodedChunk::RawStored {
            start,
            end,
            is_final,
        };
    }

    EncodedChunk::Bitstream {
        bytes: best_bytes,
        bits: best_bits,
        start,
        end,
        is_final,
    }
}

struct BitStitcher {
    out: Vec<u8>,
    buf: u64,
    bits: u32,
}

impl BitStitcher {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            buf: 0,
            bits: 0,
        }
    }

    #[inline(always)]
    fn push_bits(&mut self, val: u64, nbits: u32) {
        self.buf |= val << self.bits;
        self.bits += nbits;
        while self.bits >= 8 {
            self.out.push(self.buf as u8);
            self.buf >>= 8;
            self.bits -= 8;
        }
    }

    fn append_bitstream(&mut self, bytes: &[u8], total_bits: usize) {
        if self.bits == 0 && total_bits % 8 == 0 {
            self.out.extend_from_slice(&bytes[..total_bits / 8]);
            return;
        }
        let full_bytes = total_bits / 8;
        for &b in &bytes[..full_bytes] {
            self.push_bits(u64::from(b), 8);
        }
        let rem = total_bits % 8;
        if rem > 0 {
            let mask = (1u64 << rem) - 1;
            self.push_bits(u64::from(bytes[full_bytes]) & mask, rem as u32);
        }
    }

    fn append_stored_slice(&mut self, data: &[u8], is_final_chunk: bool) {
        let sub_count = data.len().div_ceil(65_535).max(1);
        for (i, part) in data.chunks(65_535).enumerate() {
            let bfinal = u64::from(is_final_chunk && i + 1 == sub_count);
            self.push_bits(bfinal, 1);
            self.push_bits(0, 2); // BTYPE = 00 (stored)
            if self.bits > 0 {
                self.out.push(self.buf as u8);
                self.buf = 0;
                self.bits = 0;
            }
            let len = part.len() as u16;
            self.out.extend_from_slice(&len.to_le_bytes());
            self.out.extend_from_slice(&(!len).to_le_bytes());
            self.out.extend_from_slice(part);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            self.out.push(self.buf as u8);
        }
        self.out
    }
}

/// Compresses `input` into a standard RFC 1951 raw DEFLATE stream via shortest-path Viterbi DAG
/// optimal parsing across 128 KiB blocks (preserving the full 32 KiB cross-block dictionary window).
pub(crate) fn compress_raw_deflate_optimal(
    input: &[u8],
    iterations: usize,
    parallel: bool,
) -> Vec<u8> {
    if input.is_empty() {
        return vec![0x03, 0x00];
    }

    let num_chunks = input.len().div_ceil(OPTIMAL_BLOCK_BYTES);
    let ranges: Vec<(usize, usize, bool)> = (0..num_chunks)
        .map(|idx| {
            let s = idx * OPTIMAL_BLOCK_BYTES;
            let e = (s + OPTIMAL_BLOCK_BYTES).min(input.len());
            (s, e, idx + 1 == num_chunks)
        })
        .collect();

    let encoded_chunks: Vec<EncodedChunk> = if parallel && num_chunks > 1 {
        ranges
            .into_par_iter()
            .map(|(s, e, is_final)| encode_chunk_optimal(input, s, e, is_final, iterations))
            .collect()
    } else {
        ranges
            .into_iter()
            .map(|(s, e, is_final)| encode_chunk_optimal(input, s, e, is_final, iterations))
            .collect()
    };

    let total_est: usize = encoded_chunks
        .iter()
        .map(|c| match c {
            EncodedChunk::Bitstream { bits, .. } => bits.div_ceil(8),
            EncodedChunk::RawStored { start, end, .. } => (end - start) + 16,
        })
        .sum();
    let mut stitcher = BitStitcher::new(total_est + 16);

    for chunk in encoded_chunks {
        match chunk {
            EncodedChunk::Bitstream {
                bytes,
                bits,
                start,
                end,
                is_final,
            } => {
                let slice_len = end - start;
                let align_pad = ((8 - ((stitcher.bits + 3) & 7)) & 7) as usize;
                let sub_count = slice_len.div_ceil(65_535).max(1);
                let exact_stored_bits = 3 + align_pad + 32 + (sub_count - 1) * 40 + slice_len * 8;
                if bits < exact_stored_bits {
                    stitcher.append_bitstream(&bytes, bits);
                } else {
                    stitcher.append_stored_slice(&input[start..end], is_final);
                }
            }
            EncodedChunk::RawStored {
                start,
                end,
                is_final,
            } => {
                stitcher.append_stored_slice(&input[start..end], is_final);
            }
        }
    }

    stitcher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::read::DeflateDecoder;
    use libdeflater::{CompressionLvl, Compressor, Decompressor};
    use std::io::Read;

    fn verify_all_decoders(compressed: &[u8], expected: &[u8]) {
        let mut flate_out = Vec::new();
        DeflateDecoder::new(compressed)
            .read_to_end(&mut flate_out)
            .expect("flate2 decode");
        assert_eq!(flate_out, expected, "flate2 mismatch");

        let mut libdef_out = vec![0u8; expected.len().max(1)];
        let mut dec = Decompressor::new();
        let n = dec
            .deflate_decompress(compressed, &mut libdef_out)
            .expect("libdeflater decode");
        assert_eq!(&libdef_out[..n], expected, "libdeflater mismatch");

        if expected.len() >= 1024 * 1024 {
            let mut hasher = crc32fast::Hasher::new();
            hasher.update(expected);
            let expected_crc = hasher.finalize();
            if let Some(res) = crate::archive::codecs::deflate_rapid::try_test_zip_deflate_rapid(
                compressed,
                expected.len() as u64,
                expected_crc,
            ) {
                res.expect("deflate_rapid decode");
            }
        }
    }

    #[test]
    fn optimal_deflate_roundtrips_edge_cases_and_multichunk_cross_block_matches() {
        verify_all_decoders(&compress_raw_deflate_optimal(b"", 2, false), b"");
        verify_all_decoders(&compress_raw_deflate_optimal(b"Z", 2, false), b"Z");

        let zeros = vec![0u8; 512 * 1024];
        let comp_zeros = compress_raw_deflate_optimal(&zeros, 2, true);
        verify_all_decoders(&comp_zeros, &zeros);

        // Incompressible pseudo-random payload triggers Stored fallback inside multi-chunk stitching.
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut random_data = Vec::with_capacity(280 * 1024);
        while random_data.len() < 280 * 1024 {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            random_data.extend_from_slice(&state.to_le_bytes());
        }
        let comp_rand = compress_raw_deflate_optimal(&random_data, 2, true);
        verify_all_decoders(&comp_rand, &random_data);
        assert!(comp_rand.len() <= random_data.len() + 64);

        // Multi-chunk 2.5 MiB mixed source + JSON crossing multiple 128 KiB boundaries + rapid decoder.
        let mut mixed = Vec::with_capacity(2_560 * 1024);
        for i in 0..60_000u32 {
            let line = format!(
                "{{\"seq\":{i},\"path\":\"src/archive/codecs/deflate_optimal.rs\",\"lvl\":{},\"ok\":true}}\n",
                i % 13
            );
            mixed.extend_from_slice(line.as_bytes());
        }
        mixed.truncate(2_560 * 1024);
        let comp_mixed = compress_raw_deflate_optimal(&mixed, 3, true);
        verify_all_decoders(&comp_mixed, &mixed);
    }

    #[test]
    fn optimal_deflate_beats_libdeflater_l6_and_zlib_l9_size() {
        let mut payload = Vec::with_capacity(192 * 1024);
        for i in 0..2400u32 {
            let row = format!(
                "2026-12-10T01:45:{:02}Z worker={:02} op=deflate_optimal bucket={} bytes={}\n",
                i % 60,
                i % 16,
                if i % 3 == 0 { "code" } else { "telemetry" },
                (i * 17) % 4096
            );
            payload.extend_from_slice(row.as_bytes());
        }

        let opt_comp = compress_raw_deflate_optimal(&payload, 2, true);
        verify_all_decoders(&opt_comp, &payload);

        let mut comp6 = Compressor::new(CompressionLvl::new(6).unwrap());
        let mut buf6 = vec![0u8; comp6.deflate_compress_bound(payload.len())];
        let len6 = comp6.deflate_compress(&payload, &mut buf6).unwrap();

        let mut comp_zlib9 =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        std::io::Write::write_all(&mut comp_zlib9, &payload).unwrap();
        let len_zlib9 = comp_zlib9.finish().unwrap().len();

        assert!(
            opt_comp.len() < len6 && opt_comp.len() < len_zlib9,
            "expected optimal ({}) < libdeflater L6 ({len6}) and zlib L9 ({len_zlib9})",
            opt_comp.len()
        );
    }
}
