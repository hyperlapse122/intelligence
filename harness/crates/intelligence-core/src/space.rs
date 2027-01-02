pub use harness_protocol::valid_id;

/// Accept one quoted, non-negative decimal revision on either host.
pub fn revision<T: std::str::FromStr>(header: &str) -> Option<T> {
    let value = header.strip_prefix('"')?.strip_suffix('"')?;
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}
