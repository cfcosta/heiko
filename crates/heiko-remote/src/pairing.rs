//! The pairing code: what the computer shows as a QR code, and a phone
//! reads to find it, trust it and pair with it.
//!
//! It is a URI:
//!
//! ```text
//! heiko-pair://100.84.12.7:7443?host=cfcosta-desk&fp=<64 hex digits>&code=K7QM-2XPA
//! ```
//!
//! - the address the computer listens on;
//! - `host`, the computer's name, to show before anything connects;
//! - `fp`, the SHA-256 fingerprint of the computer's certificate, the
//!   only thing a phone trusts it by;
//! - `code`, the one-time secret the phone trades for a device token.

use std::{fmt, str::FromStr};

pub const SCHEME: &str = "heiko-pair";

/// Why a pairing code, or a part of one, did not read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ParseError {
    #[error("not a heiko pairing code")]
    Scheme,
    #[error("the pairing code has no {0}")]
    Missing(&'static str),
    #[error("`{0}` is not an address, such as 100.84.12.7:7443")]
    Address(String),
    #[error("`{0}` is not a port")]
    Port(String),
    #[error("a certificate fingerprint is 64 hexadecimal digits")]
    Fingerprint,
    #[error("a pairing code is 8 letters and digits, such as K7QM-2XPA")]
    Secret,
    #[error("the pairing code is not escaped properly")]
    Escape,
}

/// Where a computer listens: a name or an IP address, and a port.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address {
    /// A DNS name or an IP address; an IPv6 address without brackets.
    pub host: String,
    pub port: u16,
}

impl Address {
    /// The port heiko listens on unless the person picks another.
    pub const DEFAULT_PORT: u16 = 7443;

    /// Reads an address as a person types it: `host:port`, `[v6]:port`,
    /// or a host alone (an IPv6 address bare or in brackets), on the
    /// default port.
    pub fn typed(text: &str) -> Result<Self, ParseError> {
        let text = text.trim();
        let v6 = |host: &str| host.parse::<std::net::Ipv6Addr>().is_ok();
        let bracketed = text
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .filter(|host| v6(host));
        if let Some(host) = bracketed {
            return Self::new(host, Self::DEFAULT_PORT, text);
        }
        let bare = v6(text) || !text.contains(':');
        if bare && !text.is_empty() {
            return Self::new(text, Self::DEFAULT_PORT, text);
        }
        text.parse()
    }

    fn new(host: &str, port: u16, text: &str) -> Result<Self, ParseError> {
        let host = host.trim_start_matches('[').trim_end_matches(']');
        let valid = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-.:_".contains(c));
        if !valid || port == 0 {
            return Err(ParseError::Address(text.to_owned()));
        }
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }
}

impl FromStr for Address {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        let (host, port) = text
            .rsplit_once(':')
            .ok_or_else(|| ParseError::Address(text.to_owned()))?;
        // An IPv6 address needs its brackets, or its last group would
        // read as the port.
        if host.contains(':') && !(host.starts_with('[') && host.ends_with(']'))
        {
            return Err(ParseError::Address(text.to_owned()));
        }
        let port = port
            .parse()
            .map_err(|_| ParseError::Port(port.to_owned()))?;
        Self::new(host, port, text)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.contains(':') {
            write!(f, "[{}]:{}", self.host, self.port)
        } else {
            write!(f, "{}:{}", self.host, self.port)
        }
    }
}

