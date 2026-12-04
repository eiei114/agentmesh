//! CodeRabbit header normalization, matching `_strip_coderabbit_header`.
//!
//! The Python module expresses the header rules as a fixed set of regexes. This
//! port keeps them as fixed tables and linear matchers instead of pulling a
//! regex engine in: every pattern is anchored at the start of the text, every
//! alternative is a literal, and the only repetition is over literal
//! whitespace/word/emoji classes. A linear scan therefore produces the same
//! result as the regex engine, with no backtracking to reproduce.
//!
//! Semantics are code-point based, like Python's `str`, never byte based.

/// Python's `str.isspace()` / `\s` for `str` patterns.
///
/// Rust's `char::is_whitespace` follows the Unicode `White_Space` property and
/// therefore omits `U+001C`-`U+001F`, which Python counts as whitespace.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\u{1c}'..='\u{1f}')
}

/// Python's `\w` for `str` patterns.
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Python's `\d` for `str` patterns, restricted to ASCII decimal digits.
///
/// `Length of output:` is machine generated as ASCII, so a non-ASCII decimal
/// digit there is not a case this port has to reproduce.
fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

pub fn to_chars(value: &str) -> Vec<char> {
    value.chars().collect()
}

fn collect_string(value: &[char]) -> String {
    value.iter().collect()
}

/// Python's `str.strip()` with no argument.
fn strip(value: &[char]) -> &[char] {
    let start = value
        .iter()
        .position(|c| !is_space(*c))
        .unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|c| !is_space(*c))
        .map_or(start, |index| index + 1);
    &value[start..end.max(start)]
}

/// Python's `str.strip(" -|")`.
fn strip_punctuation(value: &[char]) -> &[char] {
    let start = value
        .iter()
        .position(|c| !matches!(c, ' ' | '-' | '|'))
        .unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|c| !matches!(c, ' ' | '-' | '|'))
        .map_or(start, |index| index + 1);
    &value[start..end.max(start)]
}

fn skip_space(value: &[char], from: usize) -> usize {
    let mut index = from;
    while value.get(index).is_some_and(|c| is_space(*c)) {
        index += 1;
    }
    index
}

/// `LEADING_EMOJI_RE`: leading whitespace, U+2600-U+27BF, U+1F300-U+1FAFF and U+FE0F.
fn is_leading_emoji(c: char) -> bool {
    is_space(c) || matches!(c, '\u{2600}'..='\u{27bf}' | '\u{1f300}'..='\u{1faff}' | '\u{fe0f}')
}

fn leading_emoji_len(value: &[char]) -> usize {
    value
        .iter()
        .position(|c| !is_leading_emoji(*c))
        .unwrap_or(value.len())
}

/// The emoji set shared by `CODERABBIT_HEADER_RE`'s two prefix groups.
fn is_header_emoji(c: char) -> bool {
    matches!(
        c,
        '\u{26a0}'
            | '\u{1f7e0}'
            | '\u{1f7e1}'
            | '\u{1f534}'
            | '\u{2139}'
            | '\u{1f4a1}'
            | '\u{fe0f}'
    )
}

/// ASCII case-insensitive prefix match, returning the end index.
fn match_ci(value: &[char], from: usize, literal: &str) -> Option<usize> {
    let expected: Vec<char> = literal.chars().collect();
    if value.len() < from + expected.len() {
        return None;
    }
    let hit = expected
        .iter()
        .enumerate()
        .all(|(offset, want)| value[from + offset].eq_ignore_ascii_case(want));
    hit.then_some(from + expected.len())
}

fn match_ci_any(value: &[char], from: usize, literals: &[&str]) -> Option<usize> {
    literals
        .iter()
        .find_map(|literal| match_ci(value, from, literal))
}

/// `(?:EMOJI\s*)*`.
fn skip_header_emoji_run(value: &[char], from: usize) -> usize {
    let mut index = from;
    while value.get(index).is_some_and(|c| is_header_emoji(*c)) {
        index = skip_space(value, index + 1);
    }
    index
}

const HEADER_TYPES: &[&str] = &[
    "Potential issue",
    "Refactor suggestion",
    "Verification inconclusive",
    "Nitpick",
];

const SEVERITIES: &[&str] = &["Major", "Minor", "Critical", "Medium", "Low", "Trivial"];

/// Length of the `CODERABBIT_HEADER_RE` match at the start of `value`, if any.
fn coderabbit_header_len(value: &[char]) -> Option<usize> {
    let mut index = skip_header_emoji_run(value, 0);
    index = match_ci_any(value, index, HEADER_TYPES)?;
    // `[^|]*\|\s*`: the first pipe after the header type is mandatory.
    index = value[index..].iter().position(|c| *c == '|')? + index + 1;
    index = skip_space(value, index);
    index = skip_header_emoji_run(value, index);
    if let Some(end) = match_ci_any(value, index, SEVERITIES) {
        index = end;
    }
    Some(skip_space(value, index))
}

