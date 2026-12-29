//! Source shared by the two Luau SDKs, with no runtime dependency.

pub const PURE: &str = include_str!("pure.luau");

/// Luau type declarations (`heiko.d.luau`) for the client Luau SDK.
pub const CLIENT_TYPES: &str = include_str!("heiko.d.luau");

/// Type declarations merged with the base test SDK by the package tool.
pub const FIXTURE_TEST_TYPES: &str = include_str!("fixture_test_types.luau");

/// Joins a role's SDK with the common source at compile time.
pub const fn with_prelude<const N: usize>(role: &str) -> [u8; N] {
    let mut source = [0; N];
    let prefix = PURE.as_bytes();
    let role = role.as_bytes();
    assert!(N == prefix.len() + role.len());
    let mut offset = 0;
    while offset < prefix.len() {
        source[offset] = prefix[offset];
        offset += 1;
    }
    let mut index = 0;
    while index < role.len() {
        source[offset + index] = role[index];
        index += 1;
    }
    source
}

#[cfg(test)]
mod tests {
    use super::PURE;

    #[test]
    fn pure_prelude_is_strict_and_newline_terminated() {
        assert!(PURE.starts_with("--!strict\n"));
        assert!(PURE.ends_with('\n'));
    }
}