/// The SHA-256 of a computer's certificate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    /// Lowercase hexadecimal, as the pairing code carries it.
    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(text: &str) -> Result<Self, ParseError> {
        let mut bytes = [0; 32];
        hex::decode_to_slice(text, &mut bytes)
            .map_err(|_| ParseError::Fingerprint)?;
        Ok(Self(bytes))
    }

    /// Enough to recognize it: `SHA-256 4F:A1:9C…E2`.
    pub fn short(&self) -> String {
        let [a, b, c, ..] = self.0;
        format!("SHA-256 {a:02X}:{b:02X}:{c:02X}…{:02X}", self.0[31])
    }

    /// All of it, in eight lines of four bytes, to compare by eye with
    /// what the computer shows.
    pub fn lines(&self) -> Vec<String> {
        self.0
            .chunks(4)
            .map(|line| {
                line.iter()
                    .map(|byte| format!("{byte:02X}"))
                    .collect::<Vec<_>>()
                    .join(":")
            })
            .collect()
    }
}

/// The one-time secret a phone trades for its device token: eight
/// letters and digits that do not read alike, shown as `K7QM-2XPA`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct PairingSecret(String);

impl PairingSecret {
    /// No 0 or O, no 1 or I: it may be typed from a screen.
    pub const ALPHABET: &str = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ";

    /// A new secret, from the system's random source.
    pub fn random() -> Self {
        let mut bytes = [0_u8; 8];
        crate::random(&mut bytes);
        let alphabet = Self::ALPHABET.as_bytes();
        // 32 letters: a byte's low five bits pick one, evenly.
        Self(
            bytes
                .iter()
                .map(|byte| char::from(alphabet[usize::from(byte & 31)]))
                .collect(),
        )
    }

    /// The secret as a person might type it: any case, with or without
    /// the dash and spaces.
    pub fn typed(text: &str) -> Result<Self, ParseError> {
        let secret: String = text
            .chars()
            .filter(|c| *c != '-' && !c.is_whitespace())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let valid = secret.len() == 8
            && secret.chars().all(|c| Self::ALPHABET.contains(c));
        if valid {
            Ok(Self(secret))
        } else {
            Err(ParseError::Secret)
        }
    }

    /// The eight characters, without the dash.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PairingSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", &self.0[..4], &self.0[4..])
    }
}

/// Never printed by accident.
impl fmt::Debug for PairingSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PairingSecret(…)")
    }
}

/// What a computer shows for a phone to pair with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingCode {
    pub address: Address,
    /// The computer's name, as its owner reads it.
    pub host: String,
    pub fingerprint: Fingerprint,
    pub secret: PairingSecret,
}

impl FromStr for PairingCode {
    type Err = ParseError;

    fn from_str(text: &str) -> Result<Self, ParseError> {
        let rest = text
            .trim()
            .strip_prefix(SCHEME)
            .and_then(|rest| rest.strip_prefix("://"))
            .ok_or(ParseError::Scheme)?;
        let (address, query) = rest.split_once('?').unwrap_or((rest, ""));
        let address = address.trim_end_matches('/').parse()?;
        let (mut host, mut fingerprint, mut secret) = (None, None, None);
        for pair in query.split('&').filter(|pair| !pair.is_empty()) {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            let value = unescape(value)?;
            match key {
                "host" => host = Some(value),
                "fp" => fingerprint = Some(Fingerprint::from_hex(&value)?),
                "code" => secret = Some(PairingSecret::typed(&value)?),
                // Later versions may add fields.
                _ => {}
            }
        }
        Ok(Self {
            address,
            host: host
                .filter(|host| !host.is_empty())
                .ok_or(ParseError::Missing("computer name"))?,
            fingerprint: fingerprint
                .ok_or(ParseError::Missing("certificate fingerprint"))?,
            secret: secret.ok_or(ParseError::Missing("pairing secret"))?,
        })
    }
}

impl fmt::Display for PairingCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{SCHEME}://{}?host={}&fp={}&code={}",
            self.address,
            escape(&self.host),
            self.fingerprint.to_hex(),
            self.secret,
        )
    }
}

// Addresses and fingerprints are kept as the strings they read as.

impl serde::Serialize for Address {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> serde::Deserialize<'de> for Address {
    fn deserialize<D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

impl serde::Serialize for Fingerprint {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_hex())
    }
}

