use anyhow::{Result, ensure};
use ring::pbkdf2;
use sha2::{Digest, Sha256};
use std::ffi::{c_int, c_void};
use subtle::ConstantTimeEq;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Cipher {
    pub legacy: bool,
    pub key: [u8; 32],
    pub iv: [u8; 16],
}

pub fn derive(password: &str, count: u8, salt: &[u8], check: Option<&[u8]>) -> Result<[u8; 32]> {
    ensure!(count <= 20, "invalid RAR5 KDF count");
    let rounds = 1u32 << count;
    let mut key = [0; 32];
    let derive = |n: u32, buf: &mut [u8]| {
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, n.try_into().unwrap(), salt, password.as_bytes(), buf);
    };
    if let Some(expected) = check {
        // RAR5 continues PBKDF2 for two sets of 16 rounds after the AES key.
        derive(rounds + 32, &mut key);
        let mut actual = [0; 12];
        for (i, b) in key.iter().enumerate() {
            actual[i % 8] ^= b;
        }
        let hash = Sha256::digest(&actual[..8]);
        actual[8..].copy_from_slice(&hash[..4]);
        ensure!(bool::from(actual.ct_eq(expected)), "incorrect RAR5 password or damaged password check");
    }
    derive(rounds, &mut key);
    Ok(key)
}

#[link(name = "crypto")]
unsafe extern "C" {
    fn EVP_CIPHER_CTX_new() -> *mut c_void;
    fn EVP_CIPHER_CTX_free(ctx: *mut c_void);
    fn EVP_aes_128_cbc() -> *const c_void;
    fn EVP_aes_256_cbc() -> *const c_void;
    fn EVP_DecryptInit_ex(ctx: *mut c_void, cipher: *const c_void, engine: *mut c_void, key: *const u8, iv: *const u8) -> c_int;
    fn EVP_CIPHER_CTX_set_padding(ctx: *mut c_void, pad: c_int) -> c_int;
    fn EVP_DecryptUpdate(ctx: *mut c_void, out: *mut u8, written: *mut c_int, data: *const u8, len: c_int) -> c_int;
}

// RAR 3.x/4.x uses a cumulative SHA-1 digest with 16 IV samples.
pub fn legacy(password: Option<&str>, salt: &[u8]) -> Result<Cipher> {
    use ring::digest::{Context, SHA1_FOR_LEGACY_USE_ONLY};
    let mut input: Vec<_> =
        password.ok_or_else(|| anyhow::anyhow!("missing RAR4 password in NZB"))?.encode_utf16().flat_map(u16::to_le_bytes).collect();
    input.extend_from_slice(salt);
    let mut digest = Context::new(&SHA1_FOR_LEGACY_USE_ONLY);
    let mut iv = [0; 16];
    for i in 0u32..0x40000 {
        digest.update(&input);
        digest.update(&i.to_le_bytes()[..3]);
        if i % 0x4000 == 0 {
            iv[i as usize / 0x4000] = digest.clone().finish().as_ref()[19];
        }
    }
    let mut key = [0; 32];
    key[..16].copy_from_slice(&digest.finish().as_ref()[..16]);
    for word in key[..16].as_chunks_mut::<4>().0 {
        word.reverse();
    }
    Ok(Cipher { key, iv, legacy: true })
}

pub fn decrypt(cipher: &Cipher, iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>> {
    ensure!(data.len().is_multiple_of(16), "unaligned RAR ciphertext");
    let len = c_int::try_from(data.len())?;
    let mut out = vec![0; data.len() + 16];
    let mut written = 0;
    // SAFETY: fresh context, fixed AES key and IV lengths, disjoint buffers
    // with an extra output block. Without padding all full blocks emit immediately.
    unsafe {
        let ctx = EVP_CIPHER_CTX_new();
        ensure!(!ctx.is_null(), "cannot allocate AES context");
        let aes = if cipher.legacy { EVP_aes_128_cbc() } else { EVP_aes_256_cbc() };
        let ok = EVP_DecryptInit_ex(ctx, aes, std::ptr::null_mut(), cipher.key.as_ptr(), iv.as_ptr()) == 1
            && EVP_CIPHER_CTX_set_padding(ctx, 0) == 1
            && EVP_DecryptUpdate(ctx, out.as_mut_ptr(), &mut written, data.as_ptr(), len) == 1;
        EVP_CIPHER_CTX_free(ctx);
        ensure!(ok && written == len, "RAR AES decryption failed");
    }
    out.truncate(data.len());
    Ok(out)
}