/// One alternative of a `HEADER_SEGMENT_RES` pattern.
///
/// `Text` matches a literal case-insensitively, `Space` matches one or more
/// whitespace characters (Python's `\s*`, greedy, so an empty run is allowed
/// when it is the last part), and `Char` matches one specific character.
enum Part {
    Text(&'static str),
    Space,
    Char(char),
}

fn match_parts(value: &[char], from: usize, parts: &[Part]) -> Option<usize> {
    let mut index = from;
    for part in parts {
        match part {
            Part::Text(literal) => index = match_ci(value, index, literal)?,
            Part::Space => index = skip_space(value, index),
            Part::Char(want) => {
                if value.get(index) != Some(want) {
                    return None;
                }
                index += 1;
            }
        }
    }
    Some(index)
}

/// Generic form of `Stability & Availability`, `Data Integrity & Integration`,
/// `Maintainability & Code Quality`, `Security & Privacy`,
/// `Performance & Scalability` and `Testing & Reliability`.
fn degrees_phrase(head: &'static str, tail: &'static str) -> Vec<Part> {
    vec![
        Part::Text(head),
        Part::Space,
        Part::Char('&'),
        Part::Space,
        Part::Text(tail),
    ]
}

fn segment_alternatives() -> Vec<Vec<Part>> {
    let plain: &[&'static str] = &[
        "Potential issue",
        "Refactor suggestion",
        "Verification inconclusive",
        "Nitpick",
    ];
    let mut alternatives: Vec<Vec<Part>> =
        plain.iter().map(|text| vec![Part::Text(text)]).collect();
    alternatives.push(degrees_phrase("Stability", "Availability"));
    alternatives.push(vec![Part::Text("Functional Correctness")]);
    alternatives.push(degrees_phrase("Data Integrity", "Integration"));
    alternatives.push(degrees_phrase("Maintainability", "Code Quality"));
    alternatives.push(degrees_phrase("Security", "Privacy"));
    alternatives.push(degrees_phrase("Performance", "Scalability"));
    alternatives.push(degrees_phrase("Testing", "Reliability"));
    alternatives
}

fn label_alternatives(labels: &[&'static str]) -> Vec<Vec<Part>> {
    labels.iter().map(|text| vec![Part::Text(text)]).collect()
}

/// `\s*(?:\|\s*)?` after each segment alternative.
fn skip_pipe_tail(value: &[char], from: usize) -> usize {
    let index = skip_space(value, from);
    if value.get(index) == Some(&'|') {
        skip_space(value, index + 1)
    } else {
        index
    }
}

/// `^(?:Repository:\s*\S+\s*)?(?:Length of output:\s*\d+\s*)?(?:---+)?\s*`.
fn strip_metadata_prefix_len(value: &[char]) -> usize {
    let mut index = 0;
    if let Some(end) = match_ci(value, index, "Repository:") {
        let after = skip_space(value, end);
        let word_end = value[after..]
            .iter()
            .position(|c| is_space(*c))
            .map_or(value.len(), |offset| after + offset);
        if word_end > after {
            index = skip_space(value, word_end);
        }
    }
    if let Some(end) = match_ci(value, index, "Length of output:") {
        let after = skip_space(value, end);
        let digits_end = value[after..]
            .iter()
            .position(|c| !is_digit(*c))
            .map_or(value.len(), |offset| after + offset);
        if digits_end > after {
            index = skip_space(value, digits_end);
        }
    }
    if value.get(index) == Some(&'-') {
        let dashes = value[index..]
            .iter()
            .position(|c| *c != '-')
            .unwrap_or(value.len() - index);
        // `(?:---+)?`: fewer than three hyphens is not a match.
        if dashes >= 3 {
            index += dashes;
        }
    }
    skip_space(value, index)
}

/// Length of the segment-pattern match at the start of `value` for one entry of
/// `HEADER_SEGMENT_RES`, or `None` when that pattern does not consume anything.
///
/// A zero-length match is reported as `None`: Python's `re.sub` with an empty
/// replacement leaves the text untouched, and every segment pattern is
/// anchored, so no other match exists.
fn header_segment_len(value: &[char], group: usize) -> Option<usize> {
    let alternatives = match group {
        0 => segment_alternatives(),
        1 => label_alternatives(SEVERITIES),
        2 => label_alternatives(&[
            "Quick win",
            "Heavy lift",
            "Analysis chain",
            "Web query",
            "Script executed",
            "CodeRabbit review",
        ]),
        _ => {
            let end = strip_metadata_prefix_len(value);
            return (end > 0).then_some(end);
        }
    };
    for parts in &alternatives {
        if let Some(end) = match_parts(value, 0, parts) {
            let end = skip_pipe_tail(value, end);
            if end > 0 {
                return Some(end);
            }
        }
    }
    None
}

/// One pass of a `HEADER_SEGMENT_RES` entry: `pattern.sub("", text).strip()`.
fn apply_segment_pattern(value: &[char], group: usize) -> Vec<char> {
    let rest = match header_segment_len(value, group) {
        Some(len) => &value[len..],
        None => value,
    };
    strip(rest).to_vec()
}

/// Replace every match of `find` with one space.
fn replace_with_space(value: &[char], find: impl Fn(&[char]) -> Option<usize>) -> Vec<char> {
    let mut out = Vec::with_capacity(value.len());
    let mut index = 0;
    while index < value.len() {
        match find(&value[index..]) {
            Some(len) if len > 0 => {
                out.push(' ');
                index += len;
            }
            _ => {
                out.push(value[index]);
                index += 1;
            }
        }
    }
    out
}

/// `<[^>]+>`: a complete tag.
///
/// `[^>]+` requires at least one character that is not `>`, so `<>` is not a
/// tag and consumes nothing.
fn html_tag_len(value: &[char]) -> Option<usize> {
    if value.first() != Some(&'<') {
        return None;
    }
    let offset = value[1..].iter().position(|c| *c == '>')?;
    (offset > 0).then_some(offset + 2)
}

/// `<\s*/?\s*\w+\b`: a tag CodeRabbit truncated before its closing `>`.
fn truncated_tag_len(value: &[char]) -> Option<usize> {
    if value.first() != Some(&'<') {
        return None;
    }
    let mut index = skip_space(value, 1);
    if value.get(index) == Some(&'/') {
        index = skip_space(value, index + 1);
    }
    let start = index;
    while value.get(index).is_some_and(|c| is_word(*c)) {
        index += 1;
    }
    (index > start).then_some(index)
}

fn is_stripped_emoji(c: char) -> bool {
    matches!(
        c,
        '\u{1f9e9}' | '\u{1f310}' | '\u{1f3c1}' | '\u{26a1}' | '\u{1fa7a}'
    )
}

const PHRASES_BEFORE_COLON: &[&str] = &[
    "script executed",
    "web query",
    "analysis chain",
    "length of output",
];

/// `(?i)(?:script executed|web query|analysis chain|length of output):\s*`.
fn phrase_len(value: &[char]) -> Option<usize> {
    let end = match_ci_any(value, 0, PHRASES_BEFORE_COLON)?;
    if value.get(end) != Some(&':') {
        return None;
    }
    Some(skip_space(value, end + 1))
}

/// `(?i)^repository:\s*\S+\s*`, removing the prefix.
fn strip_repository_prefix(value: &[char]) -> &[char] {
    let Some(end) = match_ci(value, 0, "repository:") else {
        return value;
    };
    let after = skip_space(value, end);
    let word_end = value[after..]
        .iter()
        .position(|c| is_space(*c))
        .map_or(value.len(), |offset| after + offset);
    if word_end == after {
        return value;
    }
    &value[skip_space(value, word_end)..]
}

/// `---+` replaced with one space. Three or more hyphens are a match; one or
/// two are not.
fn collapse_dashes(value: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(value.len());
    let mut index = 0;
    while index < value.len() {
        if value[index] == '-' {
            let run = value[index..]
                .iter()
                .position(|c| *c != '-')
                .unwrap_or(value.len() - index);
            if run >= 3 {
                out.push(' ');
            } else {
                out.resize(out.len() + run, '-');
            }
            index += run;
        } else {
            out.push(value[index]);
            index += 1;
        }
    }
    out
}

/// `\s+` replaced with one space.
pub fn collapse_space(value: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(value.len());
    let mut index = 0;
    while index < value.len() {
        if is_space(value[index]) {
            out.push(' ');
            while value.get(index).is_some_and(|c| is_space(*c)) {
                index += 1;
            }
        } else {
            out.push(value[index]);
            index += 1;
        }
    }
    out
}

/// Python's `str.strip()` with no argument, over a plain string.
pub fn strip_space(value: &str) -> String {
    collect_string(strip(&to_chars(value)))
}

/// `re.sub(r"\s+", " ", value)`, leaving the ends in place.
pub fn collapse_space_str(value: &str) -> String {
    collect_string(&collapse_space(&to_chars(value)))
}

/// `_strip_coderabbit_header`, as a pure function over supplied text.
pub fn strip_coderabbit_header(value: &str) -> String {
    let mut text: Vec<char> = strip(&to_chars(value)).to_vec();
    let emoji = leading_emoji_len(&text);
    text.drain(..emoji);
    if let Some(len) = coderabbit_header_len(&text) {
        text.drain(..len);
    }
    loop {
        let mut changed = false;
        let leading = text
            .iter()
            .position(|c| !matches!(c, '|' | ' '))
            .unwrap_or(text.len());
        text = strip(&text[leading..]).to_vec();
        for group in 0..4 {
            let applied = apply_segment_pattern(&text, group);
            if applied != text {
                text = applied;
                changed = true;
            }
        }
        let emoji = leading_emoji_len(&text);
        if emoji > 0 {
            text.drain(..emoji);
            changed = true;
        }
        if !changed {
            break;
        }
    }
    let mut text = replace_with_space(&text, html_tag_len);
    text = replace_with_space(&text, truncated_tag_len);
    let text: Vec<char> = text
        .into_iter()
        .map(|c| if is_stripped_emoji(c) { ' ' } else { c })
        .collect();
    let mut text = replace_with_space(&text, phrase_len);
    let stripped = strip_repository_prefix(&text).to_vec();
    text = stripped;
    let mut text = collapse_dashes(&text);
    text = collapse_space(&text);
    collect_string(strip_punctuation(&text))
}