impl<'de> serde::Deserialize<'de> for Fingerprint {
    fn deserialize<D: serde::Deserializer<'de>>(
        d: D,
    ) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Self::from_hex(&text).map_err(serde::de::Error::custom)
    }
}

impl<C> minicbor::Encode<C> for Address {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.str(&self.to_string())?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for Address {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        d.str()?
            .parse()
            .map_err(|err| minicbor::decode::Error::message(format!("{err}")))
    }
}

impl<C> minicbor::Encode<C> for Fingerprint {
    fn encode<W: minicbor::encode::Write>(
        &self,
        e: &mut minicbor::Encoder<W>,
        _ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        e.bytes(&self.0)?;
        Ok(())
    }
}

impl<'b, C> minicbor::Decode<'b, C> for Fingerprint {
    fn decode(
        d: &mut minicbor::Decoder<'b>,
        _ctx: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let bytes = d.bytes()?;
        let arr: [u8; 32] = bytes.try_into().map_err(|_| {
            minicbor::decode::Error::message("expected 32-byte Fingerprint")
        })?;
        Ok(Self(arr))
    }
}

/// Two hex digits as a byte; nothing else, not even a sign, as
/// `u8::from_str_radix` would take.
fn hex_byte(pair: &[u8]) -> Option<u8> {
    let mut out = [0u8; 1];
    hex::decode_to_slice(pair, &mut out).ok()?;
    Some(out[0])
}

/// Percent-escapes all but unreserved characters (RFC 3986).
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            escaped.push(byte as char);
        } else {
            escaped.push_str(&format!("%{byte:02X}"));
        }
    }
    escaped
}

fn unescape(text: &str) -> Result<String, ParseError> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let hex = tail.get(..2).ok_or(ParseError::Escape)?;
            bytes.push(hex_byte(hex).ok_or(ParseError::Escape)?);
            rest = &tail[2..];
        } else {
            bytes.push(if byte == b'+' { b' ' } else { byte });
            rest = tail;
        }
    }
    String::from_utf8(bytes).map_err(|_| ParseError::Escape)
}

#[cfg(test)]
mod tests {
    use hegel::{Generator as _, TestCase, generators as gs};

    use super::*;

    fn fingerprint() -> Fingerprint {
        let mut bytes = [0; 32];
        bytes[..3].copy_from_slice(&[0x4f, 0xa1, 0x9c]);
        bytes[31] = 0xe2;
        Fingerprint(bytes)
    }

    fn code() -> PairingCode {
        PairingCode {
            address: "100.84.12.7:7443".parse().unwrap(),
            host: "cfcosta-desk".into(),
            fingerprint: fingerprint(),
            secret: PairingSecret::typed("K7QM-2XPA").unwrap(),
        }
    }

    #[test]
    fn reads_what_the_computer_shows() {
        let text = format!(
            "heiko-pair://100.84.12.7:7443?host=cfcosta-desk&fp={}&code=K7QM-2XPA",
            fingerprint().to_hex()
        );
        assert_eq!(text.parse(), Ok(code()));
        assert_eq!(code().to_string(), text);
    }

    #[test]
    fn a_fingerprint_reads_short_and_whole() {
        assert_eq!(fingerprint().short(), "SHA-256 4F:A1:9C…E2");
        let lines = fingerprint().lines();
        assert_eq!(lines.len(), 8);
        assert_eq!(lines[0], "4F:A1:9C:00");
        assert_eq!(lines[7], "00:00:00:E2");
    }

    #[test]
    fn a_secret_is_read_as_typed() {
        let secret = PairingSecret::typed(" k7qm 2xpa ").unwrap();
        assert_eq!(secret.to_string(), "K7QM-2XPA");
        assert_eq!(secret.as_str(), "K7QM2XPA");
        assert_eq!(format!("{secret:?}"), "PairingSecret(…)");
        // O and I are not in the alphabet; neither is a short code.
        assert_eq!(PairingSecret::typed("K7QM-2XPO"), Err(ParseError::Secret));
        assert_eq!(PairingSecret::typed("K7QM"), Err(ParseError::Secret));
        let random = PairingSecret::random();
        assert_eq!(PairingSecret::typed(random.as_str()), Ok(random));
    }

