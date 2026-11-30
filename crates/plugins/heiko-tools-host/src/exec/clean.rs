//! A process's terminal output as the plain text the model reads, kept
//! as it arrives.
//!
//! The bytes a program writes to its terminal hold escape sequences,
//! carriage returns that redraw a line, and backspaces. [`Cleaner`]
//! applies the few of those that change what a line says (`\r`, `\b`,
//! tabs, erase in line, cursor to column) and drops the rest, so a
//! progress bar leaves its last frame and colors leave no trace. Lines
//! that ended are final; the line still being written is [`Cleaner::take`]n
//! as it is, and what was said of it already is not said again.

use std::collections::VecDeque;

/// The most plain text kept unread, in bytes; the oldest lines go
/// first.
pub const MAX_UNREAD: usize = 1 << 20;

/// Maximum cursor column tracked on a single line; larger values clamp
/// so adversarial CSI cursor sequences cannot OOM or overflow `usize`.
const MAX_COL: usize = 16 * 1024;

/// Maximum bytes retained in a CSI parameter buffer.
const MAX_PARAMS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Text,
    /// After `ESC`.
    Escape,
    /// After `ESC [`: parameters, then a final byte.
    Csi,
    /// After `ESC ]`, `ESC P`, `ESC X`, `ESC ^` or `ESC _`: a string up
    /// to `BEL` or `ESC \`.
    Str,
    /// `ESC` inside a string: `\` ends it.
    StrEscape,
    /// After `ESC (` and its kind: one more character.
    Charset,
}

/// Plain text from terminal output; see the module's docs.
#[derive(Debug)]
pub struct Cleaner {
    mode: Mode,
    /// A `UTF-8` sequence cut by the end of a chunk.
    carry: Vec<u8>,
    params: String,
    /// The line being written, by column.
    line: Vec<char>,
    col: usize,
    /// Lines that ended and were not taken.
    done: VecDeque<String>,
    unread: usize,
    /// Lines dropped from `done` since the last take, past
    /// [`MAX_UNREAD`].
    dropped: usize,
    /// What the last take said of the line being written.
    said: Option<String>,
    /// What the next take's first line goes on from it with, when it does.
    joins: Option<String>,
}

/// What was read since the last [`Cleaner::take`].
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Taken {
    pub text: String,
    /// It holds a line, which may be empty.
    pub any: bool,
    /// Lines that were dropped for want of room before being read.
    pub dropped: usize,
    /// The last line was still being written.
    pub open: bool,
    /// The first line goes on from the line the last take left open,
    /// after this whitespace.
    pub joins: Option<String>,
}

impl Taken {
    /// Adds what a later take found: a line one take left open goes on
    /// in the next, as it was written.
    pub fn merge(&mut self, later: Taken) {
        if later.any {
            if self.any {
                match later.joins.as_deref().filter(|_| self.open) {
                    Some(gap) => self.text.push_str(gap),
                    None => self.text.push('\n'),
                }
            }
            self.text.push_str(&later.text);
            self.any = true;
            self.open = later.open;
        }
        self.dropped += later.dropped;
    }
}

/// `rest` without its leading whitespace, and that whitespace.
fn split_gap(rest: &str) -> (&str, &str) {
    let text = rest.trim_start();
    (text, &rest[..rest.len() - text.len()])
}

impl Default for Cleaner {
    fn default() -> Self {
        Self {
            mode: Mode::Text,
            carry: Vec::new(),
            params: String::new(),
            line: Vec::new(),
            col: 0,
            done: VecDeque::new(),
            unread: 0,
            dropped: 0,
            said: None,
            joins: None,
        }
    }
}

