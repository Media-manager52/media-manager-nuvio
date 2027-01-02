//! RFC 1321, for PAR2 packet and slice checksums.
const K: [u32; 64] = [
    0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1,
    0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x2441453,
    0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942,
    0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x4881d05,
    0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d,
    0x85845dd1, 0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
];
pub(super) fn md5(input: &[u8]) -> [u8; 16] {
    let mut state = [0x67452301u32, 0xefcdab89, 0x98badcfe, 0x10325476];
    let blocks = input.chunks_exact(64);
    let tail = blocks.remainder();
    let mut pad = [0; 128];
    pad[..tail.len()].copy_from_slice(tail);
    pad[tail.len()] = 128;
    let n = if tail.len() < 56 { 64 } else { 128 };
    pad[n - 8..n].copy_from_slice(&(input.len() as u64 * 8).to_le_bytes());
    for block in blocks.chain(pad[..n].chunks_exact(64)) {
        let words: [u32; 16] = std::array::from_fn(|i| u32::from_le_bytes(block[4 * i..4 * i + 4].try_into().unwrap()));
        let [mut a, mut b, mut c, mut d] = state;
        for i in 0..64 {
            let (f, j, s) = match i {
                0..16 => ((b & c) | (!b & d), i, [7, 12, 17, 22]),
                16..32 => ((d & b) | (!d & c), 5 * i + 1, [5, 9, 14, 20]),
                32..48 => (b ^ c ^ d, 3 * i + 5, [4, 11, 16, 23]),
                _ => (c ^ (b | !d), 7 * i, [6, 10, 15, 21]),
            };
            let x = a.wrapping_add(f).wrapping_add(K[i]).wrapping_add(words[j % 16]);
            [a, b, c, d] = [d, b.wrapping_add(x.rotate_left(s[i % 4])), b, c];
        }
        for (h, x) in state.iter_mut().zip([a, b, c, d]) {
            *h = h.wrapping_add(x);
        }
    }
    let mut result = [0; 16];
    for (out, x) in result.chunks_exact_mut(4).zip(state) {
        out.copy_from_slice(&x.to_le_bytes());
    }
    result
}