    #[test]
    fn addresses_read_as_typed() {
        let typed = |text| Address::typed(text).map(|a| a.to_string());
        assert_eq!(typed("100.84.12.7"), Ok("100.84.12.7:7443".into()));
        assert_eq!(
            typed(" desk.tail.ts.net:9000 "),
            Ok("desk.tail.ts.net:9000".into())
        );
        assert_eq!(typed("fd7a::1"), Ok("[fd7a::1]:7443".into()));
        assert_eq!(typed("[fd7a::1]:80"), Ok("[fd7a::1]:80".into()));
        assert_eq!(typed("desk:http"), Err(ParseError::Port("http".into())));
        assert!(typed("").is_err());
        assert!(typed("desk:0").is_err());
        assert!(typed("a b:1").is_err());
    }

    #[test]
    fn a_code_without_its_parts_is_refused() {
        let hex = fingerprint().to_hex();
        let parse = |text: &str| text.parse::<PairingCode>();
        assert_eq!(parse("https://desk:1?host=d"), Err(ParseError::Scheme));
        assert_eq!(
            parse(&format!("heiko-pair://desk:1?fp={hex}&code=K7QM2XPA")),
            Err(ParseError::Missing("computer name"))
        );
        assert_eq!(
            parse("heiko-pair://desk:1?host=d&code=K7QM2XPA"),
            Err(ParseError::Missing("certificate fingerprint"))
        );
        assert_eq!(
            parse(&format!("heiko-pair://desk:1?host=d&fp={hex}")),
            Err(ParseError::Missing("pairing secret"))
        );
        assert_eq!(
            parse("heiko-pair://desk:1?host=d&fp=4fa1&code=K7QM2XPA"),
            Err(ParseError::Fingerprint)
        );
    }

    #[hegel::test]
    fn codes_round_trip(tc: TestCase) {
        let bytes: Vec<u8> =
            tc.draw(gs::vecs(gs::integers::<u8>()).min_size(32).max_size(32));
        let alphabet: Vec<char> = PairingSecret::ALPHABET.chars().collect();
        let secret: String = tc
            .draw(gs::vecs(gs::sampled_from(alphabet)).min_size(8).max_size(8))
            .into_iter()
            .collect();
        let v6 = tc.draw(gs::booleans());
        let address = Address {
            host: if v6 {
                "fd7a:115c::1".into()
            } else {
                "desk.local".into()
            },
            port: tc.draw(gs::integers::<u16>().min_value(1)),
        };
        let code = PairingCode {
            address,
            host: tc.draw(gs::text().min_size(1)),
            fingerprint: Fingerprint(bytes.try_into().unwrap()),
            secret: PairingSecret::typed(&secret).unwrap(),
        };
        assert_eq!(code.to_string().parse(), Ok(code));
    }

    /// A fingerprint's text: 64 hex digits in any case, then often a
    /// few of them swapped for a character a careless parser might take
    /// for one (a sign, a space, a letter past f, a non-ASCII letter),
    /// and sometimes one digit more or less.
    #[hegel::composite]
    fn fingerprint_text(tc: &TestCase) -> String {
        let hex: Vec<char> = "0123456789abcdefABCDEF".chars().collect();
        let near: Vec<char> = "+- gG\u{e9}".chars().collect();
        let mut text: Vec<char> =
            tc.draw(gs::vecs(gs::sampled_from(hex)).min_size(64).max_size(64));
        let swaps = tc.draw(gs::integers::<usize>().max_value(3));
        for _ in 0..swaps {
            let at = tc.draw(gs::integers::<usize>().max_value(63));
            text[at] = tc.draw(gs::sampled_from(near.clone()));
        }
        match tc.draw(gs::integers::<u8>().max_value(9)) {
            0 => drop(text.pop()),
            1 => text.push('0'),
            _ => {}
        }
        text.into_iter().collect()
    }

