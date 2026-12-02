//! Lua 5.4 pattern matching with a step limit.
//!
//! A port of the matcher in Lua's `lstrlib.c`. The C matcher runs inside
//! a single VM instruction, so the instruction-count hook never sees its
//! work, and a backtracking pattern such as
//! `string.rep("a-", 12) .. "b"` against 40 `a`s runs for hours. This port
//! counts every matching step against an allowance taken from the script
//! instruction budget and stops with [`MatchError::Budget`] when the
//! allowance runs out. Semantics (classes in the "C" locale, captures,
//! `%b`, `%f`, back-references, error messages) follow the C version.

const MAX_CALLS: u32 = 200;
const MAX_CAPTURES: usize = 32;
const CAP_UNFINISHED: isize = -1;
const CAP_POSITION: isize = -2;
const SPECIALS: &[u8] = b"^$*+?.([%-";
const ESC: u8 = b'%';

#[derive(Debug, PartialEq)]
pub(crate) enum MatchError {
    /// A malformed pattern or bad capture use; the message matches Lua's.
    Pattern(String),
    /// The step allowance ran out.
    Budget,
}

/// One capture value: a byte range of the subject or a position capture
/// (`()`, 1-based like Lua).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Capture {
    Range(usize, usize),
    Position(usize),
}

/// Does `pattern` contain no magic characters (so a plain search gives
/// the same answer)?
pub(crate) fn no_specials(pattern: &[u8]) -> bool {
    !pattern.iter().any(|b| SPECIALS.contains(b))
}

/// Lua's `posrelatI`: turns a 1-based, possibly negative start position
/// into a 1-based position clipped to at least 1.
pub(crate) fn start_position(pos: i64, len: usize) -> usize {
    if pos > 0 {
        usize::try_from(pos).unwrap_or(usize::MAX)
    } else if pos == 0 || pos.unsigned_abs() > len as u64 {
        1
    } else {
        len - pos.unsigned_abs() as usize + 1
    }
}

/// A plain substring search, charged one step per subject byte examined
/// plus the bytes compared at each candidate position.
pub(crate) fn find_plain(haystack: &[u8], needle: &[u8], allowance: u64) -> (Result<Option<usize>, MatchError>, u64) {
    let mut used = 0u64;
    if needle.is_empty() {
        return (Ok(Some(0)), used);
    }
    if needle.len() > haystack.len() {
        return (Ok(None), used);
    }
    for start in 0..=haystack.len() - needle.len() {
        used += 1;
        if haystack[start] == needle[0] {
            used += needle.len() as u64 / 8;
            if haystack[start..start + needle.len()] == *needle {
                return (Ok(Some(start)), used);
            }
        }
        if used > allowance {
            return (Err(MatchError::Budget), used);
        }
    }
    (Ok(None), used)
}

pub(crate) struct MatchState<'a> {
    src: &'a [u8],
    pat: &'a [u8],
    level: usize,
    capture: [(usize, isize); MAX_CAPTURES],
    calls_left: u32,
    used: u64,
    allowance: u64,
}

impl<'a> MatchState<'a> {
    /// `pat` must already have a leading `^` anchor removed by the caller.
    pub(crate) fn new(src: &'a [u8], pat: &'a [u8], allowance: u64) -> Self {
        Self { src, pat, level: 0, capture: [(0, 0); MAX_CAPTURES], calls_left: MAX_CALLS, used: 0, allowance }
    }

    /// Steps spent so far.
    pub(crate) fn used(&self) -> u64 {
        self.used
    }

    /// Lets a long-lived state (`gmatch`, `gsub`) take a fresh allowance
    /// and step count before its next match.
    pub(crate) fn refill(&mut self, allowance: u64) {
        self.used = 0;
        self.allowance = allowance;
    }

    /// Tries to match the whole pattern at subject offset `s`, returning
    /// the end offset of the match.
    pub(crate) fn match_at(&mut self, s: usize) -> Result<Option<usize>, MatchError> {
        self.level = 0;
        self.do_match(s, 0)
    }

    /// The captures of the last successful match. `whole` is the match's
    /// own range, used as the single capture when the pattern has none;
    /// `None` (as `string.find` passes) means no implicit capture.
    pub(crate) fn captures(&self, whole: Option<(usize, usize)>) -> Result<Vec<Capture>, MatchError> {
        let count = if self.level == 0 && whole.is_some() { 1 } else { self.level };
        let (s, e) = whole.unwrap_or((0, 0));
        (0..count).map(|i| self.capture_at(i, s, e)).collect()
    }

