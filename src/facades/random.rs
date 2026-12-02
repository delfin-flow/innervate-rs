//! Random nonce/identity bytes from the OS (the one place `/dev/urandom` is read).

/// `n` random bytes as lowercase hex (used for instance ids and approval tokens).
pub fn hex(n: usize) -> String {
    let mut buf = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut buf);
    } else {
        // Fallback: time + pid still yields an unpredictable-enough nonce for note 03.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        // Fill only what `buf` holds: `hex(n)` is public, so any `n` (including `< 8`) must
        // be safe — an approval token is never worth a panic.
        let seed = (now ^ (std::process::id() as u64)).to_be_bytes();
        for (slot, byte) in buf.iter_mut().zip(seed.iter()) {
            *slot = *byte;
        }
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}
