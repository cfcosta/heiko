//! Bound the bytes produced by JSON escaping before allocating a buffer
//! for them. The accepted bytes are the ordinary compact serde encoding.

use std::io::{self, Write};

struct Writer {
    bytes: Vec<u8>,
    limit: usize,
}

impl Write for Writer {
    #[inline]
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        self.write_all(input)?;
        Ok(input.len())
    }

    #[inline]
    fn write_all(&mut self, input: &[u8]) -> io::Result<()> {
        let len = self.bytes.len();
        if input.len() > self.limit - len {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        if input.len() > self.bytes.capacity() - len {
            let capacity = self
                .bytes
                .capacity()
                .saturating_mul(2)
                .max(len + input.len())
                .min(self.limit);
            self.bytes
                .try_reserve_exact(capacity - len)
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
        }
        self.bytes.extend_from_slice(input);
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn encode(
    value: &impl serde::Serialize,
    limit: usize,
) -> serde_json::Result<Vec<u8>> {
    let mut writer = Writer {
        bytes: Vec::with_capacity(limit.min(256)),
        limit,
    };
    serde_json::to_writer(&mut writer, value)?;
    Ok(writer.bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_large_escaped_field_stops_the_serializer_at_the_crossing_write() {
        struct Unreachable;
        impl serde::Serialize for Unreachable {
            fn serialize<S: serde::Serializer>(
                &self,
                _: S,
            ) -> Result<S::Ok, S::Error> {
                panic!("read the suffix after exceeding the limit")
            }
        }
        let first = "\0".repeat(2048);
        let error = encode(&(&first, Unreachable), 4096).unwrap_err();
        assert_eq!(error.io_error_kind(), Some(io::ErrorKind::FileTooLarge));
        let body = (first, "🦀\n\\\"".repeat(1024));
        let expected = serde_json::to_vec(&body).unwrap();
        for limit in [0, 1, 255, 256, 257, expected.len() - 1] {
            assert!(encode(&body, limit).is_err());
        }
        for limit in [expected.len(), expected.len() + 1, usize::MAX] {
            let bytes = encode(&body, limit).unwrap();
            assert_eq!(bytes, expected);
            assert!(bytes.capacity() <= limit);
        }
    }
}