    /// Capture `index` (0-based) of the last match spanning `s..e`.
    pub(crate) fn capture_at(&self, index: usize, s: usize, e: usize) -> Result<Capture, MatchError> {
        if index >= self.level {
            if index != 0 {
                return Err(MatchError::Pattern(format!("invalid capture index %{}", index + 1)));
            }
            return Ok(Capture::Range(s, e));
        }
        let (init, len) = self.capture[index];
        match len {
            CAP_UNFINISHED => Err(MatchError::Pattern("unfinished capture".into())),
            CAP_POSITION => Ok(Capture::Position(init + 1)),
            len => Ok(Capture::Range(init, init + len as usize)),
        }
    }

    fn tick(&mut self) -> Result<(), MatchError> {
        self.used += 1;
        if self.used > self.allowance {
            Err(MatchError::Budget)
        } else {
            Ok(())
        }
    }

    /// Pattern byte at `i`, or `0` past the end (C reads the terminator).
    fn p(&self, i: usize) -> u8 {
        self.pat.get(i).copied().unwrap_or(0)
    }

    fn do_match(&mut self, s: usize, p: usize) -> Result<Option<usize>, MatchError> {
        if self.calls_left == 0 {
            return Err(MatchError::Pattern("pattern too complex".into()));
        }
        self.calls_left -= 1;
        let result = self.match_body(s, p);
        self.calls_left += 1;
        result
    }

    fn match_body(&mut self, mut s: usize, mut p: usize) -> Result<Option<usize>, MatchError> {
        loop {
            self.tick()?;
            if p == self.pat.len() {
                return Ok(Some(s));
            }
            match self.pat[p] {
                b'(' => {
                    return if self.p(p + 1) == b')' {
                        self.start_capture(s, p + 2, CAP_POSITION)
                    } else {
                        self.start_capture(s, p + 1, CAP_UNFINISHED)
                    };
                }
                b')' => return self.end_capture(s, p + 1),
                b'$' if p + 1 == self.pat.len() => return Ok((s == self.src.len()).then_some(s)),
                ESC if self.p(p + 1) == b'b' => match self.match_balance(s, p + 2)? {
                    Some(next) => {
                        s = next;
                        p += 4;
                    }
                    None => return Ok(None),
                },
                ESC if self.p(p + 1) == b'f' => {
                    p += 2;
                    if self.p(p) != b'[' {
                        return Err(MatchError::Pattern("missing '[' after '%f' in pattern".into()));
                    }
                    let ep = self.class_end(p)?;
                    let previous = if s == 0 { 0 } else { self.src[s - 1] };
                    let current = self.src.get(s).copied().unwrap_or(0);
                    if !self.match_bracket_class(previous, p, ep - 1) && self.match_bracket_class(current, p, ep - 1) {
                        p = ep;
                    } else {
                        return Ok(None);
                    }
                }
                ESC if self.p(p + 1).is_ascii_digit() => match self.match_capture(s, self.p(p + 1))? {
                    Some(next) => {
                        s = next;
                        p += 2;
                    }
                    None => return Ok(None),
                },
                _ => {
                    let ep = self.class_end(p)?;
                    let suffix = self.p(ep);
                    if !self.single_match(s, p, ep) {
                        if matches!(suffix, b'*' | b'?' | b'-') {
                            p = ep + 1;
                            continue;
                        }
                        return Ok(None);
                    }
                    match suffix {
                        b'?' => {
                            if let Some(end) = self.do_match(s + 1, ep + 1)? {
                                return Ok(Some(end));
                            }
                            p = ep + 1;
                        }
                        b'+' => return self.max_expand(s + 1, p, ep),
                        b'*' => return self.max_expand(s, p, ep),
                        b'-' => return self.min_expand(s, p, ep),
                        _ => {
                            s += 1;
                            p = ep;
                        }
                    }
                }
            }
        }
    }

    fn class_end(&self, p: usize) -> Result<usize, MatchError> {
        let len = self.pat.len();
        let first = self.pat[p];
        let mut p = p + 1;
        match first {
            ESC => {
                if p >= len {
                    return Err(MatchError::Pattern("malformed pattern (ends with '%')".into()));
                }
                Ok(p + 1)
            }
            b'[' => {
                if self.p(p) == b'^' {
                    p += 1;
                }
                loop {
                    if p >= len {
                        return Err(MatchError::Pattern("malformed pattern (missing ']')".into()));
                    }
                    let c = self.pat[p];
                    p += 1;
                    if c == ESC && p < len {
                        p += 1;
                    }
                    if self.p(p) == b']' {
                        return Ok(p + 1);
                    }
                }
            }
            _ => Ok(p),
        }
    }

    fn single_match(&self, s: usize, p: usize, ep: usize) -> bool {
        let Some(&c) = self.src.get(s) else { return false };
        match self.pat[p] {
            b'.' => true,
            ESC => match_class(c, self.p(p + 1)),
            b'[' => self.match_bracket_class(c, p, ep - 1),
            literal => literal == c,
        }
    }

