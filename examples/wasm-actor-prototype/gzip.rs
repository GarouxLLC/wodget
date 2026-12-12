//! Minimal, zero-dependency, `#[forbid(unsafe_code)]` RFC 1952 gzip encoder
//! (CRC-32 + LZ77 hash-chain + RFC 1951 fixed Huffman DEFLATE) for exact,
//! deterministic bundle-size comparisons across Classic JS+SES and WASM-Actor
//! artifacts without adding external crates or scripting dependencies.

const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut j = 0;
        while j < 8 {
            c = if (c & 1) != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            j += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc = CRC32_TABLE[((crc ^ u32::from(b)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

struct BitWriter {
    out: Vec<u8>,
    bit_buf: u64,
    bit_len: u32,
}

impl BitWriter {
    fn new(cap: usize) -> Self {
        Self {
            out: Vec::with_capacity(cap),
            bit_buf: 0,
            bit_len: 0,
        }
    }

    fn write_bits(&mut self, bits: u32, count: u32) {
        self.bit_buf |= u64::from(bits) << self.bit_len;
        self.bit_len += count;
        while self.bit_len >= 8 {
            self.out.push((self.bit_buf & 0xFF) as u8);
            self.bit_buf >>= 8;
            self.bit_len -= 8;
        }
    }

    fn write_huff_msb(&mut self, code: u32, bits: u32) {
        let mut rev = 0u32;
        for i in 0..bits {
            if (code & (1 << (bits - 1 - i))) != 0 {
                rev |= 1 << i;
            }
        }
        self.write_bits(rev, bits);
    }

    fn write_fixed_lit(&mut self, sym: u32) {
        if sym <= 143 {
            self.write_huff_msb(0x30 + sym, 8);
        } else if sym <= 255 {
            self.write_huff_msb(0x190 + (sym - 144), 9);
        } else if sym <= 279 {
            self.write_huff_msb(sym - 256, 7);
        } else {
            self.write_huff_msb(0xC0 + (sym - 280), 8);
        }
    }

    fn write_match(&mut self, len: usize, dist: usize) {
        const LEN_BASE: [usize; 29] = [
            3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99,
            115, 131, 163, 195, 227, 258,
        ];
        const LEN_EXTRA: [u32; 29] = [
            0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
        ];
        const DIST_BASE: [usize; 30] = [
            1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025,
            1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
        ];
        const DIST_EXTRA: [u32; 30] = [
            0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12,
            12, 13, 13,
        ];

        let mut li = 28;
        while li > 0 && LEN_BASE[li] > len {
            li -= 1;
        }
        self.write_fixed_lit(257 + li as u32);
        if LEN_EXTRA[li] > 0 {
            self.write_bits((len - LEN_BASE[li]) as u32, LEN_EXTRA[li]);
        }

        let mut di = 29;
        while di > 0 && DIST_BASE[di] > dist {
            di -= 1;
        }
        self.write_huff_msb(di as u32, 5);
        if DIST_EXTRA[di] > 0 {
            self.write_bits((dist - DIST_BASE[di]) as u32, DIST_EXTRA[di]);
        }
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bit_len > 0 {
            self.out.push((self.bit_buf & 0xFF) as u8);
        }
        self.out
    }
}

fn hash3(data: &[u8], i: usize) -> usize {
    let v =
        (usize::from(data[i]) << 10) ^ (usize::from(data[i + 1]) << 5) ^ usize::from(data[i + 2]);
    v & 0x7FFF
}

/// Compresses `input` into a valid RFC 1952 gzip stream.
pub fn compress_gzip(input: &[u8]) -> Vec<u8> {
    let mut bw = BitWriter::new(input.len() / 2 + 32);
    // Gzip header (10 bytes): ID1, ID2, CM=8 (DEFLATE), FLG=0, MTIME=0, XFL=0, OS=255
    bw.out
        .extend_from_slice(&[0x1F, 0x8B, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xFF]);

    // Single final fixed-Huffman DEFLATE block (BFINAL=1, BTYPE=01)
    bw.write_bits(1, 1);
    bw.write_bits(1, 2);

    const HASH_SIZE: usize = 32_768;
    const WINDOW_SIZE: usize = 32_768;
    const WINDOW_MASK: usize = WINDOW_SIZE - 1;
    const MAX_CHAIN: usize = 48;

    let mut head = vec![u32::MAX; HASH_SIZE];
    let mut prev = vec![u32::MAX; WINDOW_SIZE];

    let mut i = 0usize;
    let n = input.len();
    while i < n {
        let mut best_len = 0usize;
        let mut best_dist = 0usize;

        if i + 3 <= n {
            let h = hash3(input, i);
            let mut cur = head[h];
            let mut chain = 0usize;
            while cur != u32::MAX && chain < MAX_CHAIN {
                let pos = cur as usize;
                let dist = i.saturating_sub(pos);
                if dist == 0 || dist > WINDOW_SIZE {
                    break;
                }
                let max_l = (n - i).min(258);
                if best_len < max_l && input[pos + best_len] == input[i + best_len] {
                    let mut l = 0usize;
                    while l < max_l && input[pos + l] == input[i + l] {
                        l += 1;
                    }
                    if l >= 3 && l > best_len {
                        best_len = l;
                        best_dist = dist;
                        if best_len == max_l {
                            break;
                        }
                    }
                }
                cur = prev[pos & WINDOW_MASK];
                chain += 1;
            }
            prev[i & WINDOW_MASK] = head[h];
            head[h] = i as u32;
        }

        if best_len >= 3 {
            bw.write_match(best_len, best_dist);
            let end = (i + best_len).min(n);
            let mut j = i + 1;
            while j < end && j + 3 <= n {
                let h = hash3(input, j);
                prev[j & WINDOW_MASK] = head[h];
                head[h] = j as u32;
                j += 1;
            }
            i += best_len;
        } else {
            bw.write_fixed_lit(u32::from(input[i]));
            i += 1;
        }
    }

    // End of block (256)
    bw.write_fixed_lit(256);
    let mut out = bw.finish();
    out.extend_from_slice(&crc32(input).to_le_bytes());
    out.extend_from_slice(&(input.len() as u32).to_le_bytes());
    out
}

/// Returns the compressed gzip byte count of `input`.
pub fn gzip_size(input: &[u8]) -> usize {
    compress_gzip(input).len()
}
