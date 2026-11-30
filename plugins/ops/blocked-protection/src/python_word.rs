mod ranges {
    include!("python_word_ranges.rs");
}

/// Python `re`'s Unicode `\w`, used by `\b` after an ASCII verb.
/// Rust's `is_alphanumeric` also accepts some combining marks (e.g. U+0345).
pub(super) fn is_word(ch: char) -> bool {
    let code = u32::from(ch);
    let index = ranges::WORD_RANGES.partition_point(|&(_, end)| end < code);
    ranges::WORD_RANGES
        .get(index)
        .is_some_and(|&(start, _)| start <= code)
}