    /// `p` is at the `[`, `ec` at the closing `]`.
    fn match_bracket_class(&self, c: u8, mut p: usize, ec: usize) -> bool {
        let mut matched = true;
        if self.p(p + 1) == b'^' {
            matched = false;
            p += 1;
        }
        loop {
            p += 1;
            if p >= ec {
                break;
            }
            if self.pat[p] == ESC {
                p += 1;
                if match_class(c, self.p(p)) {
                    return matched;
                }
            } else if self.p(p + 1) == b'-' && p + 2 < ec {
                p += 2;
                if self.pat[p - 2] <= c && c <= self.pat[p] {
                    return matched;
                }
            } else if self.pat[p] == c {
                return matched;
            }
        }
        !matched
    }

    fn match_balance(&mut self, s: usize, p: usize) -> Result<Option<usize>, MatchError> {
        if p + 1 >= self.pat.len() {
            return Err(MatchError::Pattern("malformed pattern (missing arguments to '%b')".into()));
        }
        if self.src.get(s) != Some(&self.pat[p]) {
            return Ok(None);
        }
        let (open, close) = (self.pat[p], self.pat[p + 1]);
        let mut depth = 1usize;
        let mut s = s + 1;
        while s < self.src.len() {
            self.tick()?;
            let c = self.src[s];
            if c == close {
                depth -= 1;
                if depth == 0 {
                    return Ok(Some(s + 1));
                }
            } else if c == open {
                depth += 1;
            }
            s += 1;
        }
        Ok(None)
    }

    fn max_expand(&mut self, s: usize, p: usize, ep: usize) -> Result<Option<usize>, MatchError> {
        let mut count = 0usize;
        while self.single_match(s + count, p, ep) {
            self.tick()?;
            count += 1;
        }
        loop {
            if let Some(end) = self.do_match(s + count, ep + 1)? {
                return Ok(Some(end));
            }
            if count == 0 {
                return Ok(None);
            }
            count -= 1;
        }
    }

    fn min_expand(&mut self, mut s: usize, p: usize, ep: usize) -> Result<Option<usize>, MatchError> {
        loop {
            if let Some(end) = self.do_match(s, ep + 1)? {
                return Ok(Some(end));
            }
            if self.single_match(s, p, ep) {
                s += 1;
            } else {
                return Ok(None);
            }
        }
    }

    fn start_capture(&mut self, s: usize, p: usize, what: isize) -> Result<Option<usize>, MatchError> {
        if self.level >= MAX_CAPTURES {
            return Err(MatchError::Pattern("too many captures".into()));
        }
        self.capture[self.level] = (s, what);
        self.level += 1;
        let result = self.do_match(s, p)?;
        if result.is_none() {
            self.level -= 1;
        }
        Ok(result)
    }

    fn end_capture(&mut self, s: usize, p: usize) -> Result<Option<usize>, MatchError> {
        let open = (0..self.level)
            .rev()
            .find(|&l| self.capture[l].1 == CAP_UNFINISHED)
            .ok_or_else(|| MatchError::Pattern("invalid pattern capture".into()))?;
        self.capture[open].1 = (s - self.capture[open].0) as isize;
        let result = self.do_match(s, p)?;
        if result.is_none() {
            self.capture[open].1 = CAP_UNFINISHED;
        }
        Ok(result)
    }

    fn match_capture(&mut self, s: usize, digit: u8) -> Result<Option<usize>, MatchError> {
        let index = i32::from(digit) - i32::from(b'1');
        if index < 0 || index as usize >= self.level || self.capture[index as usize].1 == CAP_UNFINISHED {
            return Err(MatchError::Pattern(format!("invalid capture index %{}", index + 1)));
        }
        let (init, len) = self.capture[index as usize];
        let Ok(len) = usize::try_from(len) else { return Ok(None) };
        if self.src.len() - s >= len && self.src[init..init + len] == self.src[s..s + len] {
            Ok(Some(s + len))
        } else {
            Ok(None)
        }
    }
}

