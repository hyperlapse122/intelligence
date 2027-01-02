/// The address is not the plain HTTPS origin of a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidAddress;

/// The URL for commands of the server that a person typed in. Only `https`, a host and a port
/// are allowed, so that a pasted link cannot carry credentials or lead somewhere else.
pub fn command_url(address: &str) -> Result<String, InvalidAddress> {
    let address = address.trim();
    let (scheme, rest) = address.split_once("://").ok_or(InvalidAddress)?;
    let authority = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !authority.ends_with(']') => (host, Some(port)),
        _ => (authority, None),
    };
    let port_is_valid = port.is_none_or(|port| {
        port.bytes().all(|b| b.is_ascii_digit()) && port.parse::<u16>().is_ok_and(|port| port > 0)
    });
    let host_is_valid = match host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        Some(ip) => ip.parse::<std::net::Ipv6Addr>().is_ok(),
        None => {
            !host.is_empty()
                && host
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '.'))
        }
    };
    if scheme.eq_ignore_ascii_case("https") && port_is_valid && host_is_valid {
        Ok(format!("https://{authority}/v1/commands"))
    } else {
        Err(InvalidAddress)
    }
}
