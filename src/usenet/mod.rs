//! Shared Usenet engine for playback and standalone PoC commands.
//! USENET_HEDGE_MS sets the delay before trying another provider (default 400 ms, maximum 8000).
//! probe uses USENET_POC_PROVIDERS or ./providers.toml if present. Without
//! either it only classifies the NZB. USENET_POC_PICK selects by filename substring.
//! The selected RAR file must use STORE. Segment numbers must follow yEnc byte order.
//! Only complete articles are cached and checked against trailer checksums.
pub(crate) mod native;
mod nntp;
mod nzb;
mod par2;
pub mod poc;
pub(crate) mod providers;
mod rar;
mod rar_crypto;
mod reader;
#[cfg(test)]
mod tests;
mod yenc;
