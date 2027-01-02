//! The one secret a page needs: minted at start, printed with the address.
//!
//! See `docs/notes/webui-token.md`.

use rand::RngCore;

/// Sixteen random bytes as thirty-two hexadecimal characters.
///
/// # Invariant
///
/// Every process mints its own token, so a URL from an earlier run answers nothing.
pub fn mint() -> String {
    let mut bytes = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut bytes);
    let mut out = String::with_capacity(32);
    for byte in bytes {
        for nibble in [byte >> 4, byte & 0x0f] {
            out.push(char::from_digit(nibble as u32, 16).unwrap_or('0'));
        }
    }
    out
}

/// Whether a presented token is the one this process minted.
///
/// # Invariant
///
/// Both values are read whole before the answer is known, so how long the check takes
/// says nothing about how much of a guess was right. See `docs/notes/webui-token.md`.
pub fn matches(given: &str, expected: &str) -> bool {
    let a = given.as_bytes();
    let b = expected.as_bytes();
    let mut acc = a.len() ^ b.len();
    // No early exit, and a pad byte no hexadecimal token contains: both lengths count.
    for index in 0..a.len().max(b.len()) {
        let x = a.get(index).copied().unwrap_or(0xff);
        let y = b.get(index).copied().unwrap_or(0xff);
        acc |= (x ^ y) as usize;
    }
    acc == 0
}