impl Cleaner {
    /// Reads `bytes` of terminal output.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut input = std::mem::take(&mut self.carry);
        input.extend_from_slice(bytes);
        let mut rest = input.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    text.chars().for_each(|c| self.push(c));
                    return;
                }
                Err(error) => {
                    let (good, bad) = rest.split_at(error.valid_up_to());
                    // SAFETY-free: `valid_up_to` is a boundary.
                    std::str::from_utf8(good)
                        .expect("valid up to here")
                        .chars()
                        .for_each(|c| self.push(c));
                    match error.error_len() {
                        // A sequence the chunk cut: the next feed has
                        // the rest.
                        None => {
                            self.carry = bad.to_vec();
                            return;
                        }
                        Some(len) => {
                            self.push('\u{fffd}');
                            rest = &bad[len..];
                        }
                    }
                }
            }
        }
    }

    fn push(&mut self, c: char) {
        match self.mode {
            Mode::Text => self.text(c),
            Mode::Escape => match c {
                '[' => {
                    self.params.clear();
                    self.mode = Mode::Csi;
                }
                ']' | 'P' | 'X' | '^' | '_' => self.mode = Mode::Str,
                '(' | ')' | '*' | '+' | '-' | '.' | '/' | '#' | '%' => {
                    self.mode = Mode::Charset
                }
                _ => self.mode = Mode::Text,
            },
            Mode::Csi => {
                if ('\u{40}'..='\u{7e}').contains(&c) {
                    self.csi(c);
                    self.mode = Mode::Text;
                } else if self.params.len() + c.len_utf8() <= MAX_PARAMS {
                    self.params.push(c);
                }
            }
            Mode::Str => match c {
                '\u{7}' => self.mode = Mode::Text,
                '\u{1b}' => self.mode = Mode::StrEscape,
                _ => {}
            },
            Mode::StrEscape => {
                self.mode = if c == '\\' { Mode::Text } else { Mode::Str }
            }
            Mode::Charset => self.mode = Mode::Text,
        }
    }

    fn text(&mut self, c: char) {
        match c {
            '\u{1b}' => self.mode = Mode::Escape,
            '\n' => self.end_line(),
            '\r' => self.col = 0,
            '\u{8}' => self.col = self.col.saturating_sub(1),
            // Only the cursor moves: what is skipped stays.
            '\t' => {
                self.col = (self.col / 8)
                    .saturating_add(1)
                    .saturating_mul(8)
                    .min(MAX_COL);
            }
            c if c.is_control() => {}
            c => self.write(c),
        }
    }

    fn write(&mut self, c: char) {
        let col = self.col.min(MAX_COL);
        while self.line.len() < col {
            self.line.push(' ');
        }
        if col < self.line.len() {
            self.line[col] = c;
        } else if self.line.len() <= MAX_COL {
            self.line.push(c);
        }
        self.col = col.saturating_add(1).min(MAX_COL);
    }

    fn csi(&mut self, last: char) {
        let n = || {
            self.params
                .split(';')
                .next()
                .and_then(|p| p.parse::<usize>().ok())
        };
        match last {
            // Erase in line: to the end, to the start, all.
            'K' => match n().unwrap_or(0) {
                0 => self.line.truncate(self.col.min(self.line.len())),
                // Through the cursor's own cell, as ECMA-48 has it.
                1 => {
                    let to = self.col.saturating_add(1).min(self.line.len());
                    self.line[..to].fill(' ');
                }
                _ => self.line.clear(),
            },
            // Cursor to column, one-based.
            'G' => self.col = n().unwrap_or(1).saturating_sub(1).min(MAX_COL),
            // Cursor left.
            'D' => self.col = self.col.saturating_sub(n().unwrap_or(1).max(1)),
            // Cursor right.
            'C' => {
                self.col = self
                    .col
                    .saturating_add(n().unwrap_or(1).max(1))
                    .min(MAX_COL);
            }
            _ => {}
        }
    }

    fn end_line(&mut self) {
        let line: String = self.line.drain(..).collect();
        self.col = 0;
        let mut line = line.trim_end().to_owned();
        // The part of it that was said already, as it was written.
        if let Some(said) = self.said.take() {
            let said = said.trim_end();
            if let Some(rest) = line.strip_prefix(said) {
                let (text, gap) = split_gap(rest);
                let (text, gap) = (text.to_owned(), gap.to_owned());
                line = text;
                if line.is_empty() {
                    return;
                }
                self.joins = Some(gap);
            }
        }
        self.unread += line.len() + 1;
        self.done.push_back(line);
        while self.unread > MAX_UNREAD {
            let Some(dropped) = self.done.pop_front() else {
                break;
            };
            self.unread -= dropped.len() + 1;
            self.dropped += 1;
            self.joins = None;
        }
    }

    /// Whether anything unread is waiting.
    pub fn has_unread(&self) -> bool {
        self.dropped > 0 || !self.done.is_empty() || self.partial().is_some()
    }

    /// The line being written, when it says something not said yet.
    fn partial(&self) -> Option<String> {
        let line: String = self.line.iter().collect();
        let line = line.trim_end();
        if line.is_empty() {
            return None;
        }
        match &self.said {
            Some(said) if said.trim_end() == line => None,
            Some(said) => match line.strip_prefix(said.trim_end()) {
                Some(rest) => Some(rest.trim_start().to_owned())
                    .filter(|rest| !rest.is_empty()),
                None => Some(line.to_owned()),
            },
            None => Some(line.to_owned()),
        }
    }

    /// Puts back text a take handed over and nobody read: it is first
    /// in the next one. What it said of the line still being written
    /// stays said, so that line does not come again after it.
    pub fn give_back(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        self.joins = None;
        for line in text.split('\n').rev() {
            self.unread += line.len() + 1;
            self.done.push_front(line.to_owned());
        }
    }

    /// What was written since the last take, as lines; the line still
    /// being written comes as far as it is, and is not said again.
    pub fn take(&mut self) -> Taken {
        let partial = self.partial();
        let line: String = self.line.iter().collect();
        let mut lines: Vec<String> = self.done.drain(..).collect();
        self.unread = 0;
        let mut joins = self.joins.take();
        if lines.is_empty() && partial.is_some() {
            joins = self.said.as_deref().and_then(|said| {
                let rest = line.trim_end().strip_prefix(said.trim_end())?;
                Some(split_gap(rest).1.to_owned())
            });
        }
        let open = partial.is_some();
        if let Some(partial) = partial {
            lines.push(partial);
            self.said = Some(line);
        }
        Taken {
            text: lines.join("\n"),
            any: !lines.is_empty(),
            dropped: std::mem::take(&mut self.dropped),
            open,
            joins,
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};

    use super::*;

    /// Property inventory: the text read is the same however the bytes
    /// are cut into chunks, and a take between chunks, joined, says
    /// the same as one take at the end once every line ended.
    /// Generator: pieces of terminal output (text, a multi-byte
    /// character, line ends, redraws, backspace, erase in line, color,
    /// a title), cut at arbitrary points, including inside a character or
    /// an escape sequence. The workspace hegel.toml supplies case counts.
    #[hegel::test]
    fn the_text_does_not_depend_on_how_the_bytes_are_cut(tc: TestCase) {
        let pieces: Vec<&[u8]> = tc.draw(
            gs::vecs(gs::sampled_from(vec![
                "abc".as_bytes(),
                "é世".as_bytes(),
                b"\r\n",
                b"\n",
                b"\r",
                b"\x08",
                b"\t",
                b"\x1b[K",
                b"\x1b[2K",
                b"\x1b[31m",
                b"\x1b[0m",
                b"\x1b]0;title\x07",
                b"\x1b(B",
                b"x",
            ]))
            .max_size(40),
        );
        let mut bytes: Vec<u8> = pieces.concat();
        // Every line ends, so what a take said of a line half written
        // does not matter.
        bytes.extend_from_slice(b"\r\n");
        let mut cuts: Vec<usize> = tc.draw(
            gs::vecs(
                gs::integers::<usize>().min_value(0).max_value(bytes.len()),
            )
            .max_size(10),
        );
        cuts.sort_unstable();
        let mut whole = Cleaner::default();
        whole.feed(&bytes);
        let mut cut = Cleaner::default();
        let mut start = 0;
        for end in cuts.into_iter().chain([bytes.len()]) {
            cut.feed(&bytes[start..end]);
            start = end;
        }
        assert_eq!(cut.take().text, whole.take().text);
    }

    /// Property inventory: takes made anywhere in what a process writes,
    /// merged, are the text of one take at the end, so a read that lands
    /// inside a line does not break it.
    /// Generator: text, spaces and line ends, without redraws, which say
    /// a line again on purpose, cut at arbitrary points.
    #[hegel::test]
    fn takes_merged_are_one_take(tc: TestCase) {
        let pieces: Vec<&[u8]> = tc.draw(
            gs::vecs(gs::sampled_from(vec![
                "abc".as_bytes(),
                "é世".as_bytes(),
                b" ",
                b"  ",
                b"\t",
                b"\r\n",
                b"\n",
                b"\x1b[31m",
                b"x",
            ]))
            .max_size(40),
        );
        let bytes = pieces.concat();
        let mut cuts: Vec<usize> = tc.draw(
            gs::vecs(
                gs::integers::<usize>().min_value(0).max_value(bytes.len()),
            )
            .max_size(10),
        );
        cuts.sort_unstable();
        let mut whole = Cleaner::default();
        whole.feed(&bytes);
        let mut cut = Cleaner::default();
        let mut merged = Taken::default();
        let mut start = 0;
        for end in cuts.into_iter().chain([bytes.len()]) {
            cut.feed(&bytes[start..end]);
            merged.merge(cut.take());
            start = end;
        }
        assert_eq!(merged.text, whole.take().text);
    }

    /// Shrunk from a run under load: a read landed inside `line 1002`,
    /// and the model read it as two lines.
    #[test]
    fn a_read_inside_a_line_does_not_break_it() {
        let mut cleaner = Cleaner::default();
        let mut merged = Taken::default();
        cleaner.feed(b"line 1001\nline 1");
        merged.merge(cleaner.take());
        cleaner.feed(b"002\nline 1003\n");
        merged.merge(cleaner.take());
        assert_eq!(merged.text, "line 1001\nline 1002\nline 1003");
    }

    /// Property inventory: a take handed back and taken again reads as
    /// it did the first time, so what a call could not report is not
    /// said twice in the next one, nor lost.
    /// Generator: text, line ends, redraws and partial lines, with
    /// takes between chunks, so the take handed back may end in a line
    /// still being written and follow one an earlier take left open.
    #[hegel::test]
    fn a_take_handed_back_reads_again_as_it_was(tc: TestCase) {
        let chunks: Vec<Vec<&[u8]>> = tc.draw(
            gs::vecs(
                gs::vecs(gs::sampled_from(vec![
                    "abc".as_bytes(),
                    b"Password: ",
                    b" ",
                    b"\r\n",
                    b"\n",
                    b"\r",
                    b"\x1b[K",
                    b"x",
                ]))
                .max_size(8),
            )
            .min_size(1)
            .max_size(5),
        );
        let mut cleaner = Cleaner::default();
        for chunk in &chunks {
            cleaner.feed(&chunk.concat());
            let first = cleaner.take();
            cleaner.give_back(first.text.clone());
            assert_eq!(cleaner.take().text, first.text);
        }
    }

    /// Shrunk from `a_take_handed_back_reads_again_as_it_was`: a prompt
    /// with no line end, handed back, was said twice in the next take.
    #[test]
    fn a_prompt_handed_back_is_said_once() {
        let mut cleaner = Cleaner::default();
        cleaner.feed(b"abc");
        let first = cleaner.take();
        cleaner.give_back(first.text);
        assert_eq!(cleaner.take().text, "abc");
    }

    /// What a terminal shows of `bytes`, by ECMA-48, for the few
    /// controls [`Cleaner`] applies: one cell a column, the cursor's
    /// column, and nothing else. Lines are joined as a take joins them.
    fn screen(bytes: &[u8]) -> String {
        use std::collections::BTreeMap;
        let mut lines = Vec::new();
        let mut cells = BTreeMap::<usize, char>::new();
        let mut col = 0usize;
        let mut rest = std::str::from_utf8(bytes).expect("UTF-8");
        while let Some(c) = rest.chars().next() {
            rest = &rest[c.len_utf8()..];
            match c {
                '\n' => {
                    let end = cells.keys().last().map_or(0, |&k| k + 1);
                    let line: String = (0..end)
                        .map(|k| cells.get(&k).copied().unwrap_or(' '))
                        .collect();
                    lines.push(line.trim_end().to_owned());
                    cells.clear();
                    col = 0;
                }
                '\r' => col = 0,
                '\u{8}' => col = col.saturating_sub(1),
                '\t' => col = col - col % 8 + 8,
                '\u{1b}' => {
                    let body = rest.strip_prefix('[').expect("CSI");
                    let end = body
                        .find(|c: char| c.is_ascii_alphabetic())
                        .expect("final byte");
                    let n: Option<usize> = body[..end].parse().ok();
                    // A missing or zero count moves one cell.
                    let moves = n.unwrap_or(1).max(1);
                    match &body[end..=end] {
                        "C" => col += moves,
                        "D" => col = col.saturating_sub(moves),
                        "G" => col = moves - 1,
                        // Erase in line: from the cursor to the end, from
                        // the start through the cursor, or all of it.
                        "K" => match n.unwrap_or(0) {
                            0 => cells.retain(|&k, _| k < col),
                            1 => cells.retain(|&k, _| k > col),
                            _ => cells.clear(),
                        },
                        other => panic!("no model for {other}"),
                    }
                    rest = &body[end + 1..];
                }
                c => {
                    cells.insert(col, c);
                    col += 1;
                }
            }
        }
        lines.join("\n")
    }

    /// Property inventory: the cleaner's text is what a terminal shows,
    /// by a naive model of ECMA-48 over `\r`, `\b`, tabs, cursor left,
    /// right and to column, and the three erases in line.
    /// Generator: short text and those controls, with counts of none,
    /// zero and more, so erases land before, on and past the line's end.
    #[hegel::test]
    fn the_text_is_what_a_terminal_shows(tc: TestCase) {
        let pieces: Vec<&str> = tc.draw(
            gs::vecs(gs::sampled_from(vec![
                "a", "b", "c", "é", " ", "\r", "\x08", "\t", "\n", "\x1b[C",
                "\x1b[2C", "\x1b[D", "\x1b[0D", "\x1b[2D", "\x1b[G", "\x1b[3G",
                "\x1b[K", "\x1b[0K", "\x1b[1K", "\x1b[2K",
            ]))
            .max_size(30),
        );
        let mut bytes = pieces.concat().into_bytes();
        bytes.push(b'\n');
        let mut cleaner = Cleaner::default();
        cleaner.feed(&bytes);
        assert_eq!(cleaner.take().text, screen(&bytes));
    }

    /// Shrunk from `the_text_is_what_a_terminal_shows`: erasing to the
    /// start of the line takes the cell under the cursor too.
    #[test]
    fn erase_to_the_start_takes_the_cursors_cell() {
        assert_eq!(text(&[b"a\r\x1b[1K\n"]), "");
        assert_eq!(text(&[b"abc\x1b[2D\x1b[1K\n"]), "  c");
    }

    fn text(chunks: &[&[u8]]) -> String {
        let mut cleaner = Cleaner::default();
        chunks.iter().for_each(|chunk| cleaner.feed(chunk));
        cleaner.take().text
    }

    #[test]
    fn lines_come_out_without_the_terminals_carriage_returns() {
        assert_eq!(text(&[b"one\r\ntwo\r\n"]), "one\ntwo");
    }

    #[test]
    fn colors_leave_no_trace() {
        assert_eq!(text(&[b"\x1b[31mred\x1b[0m plain\r\n"]), "red plain");
    }

    #[test]
    fn a_progress_bar_leaves_its_last_frame() {
        assert_eq!(text(&[b"10%\r50%\r100%\r\ndone\r\n"]), "100%\ndone");
        assert_eq!(text(&[b"long line\r\x1b[Kshort\r\n"]), "short");
    }

    #[test]
    fn titles_and_charsets_are_dropped() {
        assert_eq!(
            text(&[b"\x1b]0;title\x07a\x1b]8;;http://x\x1b\\b\x1b(Bc\r\n"]),
            "abc"
        );
    }

    /// A byte that is no part of UTF-8 reads as U+FFFD. (A character cut
    /// between chunks is `the_text_does_not_depend_on_how_the_bytes_are_cut`.)
    #[test]
    fn a_byte_that_is_not_utf8_is_a_replacement_character() {
        assert_eq!(text(&[b"a\xffb\r\n"]), "a\u{fffd}b");
    }

    #[test]
    fn backspace_and_tab_move_the_cursor() {
        assert_eq!(text(&[b"abc\x08\x08X\tY\r\n"]), "aXc     Y");
    }

    #[test]
    fn a_line_still_being_written_is_said_once() {
        let mut cleaner = Cleaner::default();
        cleaner.feed(b"ready? ");
        assert_eq!(cleaner.take().text, "ready?");
        assert!(!cleaner.has_unread());
        cleaner.feed(b"yes\r\nnext");
        assert_eq!(cleaner.take().text, "yes\nnext");
        cleaner.feed(b"\r\n");
        assert_eq!(cleaner.take().text, "");
        cleaner.feed(b"redrawn\rREDRAWN\r\n");
        assert_eq!(cleaner.take().text, "REDRAWN");
    }

    /// Past [`MAX_UNREAD`] unread bytes, whole lines go from the front:
    /// with lines of 1 KiB each (the newline counted), exactly the
    /// newest `MAX_UNREAD / 1024` stay, and the take says how many went.
    #[test]
    fn what_is_not_read_in_time_is_dropped_oldest_first() {
        let mut cleaner = Cleaner::default();
        // Numbered, so which lines stay shows.
        let lines: Vec<String> = (0..1100)
            .map(|i| format!("{i:04}{}", "x".repeat(1019)))
            .collect();
        for line in &lines {
            cleaner.feed(format!("{line}\r\n").as_bytes());
        }
        let taken = cleaner.take();
        let kept = MAX_UNREAD / 1024;
        assert_eq!(taken.dropped, lines.len() - kept);
        assert_eq!(taken.text, lines[lines.len() - kept..].join("\n"));
    }

    /// Property inventory: arbitrary CSI parameters (including `u64::MAX`,
    /// huge cursor moves, unterminated parameter buffers, and tabs) never
    /// panic, overflow, or allocate past `MAX_COL` / `MAX_PARAMS`.
    #[hegel::test]
    fn adversarial_csi_stays_bounded_and_never_overflows(tc: TestCase) {
        let count: usize = tc.draw(gs::integers().min_value(1).max_value(25));
        let mut input = Vec::new();
        for _ in 0..count {
            match tc.draw(gs::integers::<u8>().min_value(0).max_value(6)) {
                0 => {
                    let n: u64 = tc.draw(gs::integers());
                    let cmd =
                        tc.draw(gs::sampled_from(vec!['G', 'C', 'D', 'K']));
                    input
                        .extend_from_slice(format!("\x1b[{n}{cmd}").as_bytes());
                }
                1 => {
                    let len: usize =
                        tc.draw(gs::integers().min_value(0).max_value(200));
                    input.extend_from_slice(b"\x1b[");
                    input.extend(std::iter::repeat_n(b'9', len));
                }
                2 => input.push(b'\t'),
                3 => input.push(b'\r'),
                4 => input.push(b'\n'),
                5 => input.push(b'x'),
                _ => {
                    let s: String = tc.draw(gs::text().max_size(12));
                    input.extend_from_slice(s.as_bytes());
                }
            }
        }
        let mut cleaner = Cleaner::default();
        cleaner.feed(&input);
        assert!(cleaner.col <= MAX_COL);
        assert!(cleaner.line.len() <= MAX_COL + 1);
        assert!(cleaner.params.len() <= MAX_PARAMS);
        let _ = cleaner.take();
    }

    /// Deterministic pin: huge CSI cursor moves and `usize::MAX` additions
    /// stay bounded without OOM or integer overflow.
    #[test]
    fn huge_csi_cursor_moves_do_not_oom_or_overflow() {
        let mut cleaner = Cleaner::default();
        cleaner.feed(b"\x1b[9999999999Gx\n");
        assert!(cleaner.col <= MAX_COL);
        assert!(cleaner.line.len() <= MAX_COL + 1);
        let _ = cleaner.take();

        let mut cleaner = Cleaner::default();
        cleaner.feed(b"\x1b[18446744073709551615G\x1b[1C\x1b[1K\t\x1b[18446744073709551615Cx");
        assert!(cleaner.col <= MAX_COL);
        assert!(cleaner.line.len() <= MAX_COL + 1);
        let _ = cleaner.take();

        // Unterminated CSI sequence cannot grow `params` past `MAX_PARAMS`.
        let mut cleaner = Cleaner::default();
        cleaner.feed(b"\x1b[");
        cleaner.feed(&vec![b'1'; 1024]);
        assert_eq!(cleaner.params.len(), MAX_PARAMS);
    }
}