    /// A fingerprint reads exactly when its text is 64 hex digits, and
    /// then it writes back as that text in lowercase: one value has one
    /// text, so a phone trusts the computer it was shown.
    #[hegel::test(test_cases = 500)]
    fn a_fingerprint_reads_back_as_written(tc: TestCase) {
        let text = tc.draw(fingerprint_text());
        let hex =
            text.len() == 64 && text.chars().all(|c| c.is_ascii_hexdigit());
        let read = Fingerprint::from_hex(&text);
        assert_eq!(read.is_ok(), hex, "{text:?}");
        if let Ok(read) = read {
            assert_eq!(read.to_hex(), text.to_lowercase());
        }
    }

    /// A sign is not a hex digit: "+0" is not the byte 00.
    #[test]
    fn a_fingerprint_with_a_sign_is_refused() {
        let text = format!("+{}", "0".repeat(63));
        assert_eq!(Fingerprint::from_hex(&text), Err(ParseError::Fingerprint));
    }

    /// Escaped text, by a decoder that is plain to read: `%` and two hex
    /// digits is a byte, `+` is a space, anything else is itself.
    fn unescape_by_hand(text: &str) -> Option<String> {
        let text = text.as_bytes();
        let mut bytes = Vec::new();
        let mut at = 0;
        while at < text.len() {
            match text[at] {
                b'%' => {
                    let hex = text.get(at + 1..at + 3)?;
                    if !hex.iter().all(u8::is_ascii_hexdigit) {
                        return None;
                    }
                    let hex = std::str::from_utf8(hex).ok()?;
                    bytes.push(u8::from_str_radix(hex, 16).ok()?);
                    at += 3;
                }
                b'+' => {
                    bytes.push(b' ');
                    at += 1;
                }
                byte => {
                    bytes.push(byte);
                    at += 1;
                }
            }
        }
        String::from_utf8(bytes).ok()
    }

    /// Text as a pairing code might carry it: escapes, whole or broken,
    /// with a sign or a space where a digit goes, among plain letters.
    #[hegel::composite]
    fn escaped_text(tc: &TestCase) -> String {
        let pieces: Vec<String> = [
            "%", "%2", "%20", "%2B", "%C3", "%A9", "%+A", "%-1", "% 1", "%g0",
            "+", "a", "Z", "~", "\u{e9}",
        ]
        .map(String::from)
        .to_vec();
        let pieces: Vec<String> =
            tc.draw(gs::vecs(gs::sampled_from(pieces)).max_size(12));
        pieces.concat()
    }

    /// What `escape` writes, `unescape` reads back; and `unescape` reads
    /// a text exactly as a plain decoder does, refusing a `%` that is
    /// not followed by two hex digits.
    #[hegel::test(test_cases = 500)]
    fn an_escape_is_a_percent_and_two_hex_digits(tc: TestCase) {
        let plain = tc.draw(gs::text().max_size(16));
        assert_eq!(unescape(&escape(&plain)), Ok(plain));
        let text = tc.draw(escaped_text());
        assert_eq!(unescape(&text).ok(), unescape_by_hand(&text), "{text:?}");
    }

    /// A sign is not a hex digit: "%+A" is not a newline.
    #[test]
    fn an_escape_with_a_sign_is_refused() {
        assert_eq!(unescape("%+A"), Err(ParseError::Escape));
    }

