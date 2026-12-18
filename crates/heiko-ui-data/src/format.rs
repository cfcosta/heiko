//! Numbers as the interface writes them: counts, tokens, dollars and
//! durations.

use std::time::Duration;

/// `4810` as `4,810`.
pub fn grouped(count: usize) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `184000` as `184k`.
pub fn tokens(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..1_000_000 => format!("{}k", count / 1_000),
        _ => format!("{:.1}M", count as f64 / 1_000_000.0),
    }
}

pub fn clock(duration: Duration) -> String {
    let secs = duration.as_secs();
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// `83 B`, `4.2 KB`, `267 KB`, `1.4 MB`: the smallest unit whose
/// number, as printed, stays under 1024, with one decimal but for KB from
/// 10 up. The unit is picked after rounding, so 1023.99 KB is `1.0 MB`.
pub fn size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kb = bytes as f64 / KB;
    let mb = kb / KB;
    if (kb * 10.0).round() < 100.0 {
        format!("{kb:.1} KB")
    } else if kb.round() < KB {
        format!("{kb:.0} KB")
    } else if (mb * 10.0).round() < KB * 10.0 {
        format!("{mb:.1} MB")
    } else {
        format!("{:.1} GB", mb / KB)
    }
}

/// `bytes` as jj writes a size: one decimal and a binary prefix, as in
/// `1.0MiB` (jj-lib's `HumanByteSize`).
pub fn byte_size(bytes: u64) -> String {
    const PREFIXES: [&str; 9] =
        ["", "Ki", "Mi", "Gi", "Ti", "Pi", "Ei", "Zi", "Yi"];
    let mut at = 0;
    let mut scaled = bytes as f32;
    while scaled.abs() >= 1000.0 && at < PREFIXES.len() - 1 {
        at += 1;
        scaled /= 1024.0;
    }
    format!("{scaled:.1}{}B", PREFIXES[at])
}

/// `n noun`, the number grouped and the noun's last word in the plural
/// unless `n` is one: `1 line`, `1,204 lines`, `3 new lines`, `2
/// matches`, `4 entries`.
pub fn counted(n: usize, noun: &str) -> String {
    let n_text = grouped(n);
    if n == 1 {
        return format!("{n_text} {noun}");
    }
    format!("{n_text} {}", plural(noun))
}

/// The noun's last word in the plural, by English's regular rules.
pub fn plural(noun: &str) -> String {
    let (lead, word) = match noun.rsplit_once(' ') {
        Some((lead, word)) => (format!("{lead} "), word),
        None => (String::new(), noun),
    };
    let vowel = |c: char| "aeiou".contains(c);
    let word = if ["s", "x", "z", "ch", "sh"]
        .iter()
        .any(|end| word.ends_with(end))
    {
        format!("{word}es")
    } else if let Some(stem) = word.strip_suffix('y')
        && stem.chars().last().is_some_and(|c| !vowel(c))
    {
        format!("{stem}ies")
    } else {
        format!("{word}s")
    };
    format!("{lead}{word}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The last word takes the plural, by the regular rules.
    #[test]
    fn a_count_writes_its_noun_in_the_plural() {
        assert_eq!(counted(1, "line"), "1 line");
        assert_eq!(counted(0, "line"), "0 lines");
        assert_eq!(counted(1204, "line"), "1,204 lines");
        assert_eq!(counted(2, "match"), "2 matches");
        assert_eq!(counted(4, "entry"), "4 entries");
        assert_eq!(counted(2, "key"), "2 keys");
        assert_eq!(counted(3, "new line"), "3 new lines");
        assert_eq!(counted(2, "more line"), "2 more lines");
    }
}
