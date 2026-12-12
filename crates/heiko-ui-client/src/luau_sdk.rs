//! Source shared by the two Luau SDKs, with no runtime dependency.

pub const PURE: &str = include_str!("pure.luau");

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
