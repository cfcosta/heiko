//! Cross-check the chunk scanner against a whole-input model. Normalize
//! line endings and collect a block of fields before interpreting it. No
//! reference result relies on the decoder or its fragment boundaries.

use std::time::Duration;

use hegel::{TestCase, generators as gs};
use heiko_ai::sse::{SseDecoder, SseEvent, SseFrame};

#[derive(Debug, PartialEq)]
struct Decoded {
    frames: Vec<SseFrame>,
    flushed: Option<SseEvent>,
    id: Option<String>,
    retry: Option<Duration>,
}

fn reference(wire: &[u8], limit: usize) -> Decoded {
    let mut bytes = wire.iter().copied().peekable();
    let mut lines = Vec::new();
    while let Some(b) = bytes.next() {
        if b == b'\r' {
            bytes.next_if_eq(&b'\n');
            lines.push(b'\n');
        } else {
            lines.push(b);
        }
    }

    let mut result = Decoded {
        frames: Vec::new(),
        flushed: None,
        id: Some("seed".into()),
        retry: None,
    };
    let mut data = Vec::new();
    let mut event = None;
    let mut overflow = false;
    for (index, line) in lines.split_inclusive(|b| *b == b'\n').enumerate() {
        let raw = line.strip_suffix(b"\n").unwrap_or(line);
        if raw.len() > limit {
            overflow = true;
        } else if !raw.is_empty() {
            let text = String::from_utf8_lossy(raw);
            let field = if index == 0 {
                text.strip_prefix('\u{feff}').unwrap_or(&text)
            } else {
                &text
            };
            let mut parts = field.splitn(2, ':');
            let key = parts.next().unwrap();
            let value = parts.next().unwrap_or_default();
            let value = value.strip_prefix(' ').unwrap_or(value);
            match key {
                "data" => data.push(value.to_owned()),
                "event" => {
                    event = (!value.is_empty()).then(|| value.to_owned())
                }
                "id" if !value.contains('\0') => {
                    result.id = Some(value.to_owned())
                }
                "retry" if !value.starts_with('+') => {
                    if let Ok(ms) = value.parse() {
                        result.retry = Some(Duration::from_millis(ms));
                    }
                }
                _ => {}
            }
        } else {
            let length = data.iter().map(|s| s.len() + 1).sum::<usize>();
            if overflow || length > limit {
                result.frames.push(SseFrame::TooLarge);
            } else if !data.is_empty() {
                result.frames.push(SseFrame::Event(SseEvent {
                    event: event.take(),
                    data: data.join("\n"),
                    id: result.id.clone(),
                }));
            }
            event = None;
            data.clear();
            overflow = false;
        }
    }
    // finish() consumes an unterminated nonempty line as well as the
    // block left over after a single trailing newline. It drops overflow.
    let length = data.iter().map(|s| s.len() + 1).sum::<usize>();
    if !overflow && !data.is_empty() && length <= limit {
        result.flushed = Some(SseEvent {
            event,
            data: data.join("\n"),
            id: result.id.clone(),
        });
    }
    result
}

#[hegel::test(test_cases = 500)]
fn mixed_frames_match_whole_blocks(tc: TestCase) {
    check(tc);
}

#[hegel::test(profile = "nightly")]
#[ignore = "nightly"]
fn mixed_frames_match_whole_blocks_nightly(tc: TestCase) {
    check(tc);
}

fn check(tc: TestCase) {
    let mut wire = Vec::new();
    if tc.draw(gs::booleans()) {
        wire.extend_from_slice("\u{feff}".as_bytes());
    }
    let fields = tc.draw(
        gs::vecs(gs::sampled_from(vec![
            b"data: ".as_slice(),
            b"data:x",
            b"data",
            b"event: ping",
            b"event:",
            b"id:a",
            b"id",
            b"id:\0",
            b"retry: +1",
            b"retry: 13",
            b":hi",
            b"data:longer than one vector",
            "data: 🍵é".as_bytes(),
            b"",
            b"",
        ]))
        .min_size(1)
        .max_size(30),
    );
    for field in fields {
        wire.extend_from_slice(field);
        if tc.draw(gs::booleans()) {
            wire.extend(tc.draw(gs::vecs(gs::integers::<u8>()).max_size(12)));
        }
        wire.extend_from_slice(tc.draw(gs::sampled_from(vec![
            b"\r".as_slice(),
            b"\r\n",
            b"\n",
            b"\n\n",
            b"\r\r",
            b"",
        ])));
    }
    let limit = tc.draw(gs::integers::<usize>().max_value(45));
    let expected = reference(&wire, limit);
    let cuts =
        tc.draw(gs::vecs(gs::integers::<usize>().max_value(32)).max_size(40));
    let mut decoder = SseDecoder::with_limit(Some("seed".into()), limit);
    let mut rest = &wire[..];
    let mut frames = Vec::new();
    for size in cuts {
        let (chunk, tail) = rest.split_at(size.min(rest.len()));
        frames.extend(decoder.push_frames(chunk));
        rest = tail;
    }
    frames.extend(decoder.push_frames(rest));
    let actual = Decoded {
        frames,
        flushed: decoder.finish(),
        id: decoder.last_id().map(str::to_owned),
        retry: decoder.retry(),
    };
    assert_eq!(actual, expected, "limit {limit}, bytes {wire:?}");
    assert!(decoder.finish().is_none());
}
