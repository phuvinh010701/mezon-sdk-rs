//! `ApiRequestEvent` indices. The index is the 0-based position in the upstream `ApiNameEnum`
//! and is a server contract (append-only upstream). Source: `docs/parity/api_name_index.txt`,
//! generated from the TypeScript SDK on 2026-12-18; regenerate when upstream appends entries.

const TABLE: &str = include_str!("../../../../docs/parity/api_name_index.txt");

/// Look up the wire index for an RPC name (e.g. `"UpdateChannelMessage"` → 181).
pub(crate) fn index_of(name: &str) -> Option<i32> {
    TABLE.lines().find_map(|l| {
        let (i, n) = l.split_once(' ')?;
        (n == name).then(|| i.parse().ok()).flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_indices_match_the_server_contract() {
        for (name, idx) in [
            ("ListChannelDescs", 0),
            ("UpdateChannelMessage", 181),
            ("DeleteChannelMessage", 182),
            ("GenerateMeetToken", 165),
            ("GetStreamPlayback", 213),
            ("LinkCDNFile", 214),
            ("GetQuickReactionSetting", 229),
            ("ListClanBadges", 231),
            ("UpdateClanBadges", 232),
        ] {
            assert_eq!(index_of(name), Some(idx), "{name}");
        }
        assert_eq!(index_of("Nope"), None);
        assert_eq!(TABLE.lines().count(), 233);
    }
}