    /// An IPv6 address, often with runs of zero groups so that it is
    /// written short ("fd7a::1"), and sometimes mapped from IPv4.
    #[hegel::composite]
    fn v6(tc: &TestCase) -> std::net::Ipv6Addr {
        let mut groups = [0_u16; 8];
        for group in &mut groups {
            if tc.draw(gs::booleans()) {
                *group = tc.draw(gs::integers::<u16>());
            }
        }
        if tc.draw(gs::integers::<u8>().max_value(7)) == 0 {
            groups[..5].fill(0);
            groups[5] = 0xffff;
        }
        std::net::Ipv6Addr::from(groups)
    }

    hegel::pretty_print_as_debug!(Address);

    /// An address a computer may be reached at: a name, an IPv4 address
    /// or an IPv6 one, on any port.
    #[hegel::composite]
    fn address(tc: &TestCase) -> Address {
        let host = match tc.draw(gs::integers::<u8>().max_value(2)) {
            0 => tc.draw(v6()).to_string(),
            1 => std::net::Ipv4Addr::from(tc.draw(gs::integers::<u32>()))
                .to_string(),
            _ => tc.draw(gs::sampled_from(vec![
                "desk".to_owned(),
                "desk.tail.ts.net".to_owned(),
                "my_box-2.local".to_owned(),
            ])),
        };
        let port = tc.draw(gs::integers::<u16>().min_value(1));
        Address { host, port }
    }

    /// An address reads back as written, and an IPv6 address alone
    /// reads the same in brackets as bare: on the default port.
    #[hegel::test(test_cases = 500)]
    fn a_bracketed_v6_address_types_as_a_bare_one(tc: TestCase) {
        let address = tc.draw(address());
        assert_eq!(Address::typed(&address.to_string()), Ok(address));
        let v6 = tc.draw(v6()).to_string();
        let bare = Address::typed(&v6);
        assert!(bare.is_ok(), "{v6}");
        assert_eq!(Address::typed(&format!("[{v6}]")), bare, "{v6}");
    }

    /// A host as [`Address`] takes one: letters, digits and `-._:`, so
    /// often with a colon in a name that is no IPv6 address ("a:b").
    #[hegel::composite]
    fn odd_host(tc: &TestCase) -> String {
        let chars: Vec<char> = "ab9-._:".chars().collect();
        let host: Vec<char> =
            tc.draw(gs::vecs(gs::sampled_from(chars)).min_size(1).max_size(8));
        host.into_iter().collect()
    }

    /// An address reads back from its text and from its JSON as the
    /// address it was, for any host an address can have.
    #[hegel::test(test_cases = 500)]
    #[hegel::explicit_test_case(host = "a:b".to_owned(), port = 1_u16)]
    fn an_address_round_trips_through_text_and_serde(tc: TestCase) {
        let host = tc.draw(hegel::one_of!(
            odd_host(),
            address().map(|address| address.host)
        ));
        let port = tc.draw(gs::integers::<u16>().min_value(1));
        let address = Address { host, port };
        let text = address.to_string();
        assert_eq!(text.parse(), Ok(address.clone()), "{text}");
        let json = serde_json::to_value(&address).unwrap();
        assert_eq!(json, serde_json::json!(text));
        let back: Address = serde_json::from_value(json).unwrap();
        assert_eq!(back, address);
    }

    /// One way to write a parameter's value, as a code from some other
    /// writer might: escaped as heiko does, with lowercase hex, with
    /// `+` for a space, or with what needs no escape left bare.
    fn written(tc: &TestCase, value: &str) -> String {
        match tc.draw(gs::integers::<u8>().max_value(3)) {
            0 => escape(value),
            1 => escape(value)
                .split('%')
                .enumerate()
                .map(|(i, piece)| match i {
                    0 => piece.to_owned(),
                    _ => {
                        let (hex, rest) = piece.split_at(2);
                        format!("%{}{rest}", hex.to_lowercase())
                    }
                })
                .collect(),
            2 => escape(value).replace("%20", "+"),
            _ => value
                .chars()
                .map(|c| match c {
                    '%' | '&' | '=' | '+' | '#' | '?' => escape(&c.to_string()),
                    c if c.is_whitespace() || c.is_control() => {
                        escape(&c.to_string())
                    }
                    c => c.to_string(),
                })
                .collect(),
        }
    }