/// Lua's `match_class` in the "C" locale.
fn match_class(c: u8, class: u8) -> bool {
    let result = match class.to_ascii_lowercase() {
        b'a' => c.is_ascii_alphabetic(),
        b'c' => c.is_ascii_control(),
        b'd' => c.is_ascii_digit(),
        b'g' => c.is_ascii_graphic(),
        b'l' => c.is_ascii_lowercase(),
        b'p' => c.is_ascii_punctuation(),
        b's' => matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r'),
        b'u' => c.is_ascii_uppercase(),
        b'w' => c.is_ascii_alphanumeric(),
        b'x' => c.is_ascii_hexdigit(),
        _ => return class == c,
    };
    if class.is_ascii_uppercase() {
        !result
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `string.find`-style search returning (start, end) 1-based plus captures as strings.
    fn find(src: &str, pat: &str) -> Result<Option<(usize, usize, Vec<String>)>, MatchError> {
        let (anchor, pat) = match pat.strip_prefix('^') {
            Some(rest) => (true, rest),
            None => (false, pat),
        };
        let mut ms = MatchState::new(src.as_bytes(), pat.as_bytes(), u64::MAX);
        let mut s = 0;
        loop {
            if let Some(e) = ms.match_at(s)? {
                let caps = ms
                    .captures(None)?
                    .into_iter()
                    .map(|c| match c {
                        Capture::Range(a, b) => src[a..b].to_string(),
                        Capture::Position(p) => p.to_string(),
                    })
                    .collect();
                return Ok(Some((s + 1, e, caps)));
            }
            if anchor || s >= src.len() {
                return Ok(None);
            }
            s += 1;
        }
    }

    #[test]
    fn matches_like_lua() {
        assert_eq!(find("hello world", "o w"), Ok(Some((5, 7, vec![]))));
        assert_eq!(find("hello", "l+"), Ok(Some((3, 4, vec![]))));
        assert_eq!(find("  trim  ", "^%s*(.-)%s*$"), Ok(Some((1, 8, vec!["trim".into()]))));
        assert_eq!(find("key = value", "(%w+)%s*=%s*(%w+)"), Ok(Some((1, 11, vec!["key".into(), "value".into()]))));
        assert_eq!(find("abc", "()b()"), Ok(Some((2, 2, vec!["2".into(), "3".into()]))));
        assert_eq!(find("f(a(b)c)d", "%b()"), Ok(Some((2, 8, vec![]))));
        assert_eq!(find("THE (quick) fox", "%f[%a]%a+"), Ok(Some((1, 3, vec![]))));
        assert_eq!(find("abab", "(ab)%1"), Ok(Some((1, 4, vec!["ab".into()]))));
        assert_eq!(find("x1y", "[%d]"), Ok(Some((2, 2, vec![]))));
        assert_eq!(find("a-z", "[^a-y]"), Ok(Some((2, 2, vec![]))));
        assert_eq!(find("aaa", "^b?a"), Ok(Some((1, 1, vec![]))));
        assert_eq!(find("abc", "^b"), Ok(None));
        assert_eq!(find("abc", "c$"), Ok(Some((3, 3, vec![]))));
        assert_eq!(find("a$b", "$b"), Ok(Some((2, 3, vec![]))));
        assert_eq!(find("", ""), Ok(Some((1, 0, vec![]))));
    }

    #[test]
    fn malformed_patterns_report_lua_messages() {
        assert_eq!(find("a", "%"), Err(MatchError::Pattern("malformed pattern (ends with '%')".into())));
        assert_eq!(find("a", "[a"), Err(MatchError::Pattern("malformed pattern (missing ']')".into())));
        assert_eq!(find("a", "(a"), Err(MatchError::Pattern("unfinished capture".into())));
        assert_eq!(find("a", "a)"), Err(MatchError::Pattern("invalid pattern capture".into())));
        assert_eq!(find("a", "%1"), Err(MatchError::Pattern("invalid capture index %1".into())));
        assert_eq!(find("a", "%f"), Err(MatchError::Pattern("missing '[' after '%f' in pattern".into())));
    }

    #[test]
    fn backtracking_is_bounded_by_the_allowance() {
        let src = "a".repeat(40);
        let pat = format!("{}b", "a-".repeat(12));
        let mut ms = MatchState::new(src.as_bytes(), pat.as_bytes(), 1_000_000);
        let mut result = Ok(None);
        for s in 0..=src.len() {
            result = ms.match_at(s);
            if result.is_err() {
                break;
            }
        }
        assert_eq!(result, Err(MatchError::Budget));
        assert!(ms.used() <= 1_000_001);
    }

    #[test]
    fn plain_search_is_bounded_by_the_allowance() {
        assert_eq!(find_plain(b"hello", b"ll", 100).0, Ok(Some(2)));
        assert_eq!(find_plain(b"hello", b"", 100).0, Ok(Some(0)));
        let hay = vec![b'a'; 100_000];
        assert_eq!(find_plain(&hay, b"ab", 1_000).0, Err(MatchError::Budget));
    }

    #[test]
    fn start_positions_follow_posrelat() {
        assert_eq!(start_position(1, 5), 1);
        assert_eq!(start_position(0, 5), 1);
        assert_eq!(start_position(-2, 5), 4);
        assert_eq!(start_position(-9, 5), 1);
        assert_eq!(start_position(9, 5), 9);
    }
}
