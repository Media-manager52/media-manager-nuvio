//! PAR2 GF(2^16), matching gopar-turbo/gf2p16 (generator 3, modulus 0x1100b).
use anyhow::{Result, ensure};
use std::sync::LazyLock;

struct Field {
    log: Vec<usize>,
    exp: Vec<u16>,
    bases: Vec<u16>,
}
static FIELD: LazyLock<Field> = LazyLock::new(|| {
    let mut log = vec![0; 65536];
    let mut exp = Vec::with_capacity(131070);
    let mut x = 1u32;
    for i in 0..65535 {
        log[x as usize] = i;
        exp.push(x as u16);
        x ^= x << 1;
        if x >= 65536 {
            x ^= 0x1100b;
        }
    }
    exp.extend_from_within(..);
    // PAR2 uses powers of 2 whose exponents are coprime to 65535.
    let bases = (1..65535).filter(|i| [3, 5, 17, 257].iter().all(|p| i % p != 0)).map(|i| exp[i * log[2] % 65535]).collect();
    Field { log, exp, bases }
});
fn mul(a: u16, b: u16) -> u16 {
    if a == 0 || b == 0 {
        return 0;
    }
    let f = &*FIELD;
    f.exp[f.log[a as usize] + f.log[b as usize]]
}
pub(super) fn coeff(j: usize, e: u32) -> u16 {
    let f = &*FIELD;
    f.exp[f.log[f.bases[j] as usize] * (e % 65535) as usize % 65535]
}
pub(super) fn fold(dst: &mut [u8], src: &[u8], factor: u16) {
    let f = &*FIELD;
    if factor == 0 {
        return;
    }
    let offset = f.log[factor as usize];
    for (out, pair) in dst.as_chunks_mut::<2>().0.iter_mut().zip(src.as_chunks::<2>().0) {
        let x = u16::from_le_bytes([pair[0], pair[1]]);
        if x != 0 {
            let [lo, hi] = f.exp[offset + f.log[x as usize]].to_le_bytes();
            out[0] ^= lo;
            out[1] ^= hi;
        }
    }
}

// Incremental Gauss-Jordan on [A | I]. Keeping pivots in column order
// swaps rows as needed and lets a later exponent replace a dependent row.
pub(super) struct Solver {
    missing: Vec<usize>,
    pivots: Vec<Option<Vec<u16>>>,
    rows: Vec<(u32, Vec<u8>)>,
}
impl Solver {
    pub fn new(missing: Vec<usize>) -> Self {
        Self { pivots: vec![None; missing.len()], missing, rows: vec![] }
    }
    pub fn ready(&self) -> bool {
        self.rows.len() == self.missing.len()
    }
    pub fn add(&mut self, e: u32, payload: Vec<u8>) {
        let k = self.missing.len();
        if self.ready() {
            return;
        }
        let mut v = vec![0; 2 * k];
        v[k + self.rows.len()] = 1;
        for (i, &j) in self.missing.iter().enumerate() {
            v[i] = coeff(j, e);
        }
        for (i, row) in self.pivots.iter().enumerate() {
            if let Some(row) = row {
                let a = v[i];
                for (x, &y) in v.iter_mut().zip(row) {
                    *x ^= mul(a, y);
                }
            }
        }
        let Some(p) = v[..k].iter().position(|&x| x != 0) else { return };
        let inv = FIELD.exp[65535 - FIELD.log[v[p] as usize]];
        for x in &mut v {
            *x = mul(*x, inv);
        }
        for row in self.pivots.iter_mut().flatten() {
            let a = row[p];
            for (x, &y) in row.iter_mut().zip(&v) {
                *x ^= mul(a, y);
            }
        }
        self.pivots[p] = Some(v);
        self.rows.push((e, payload));
    }
    pub fn present(&mut self, j: usize, data: &[u8]) {
        for (e, row) in &mut self.rows {
            fold(row, data, coeff(j, *e));
        }
    }
    pub fn solve(self) -> Result<Vec<Vec<u8>>> {
        let k = self.missing.len();
        ensure!(self.ready(), "insufficient independent recovery slices: need {k}, got {}", self.rows.len());
        let mut result = Vec::new();
        for row in self.pivots.into_iter().flatten() {
            let mut out = vec![0; self.rows[0].1.len()];
            for (&factor, (_, data)) in row[k..].iter().zip(&self.rows) {
                fold(&mut out, data, factor);
            }
            result.push(out);
        }
        Ok(result)
    }
}