    /// A pairing code's text as another writer might send it: its
    /// parameters in any order, some written twice, some unknown, empty
    /// pairs between them, the fingerprint and secret in any case and
    /// the secret with or without its dash and spaces.
    #[hegel::composite]
    fn code_text(tc: &TestCase) -> String {
        let address = tc.draw(address());
        let hex: String = Fingerprint(
            tc.draw(gs::vecs(gs::integers::<u8>()).min_size(32).max_size(32))
                .try_into()
                .unwrap(),
        )
        .to_hex();
        let alphabet: Vec<char> = PairingSecret::ALPHABET.chars().collect();
        let mut params = Vec::new();
        for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(2)) {
            let host: String = tc.draw(gs::text().min_size(1).max_size(8));
            params.push(format!("host={}", written(tc, &host)));
        }
        for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(2)) {
            let fp = match tc.draw(gs::integers::<u8>().max_value(2)) {
                0 => hex.clone(),
                1 => hex.to_uppercase(),
                _ => hex
                    .chars()
                    .enumerate()
                    .map(|(i, c)| match i % 3 {
                        0 => c.to_ascii_uppercase(),
                        _ => c,
                    })
                    .collect(),
            };
            params.push(format!("fp={fp}"));
        }
        for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(2)) {
            let secret: String = tc
                .draw(
                    gs::vecs(gs::sampled_from(alphabet.clone()))
                        .min_size(8)
                        .max_size(8),
                )
                .into_iter()
                .collect();
            let typed = match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 => secret.clone(),
                1 => format!("{}-{}", &secret[..4], &secret[4..]),
                2 => secret.to_lowercase(),
                _ => format!("{} {}", &secret[..4], &secret[4..]),
            };
            params.push(format!("code={}", written(tc, &typed)));
        }
        for _ in 0..tc.draw(gs::integers::<usize>().max_value(2)) {
            params.push(tc.draw(gs::sampled_from(vec![
                "v=2".to_owned(),
                "x".to_owned(),
                String::new(),
                "name=%41".to_owned(),
            ])));
        }
        let order: Vec<usize> =
            tc.draw(gs::permutations((0..params.len()).collect::<Vec<_>>()));
        let query: Vec<&str> =
            order.iter().map(|i| params[*i].as_str()).collect();
        let slash = if tc.draw(gs::booleans()) { "/" } else { "" };
        format!("{SCHEME}://{address}{slash}?{}", query.join("&"))
    }

    /// A code that reads writes back as text that reads as the same
    /// code: what heiko writes of it is a fixed point of reading, for
    /// codes another writer wrote in any way the reader takes.
    #[hegel::test(test_cases = 500)]
    fn a_parsed_pairing_code_is_a_fixed_point(tc: TestCase) {
        let text = tc.draw(code_text());
        let Ok(code) = text.parse::<PairingCode>() else {
            panic!("{text:?} does not read");
        };
        let again = code.to_string();
        assert_eq!(again.parse(), Ok(code.clone()), "{text:?} as {again:?}");
        assert_eq!(again.parse::<PairingCode>().unwrap().to_string(), again);
    }

    /// "[fd7a::1]" is an IPv6 address on the default port, not the host
    /// "[fd7a:" on the port "1]".
    #[test]
    fn a_bracketed_v6_address_takes_the_default_port() {
        assert_eq!(
            Address::typed("[fd7a::1]").map(|a| a.to_string()),
            Ok("[fd7a::1]:7443".into())
        );
        assert_eq!(
            Address::typed("[::ffff:0.0.0.0]").map(|a| a.to_string()),
            Ok("[::ffff:0.0.0.0]:7443".into())
        );
    }
}
