//! Text folding and word matching for the session search: case and accents are ignored, a word
//! matches at word starts, and hyphens, underscores and plurals do not get in the way.

use std::rc::Rc;

use memchr::memmem;

/// Base letters for the Latin-1 Supplement and Latin Extended-A ranges, one per source char.
const LATIN: &[(&str, char)] = &[
    ("àáâãäåāăą", 'a'),
    ("çćĉċč", 'c'),
    ("ďđ", 'd'),
    ("èéêëēĕėęě", 'e'),
    ("ĝğġģ", 'g'),
    ("ĥħ", 'h'),
    ("ìíîïĩīĭįıİ", 'i'),
    ("ĵ", 'j'),
    ("ķĸ", 'k'),
    ("ĺļľŀł", 'l'),
    ("ñńņňŉŋ", 'n'),
    ("òóôõöøōŏő", 'o'),
    ("ŕŗř", 'r'),
    ("śŝşš", 's'),
    ("ţťŧ", 't'),
    ("ùúûüũūŭůűų", 'u'),
    ("ŵ", 'w'),
    ("ýÿŷ", 'y'),
    ("źżž", 'z'),
];

/// Maps one char to exactly one folded char.
fn fold_char(c: char) -> char {
    // Upper-case Latin letters in the ranges lowercase to a char the table lists
    let lower = c.to_lowercase().next().unwrap_or(c);
    if lower.is_ascii() {
        return lower;
    }
    LATIN
        .iter()
        .find(|(chars, _)| chars.contains(lower))
        .map_or(lower, |&(_, base)| base)
}

/// Lowercases `text` and removes Latin diacritics, one output char per input char.
///
/// The one-to-one mapping keeps char offsets of the original and the folded text aligned, so a
/// match found in folded text can be highlighted in the original.
pub fn fold(text: &str) -> String {
    text.chars().map(fold_char).collect()
}

/// One search word with the plural variants it also matches.
#[derive(Debug, Clone)]
pub struct Word {
    /// The word as typed, folded, followed by its plural variants.
    variants: Vec<String>,
    /// Finders for the variants, built once, leaving out a variant another one starts: hits of
    /// that one find it too. A hit is only a candidate for `match_at`; matches that run across a
    /// joiner are found by `find_compound`.
    needles: Vec<memmem::Finder<'static>>,
    /// ASCII chars that may precede and follow a joiner inside a match; others always pass.
    around_joiner: (u128, u128),
    /// The variants long enough to take a typo, as close matches look for them.
    close: Vec<Close>,
    /// Finders for pieces of those variants: a close match holds one of them intact.
    pieces: Vec<memmem::Finder<'static>>,
}

impl PartialEq for Word {
    fn eq(&self, other: &Word) -> bool {
        self.variants == other.variants
    }
}

impl Eq for Word {}

impl Word {
    fn new(text: String) -> Word {
        let mut variants = vec![text.clone()];
        let mut add = |v: String| {
            // A one or two char stem (`es` -> `e`) would match nearly every word
            if v.chars().count() >= 3 && !variants.contains(&v) {
                variants.push(v);
            }
        };
        if let Some(stem) = text.strip_suffix('s') {
            add(stem.to_string());
        }
        if let Some(stem) = text.strip_suffix("es") {
            add(stem.to_string());
        }
        if let Some(stem) = text.strip_suffix("oes") {
            add(format!("{stem}ao"));
        }
        // A whole variant is a rarer needle than its first chars, so it has fewer false hits
        let needles = variants
            .iter()
            .enumerate()
            .filter(|&(i, v)| {
                let shorter = |(j, u): (usize, &String)| j != i && v.starts_with(u.as_str());
                !v.is_empty() && !variants.iter().enumerate().any(shorter)
            })
            .map(|(_, v)| memmem::Finder::new(v).into_owned())
            .collect();
        let mut around_joiner = (0u128, 0u128);
        for v in &variants {
            let chars: Vec<char> = v.chars().collect();
            for pair in chars.windows(2) {
                around_joiner.0 |= ascii_bit(pair[0]);
                around_joiner.1 |= ascii_bit(pair[1]);
            }
        }
        let close: Vec<Close> = variants
            .iter()
            .map(|v| Close::new(v))
            .filter(|c| c.max > 0)
            .collect();
        let pieces = pieces(&close)
            .iter()
            .map(|p| memmem::Finder::new(p).into_owned())
            .collect();
        Word {
            variants,
            needles,
            around_joiner,
            close,
            pieces,
        }
    }

    /// The folded word as typed.
    pub fn text(&self) -> &str {
        &self.variants[0]
    }

    /// Whether the word may match closely: it is long enough to take a typo.
    pub fn takes_typos(&self) -> bool {
        !self.close.is_empty()
    }
}

/// A search query: its folded words.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    words: Vec<Word>,
}

impl Query {
    /// Folds `text`, drops `-` and `_`, and splits it on whitespace.
    pub fn parse(text: &str) -> Query {
        let folded: String = fold(text)
            .chars()
            .filter(|c| !matches!(c, '-' | '_'))
            .collect();
        Query {
            words: folded
                .split_whitespace()
                .map(|w| Word::new(w.to_string()))
                .collect(),
        }
    }

    /// True when the query has no words.
    pub fn is_blank(&self) -> bool {
        self.words.is_empty()
    }

    /// The query's words.
    pub fn words(&self) -> &[Word] {
        &self.words
    }
}

/// The bit of an ASCII char in a 128-bit set.
fn ascii_bit(c: char) -> u128 {
    1u128 << (u32::from(c) & 127)
}

fn is_joiner(c: char) -> bool {
    matches!(c, '-' | '_')
}

/// True when a word may start at byte `pos` of `text`.
fn at_word_start(text: &str, pos: usize) -> bool {
    text[..pos]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric())
}

/// Matches `variant` at `pos`, skipping `-`/`_` inside the compound; returns the match end.
fn match_at(text: &str, pos: usize, variant: &str) -> Option<usize> {
    let mut chars = text[pos..].char_indices().peekable();
    for (i, want) in variant.chars().enumerate() {
        if i > 0 {
            while chars.next_if(|&(_, c)| is_joiner(c)).is_some() {}
        }
        let (_, got) = chars.next()?;
        if got != want {
            return None;
        }
    }
    Some(chars.peek().map_or(text.len(), |&(i, _)| pos + i))
}

/// Keeps the earliest hit, and at the same start the longer one.
fn keep(best: &mut Option<(usize, usize)>, hit: (usize, usize)) {
    if best.is_none_or(|(s, e)| hit.0 < s || (hit.0 == s && hit.1 > e)) {
        *best = Some(hit);
    }
}

/// A joiner of a text: its byte offset, then the bytes before and after it, a space at either
/// end of the text, packed in that order from the high bits.
type Joiner = u64;

/// The joiner at byte `at` of `bytes`.
fn joiner(bytes: &[u8], at: usize) -> Joiner {
    let before = at.checked_sub(1).map_or(b' ', |i| bytes[i]);
    let after = bytes.get(at + 1).copied().unwrap_or(b' ');
    (at as u64) << 16 | u64::from(before) << 8 | u64::from(after)
}

/// The joiners, `-` and `_`, of a folded text, listed once to find words in it again and again
/// without looking for them each time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Joiners(Rc<[Joiner]>);

impl Joiners {
    /// Lists the joiners of the folded `text`.
    pub fn new(text: &str) -> Joiners {
        let bytes = text.as_bytes();
        let all = memchr::memchr2_iter(b'-', b'_', bytes).map(|at| joiner(bytes, at));
        Joiners(all.collect())
    }
}

/// Start of the first match in a compound (a run of alphanumerics and joiners) that holds a
/// joiner, at or after `from` and not after `limit`; `joiners` are the text's joiners from
/// `from` on, in order.
///
/// The variant needles cannot see these matches, as a joiner may sit anywhere in a variant.
fn find_compound(
    text: &str,
    word: &Word,
    from: usize,
    limit: usize,
    joiners: impl Iterator<Item = Joiner>,
) -> Option<(usize, usize)> {
    let in_compound = |c: char| c.is_alphanumeric() || is_joiner(c);
    // A non-ASCII byte belongs to a non-ASCII char, which always passes
    let passes = |b: u64, set: u128| b >= 0x80 || set & (1u128 << b) != 0;
    let mut at = from;
    for packed in joiners {
        let joiner = (packed >> 16) as usize;
        if joiner < at {
            continue;
        }
        at = joiner + 1;
        // A match that crosses this joiner needs a variant pair around it; most joiners have none
        let (before, after) = (packed >> 8 & 0xff, packed & 0xff);
        let (before_set, after_set) = word.around_joiner;
        if !(passes(before, before_set) && passes(after, after_set)) {
            continue;
        }
        let start = text[..joiner]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| in_compound(c))
            .last()
            .map_or(joiner, |(i, _)| i);
        if start > limit {
            return None;
        }
        let end = text[joiner..]
            .find(|c| !in_compound(c))
            .map_or(text.len(), |i| joiner + i);
        let mut pos = start;
        for part in text[start..end].split_inclusive(is_joiner) {
            let first = part.chars().next();
            let may_start = first.is_some_and(|c| word.variants.iter().any(|v| v.starts_with(c)));
            if may_start && pos >= from && pos <= limit && at_word_start(text, pos) {
                let longest = word
                    .variants
                    .iter()
                    .filter_map(|v| match_at(text, pos, v))
                    .max();
                if let Some(end) = longest {
                    return Some((pos, end));
                }
            }
            pos += part.len();
        }
        at = end;
    }
    None
}

/// Byte range in the folded `text` of the next match of `word` at or after `from`.
///
/// A match starts at a word start and may run across `-`/`_` inside a compound. The word also
/// matches its plural variants.
pub fn find(text: &str, word: &Word, from: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let rest = bytes.get(from..).unwrap_or_default();
    let joiners = memchr::memchr2_iter(b'-', b'_', rest).map(|i| joiner(bytes, from + i));
    find_with(text, word, from, joiners)
}

/// Like [`find`], with `joiners` the joiners of `text`.
pub fn find_in(text: &str, joiners: &Joiners, word: &Word, from: usize) -> Option<(usize, usize)> {
    let past = joiners.0.partition_point(|&j| ((j >> 16) as usize) < from);
    find_with(text, word, from, joiners.0[past..].iter().copied())
}

/// [`find`], with the text's joiners from `from` on given.
fn find_with(
    text: &str,
    word: &Word,
    from: usize,
    joiners: impl Iterator<Item = Joiner>,
) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    for needle in &word.needles {
        let mut at = from;
        while let Some(rel) = text.get(at..).and_then(|rest| needle.find(rest.as_bytes())) {
            let pos = at + rel;
            if best.is_some_and(|(s, _)| pos > s) {
                break;
            }
            if at_word_start(text, pos) {
                let longest = word
                    .variants
                    .iter()
                    .filter_map(|v| match_at(text, pos, v))
                    .max();
                if let Some(end) = longest {
                    keep(&mut best, (pos, end));
                    break;
                }
            }
            at = pos + text[pos..].chars().next().map_or(1, char::len_utf8);
        }
    }
    if word.variants.iter().any(|v| v.chars().nth(1).is_some()) {
        let limit = best.map_or(usize::MAX, |(s, _)| s);
        if let Some(hit) = find_compound(text, word, from, limit, joiners) {
            keep(&mut best, hit);
        }
    }
    best
}

/// How many typos a word of `chars` chars may take in a close match.
fn typos(chars: usize) -> usize {
    match chars {
        0..=4 => 0,
        5..=7 => 1,
        _ => 2,
    }
}

/// One variant of a word as a close match looks for it.
#[derive(Debug, Clone)]
struct Close {
    chars: Vec<char>,
    /// The typos it may take.
    max: usize,
    /// The letters it holds, as [`letters`] gives them.
    letters: u64,
}

/// Pieces of the variants in `close` such that a word within a variant's typos holds one of
/// them intact, each found in the text once for all the variants.
///
/// With `max` typos at most, a close word holds one of `max + 1` pieces of its variant that do
/// not overlap. A variant takes the pieces of a longer one when enough of them fit in it apart,
/// and a piece holding another is left out: the other's hits find its words too.
fn pieces(close: &[Close]) -> Vec<String> {
    let mut longest_first: Vec<&Close> = close.iter().collect();
    longest_first.sort_by_key(|c| std::cmp::Reverse(c.chars.len()));
    let mut pieces: Vec<String> = Vec::new();
    for c in longest_first {
        let variant: String = c.chars.iter().collect();
        if apart(&pieces, &variant) > c.max {
            continue;
        }
        for piece in split(&c.chars, c.max + 1) {
            if !pieces.contains(&piece) {
                pieces.push(piece);
            }
        }
    }
    let holds_another = |p: &String| pieces.iter().any(|q| q != p && p.contains(q.as_str()));
    pieces
        .iter()
        .filter(|p| !holds_another(p))
        .cloned()
        .collect()
}

/// About how often `c` occurs in the owner's text, Portuguese, English and code alike.
fn frequency(c: char) -> f64 {
    const LETTERS: [f64; 26] = [
        11.0, 1.1, 4.0, 4.5, 12.0, 1.2, 1.5, 2.5, 6.5, 0.3, 0.6, 3.5, 4.0, 6.0, 9.0, 2.8, 0.8, 6.5,
        7.0, 6.0, 4.0, 1.2, 0.8, 0.4, 1.0, 0.4,
    ];
    match c {
        'a'..='z' => LETTERS[c as usize - 'a' as usize] / 100.0,
        '0'..='9' => 0.005,
        _ => 0.001,
    }
}

/// `chars` cut into `parts` pieces of 2 chars or more, the cuts where the pieces are rarest: a
/// common piece, such as `os`, is found all over the text, each time a word to look at.
fn split(chars: &[char], parts: usize) -> Vec<String> {
    const MIN: usize = 2;
    let len = chars.len();
    let rarity = |a: usize, b: usize| chars[a..b].iter().map(|&c| frequency(c)).product::<f64>();
    // By start and pieces left: the least total frequency of the rest and the first piece's end
    let mut best = vec![vec![None::<(f64, usize)>; parts + 1]; len + 1];
    best[len][0] = Some((0.0, len));
    for left in 1..=parts {
        for start in (0..len).rev() {
            let ends = start + MIN..=len - (left - 1) * MIN;
            best[start][left] = ends
                .filter_map(|end| {
                    best[end][left - 1].map(|(rest, _)| (rest + rarity(start, end), end))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
        }
    }
    let mut pieces = Vec::with_capacity(parts);
    let mut start = 0;
    for left in (1..=parts).rev() {
        // Words of 5 chars or more cut into 3 pieces at most always fit
        let Some((_, end)) = best[start][left] else {
            break;
        };
        pieces.push(chars[start..end].iter().collect());
        start = end;
    }
    pieces
}

/// How many occurrences of `pieces` fit in `variant` without overlapping.
fn apart(pieces: &[String], variant: &str) -> usize {
    let mut spans: Vec<(usize, usize)> = pieces
        .iter()
        .flat_map(|p| {
            variant
                .match_indices(p.as_str())
                .map(|(i, m)| (i + m.len(), i))
        })
        .collect();
    // The earliest end first leaves the most room for the rest
    spans.sort_unstable();
    let mut free = 0;
    let mut count = 0;
    for (end, start) in spans {
        if start >= free {
            count += 1;
            free = end;
        }
    }
    count
}

impl Close {
    fn new(variant: &str) -> Close {
        let chars: Vec<char> = variant.chars().collect();
        let max = typos(chars.len());
        let letters = letters(variant);
        Close {
            chars,
            max,
            letters,
        }
    }

    /// Whether `candidate` is at most `max` edits from the variant; `rows` is scratch space.
    fn accepts(&self, candidate: &str, rows: &mut (Vec<usize>, Vec<usize>)) -> bool {
        let (m, max) = (self.chars.len(), self.max);
        // A char takes one to four bytes
        if candidate.len() + max < m || candidate.len() > 4 * (m + max) {
            return false;
        }
        // Each letter only one of the two holds takes a typo of its own
        let theirs = letters(candidate);
        let only = |a: u64, b: u64| (a & !b).count_ones() as usize;
        if only(self.letters, theirs) > max || only(theirs, self.letters) > max {
            return false;
        }
        if candidate.chars().count().abs_diff(m) > max {
            return false;
        }
        if max == 1 {
            return self.one_edit(candidate);
        }
        // Cells further than `max` off the diagonal cannot lead to a distance within `max`
        let far = max + 1;
        let (prev, cur) = rows;
        prev.clear();
        prev.extend(0..=m);
        for (i, c) in candidate.chars().enumerate() {
            let row = i + 1;
            cur.clear();
            cur.resize(m + 1, far);
            if row <= max {
                cur[0] = row;
            }
            let lo = row.saturating_sub(max).max(1);
            let hi = (row + max).min(m);
            let mut low = cur[0];
            for j in lo..=hi {
                let cost = usize::from(c != self.chars[j - 1]);
                let value = (prev[j - 1] + cost).min(prev[j] + 1).min(cur[j - 1] + 1);
                cur[j] = value.min(far);
                low = low.min(cur[j]);
            }
            if low > max {
                return false;
            }
            std::mem::swap(prev, cur);
        }
        prev[m] <= max
    }

    /// Whether `candidate`, whose length is off by one char at most, is at most one edit from
    /// the variant: past their common prefix, the rests are equal once a char is dropped from
    /// the longer, or from both when as long.
    fn one_edit(&self, candidate: &str) -> bool {
        let common = candidate
            .chars()
            .zip(&self.chars)
            .take_while(|(a, b)| a == *b)
            .count();
        let mut theirs = candidate.chars().skip(common);
        let mut ours = self.chars[common..].iter().copied();
        if theirs.clone().eq(ours.clone()) {
            return true;
        }
        let (len, m) = (candidate.chars().count(), self.chars.len());
        if len >= m {
            theirs.next();
        }
        if len <= m {
            ours.next();
        }
        theirs.eq(ours)
    }
}

/// The chars of `text` as a set of 64 buckets, one per char: a char one text holds and the
/// other lacks leaves at most one bucket set in only one of the two.
fn letters(text: &str) -> u64 {
    // A char's first byte stands for it; the bytes that continue a char are left out
    text.bytes()
        .filter(|b| !(0x80..0xc0).contains(b))
        .fold(0, |set, b| set | 1 << (b & 63))
}

/// The run of alphanumerics around byte `pos` of `text`; empty when `pos` is not in one.
fn word_around(text: &str, pos: usize) -> (usize, usize) {
    // Most text is ASCII: walk bytes, and chars only where a byte is not ASCII
    let bytes = text.as_bytes();
    let ascii_word = |b: u8| b.is_ascii_alphanumeric();
    let mut start = pos;
    while start > 0 && ascii_word(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = pos;
    while end < bytes.len() && ascii_word(bytes[end]) {
        end += 1;
    }
    let before_ok = start == 0 || bytes[start - 1].is_ascii();
    let after_ok = end == bytes.len() || bytes[end].is_ascii();
    if before_ok && after_ok {
        return (start, end);
    }
    let start = text[..pos]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| c.is_alphanumeric())
        .last()
        .map_or(pos, |(i, _)| i);
    let end = text[pos..]
        .find(|c: char| !c.is_alphanumeric())
        .map_or(text.len(), |i| pos + i);
    (start, end)
}

/// Like [`find`], but accepts a small edit distance against whole words of the text: 1 for
/// words of 5+ chars and 2 for 8+.
///
/// Variants too short to take a typo are left out: a whole word equal to one is a match
/// [`find`] finds, so a close search only adds to it where it found nothing.
pub fn find_close(text: &str, word: &Word, from: usize) -> Option<(usize, usize)> {
    let mut rows = (Vec::new(), Vec::new());
    let mut best: Option<(usize, usize)> = None;
    // Words turned down, by a hash: a common word next to a piece takes the edit distance once
    let mut turned_down: [&str; 64] = [""; 64];
    let rest = text.get(from..)?;
    for piece in &word.pieces {
        // Hits before here fall in a word already looked at
        let mut next = from;
        for rel in piece.find_iter(rest.as_bytes()) {
            let pos = from + rel;
            if pos < next {
                continue;
            }
            let (start, end) = word_around(text, pos);
            if best.is_some_and(|(s, _)| start > s) {
                break;
            }
            next = end;
            let candidate = &text[start..end];
            let slot = &mut turned_down[slot(candidate)];
            if start < from || candidate.is_empty() || *slot == candidate {
                continue;
            }
            if word.close.iter().any(|c| c.accepts(candidate, &mut rows)) {
                keep(&mut best, (start, end));
                break;
            }
            *slot = candidate;
        }
    }
    best
}

/// A slot among 64 for the non-empty `word`, from its length and its first and last bytes.
fn slot(word: &str) -> usize {
    let bytes = word.as_bytes();
    let (first, last) = (bytes.first().copied(), bytes.last().copied());
    let mix =
        bytes.len() * 31 + usize::from(first.unwrap_or(0)) * 7 + usize::from(last.unwrap_or(0));
    mix % 64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Word {
        Query::parse(s).words()[0].clone()
    }

    #[test]
    fn fold_strips_accents_and_case() {
        assert_eq!(fold("Débito TÉCNICO ação"), "debito tecnico acao");
    }

    #[test]
    fn fold_keeps_one_char_per_char() {
        let s = "İẞçÕ";
        assert_eq!(fold(s).chars().count(), s.chars().count());
    }

    #[test]
    fn a_word_matches_at_word_starts_only() {
        assert_eq!(find("versao", &w("sao"), 0), None);
        assert_eq!(find("sao paulo", &w("sao"), 0), Some((0, 3)));
        assert_eq!(find("rapido api", &w("api"), 0).map(|m| m.0), Some(7));
    }

    #[test]
    fn hyphen_and_underscore_join() {
        assert_eq!(
            find("o go-vehicle publica", &w("govehicle"), 0),
            Some((2, 12))
        );
        assert!(find("go_vehicle", &w("govehicle"), 0).is_some());
        assert!(find("go-vehicle", &w("vehicle"), 0).is_some());
        assert_eq!(find("go vehicle", &w("govehicle"), 0), None);
        assert_eq!(find("a gente", &w("agente"), 0), None);
    }

    #[test]
    fn plurals_match_the_singular() {
        assert!(find("evento", &w("eventos"), 0).is_some());
        assert!(find("atraso", &w("atrasos"), 0).is_some());
        assert!(find("notificacao", &w("notificacoes"), 0).is_some());
        assert_eq!(find("command", &w("commits"), 0), None);
    }

    /// Levenshtein distance between two char slices, giving up above `max`.
    fn within(a: &[char], b: &[char], max: usize) -> bool {
        if a.len().abs_diff(b.len()) > max {
            return false;
        }
        let mut prev: Vec<usize> = (0..=b.len()).collect();
        for (i, ca) in a.iter().enumerate() {
            let mut cur = vec![i + 1];
            for (j, cb) in b.iter().enumerate() {
                let cost = usize::from(ca != cb);
                cur.push((prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1));
            }
            prev = cur;
        }
        prev[b.len()] <= max
    }

    /// The plain scan [`find_close`] must agree with: the first whole word of the text within
    /// one edit of a variant of 5+ chars, or two of a variant of 8+.
    fn find_close_naive(text: &str, word: &Word, from: usize) -> Option<(usize, usize)> {
        let variants: Vec<Vec<char>> = word.variants.iter().map(|v| v.chars().collect()).collect();
        let mut start: Option<usize> = None;
        let check = |s: usize, e: usize| -> bool {
            let candidate: Vec<char> = text[s..e].chars().collect();
            variants.iter().any(|v| {
                let max = match v.len() {
                    0..=4 => return false,
                    5..=7 => 1,
                    _ => 2,
                };
                within(v, &candidate, max)
            })
        };
        for (i, c) in text.char_indices() {
            if c.is_alphanumeric() {
                start.get_or_insert(i);
            } else if let Some(s) = start.take() {
                if s >= from && check(s, i) {
                    return Some((s, i));
                }
            }
        }
        match start {
            Some(s) if s >= from && check(s, text.len()) => Some((s, text.len())),
            _ => None,
        }
    }

    proptest::proptest! {
        #[test]
        fn find_close_agrees_with_a_plain_scan(
            text in "[a-eos .é-]{0,40}",
            word in "[a-eo]{1,8}(s|es|oes)?",
            from in 0usize..10,
        ) {
            let word = w(&word);
            let from = (0..=from.min(text.len())).rev().find(|&i| text.is_char_boundary(i));
            let from = from.unwrap_or(0);
            proptest::prop_assert_eq!(
                find_close(&text, &word, from),
                find_close_naive(&text, &word, from)
            );
        }
    }

    proptest::proptest! {
        #[test]
        fn find_in_agrees_with_find(
            text in "[a-eos _é-]{0,40}",
            word in "[a-eo]{1,8}(s|es|oes)?",
            from in 0usize..10,
        ) {
            let word = w(&word);
            let from = (0..=from.min(text.len())).rev().find(|&i| text.is_char_boundary(i));
            let from = from.unwrap_or(0);
            proptest::prop_assert_eq!(
                find_in(&text, &Joiners::new(&text), &word, from),
                find(&text, &word, from)
            );
        }
    }

    #[test]
    fn a_close_search_scans_20_mb_quickly() {
        let block =
            "esse que esta o evento escrever escola essa esquema estado em e-mail ".repeat(150);
        let text = block.repeat(2000);
        let limit = if cfg!(debug_assertions) { 2000 } else { 16 };
        for word in ["zebra", "kubernetes", "esquemaxyz"] {
            let word = w(word);
            let started = std::time::Instant::now();
            assert_eq!(find_close(&text, &word, 0), None);
            let ms = started.elapsed().as_millis();
            assert!(ms < limit, "{ms} ms");
        }
    }

    #[test]
    fn close_matches_need_long_words() {
        assert!(find_close("vehicle", &w("vechicle"), 0).is_some());
        assert_eq!(find_close("essa", &w("esse"), 0), None);
        assert!(find_close("workaround", &w("workaroud"), 0).is_some());
    }

    #[test]
    fn find_starts_at_from() {
        assert_eq!(find("api e api", &w("api"), 1), Some((6, 9)));
        assert_eq!(find("api e api", &w("api"), 7), None);
    }

    #[test]
    fn the_longest_variant_wins_a_tie() {
        // `eventos` also matches as `evento`; at the same start the longer one is kept
        assert_eq!(find("eventos", &w("eventos"), 0), Some((0, 7)));
        assert_eq!(find("evento", &w("eventos"), 0), Some((0, 6)));
    }

    #[test]
    fn es_and_oes_strip_on_their_own() {
        assert!(find("papel", &w("papeles"), 0).is_some());
        assert!(find("flor", &w("flores"), 0).is_some());
        assert!(find("limao", &w("limoes"), 0).is_some());
        assert!(find("limo", &w("limoes"), 0).is_some());
    }

    #[test]
    fn short_stems_are_not_variants() {
        assert_eq!(find("eca", &w("es"), 0), None);
        assert_eq!(find("o gato", &w("os"), 0), None);
    }

    #[test]
    fn offsets_are_bytes_of_multibyte_text() {
        let text = fold("ação é nova — versão ação");
        let (s, e) = find(&text, &w("nova"), 0).unwrap();
        assert_eq!(&text[s..e], "nova");
        let (s, e) = find(&text, &w("acao"), 5).unwrap();
        assert_eq!(&text[s..e], "acao");
        assert!(s > 20);
    }

    #[test]
    fn a_common_letter_word_scans_20_mb_quickly() {
        let block =
            "esse que esta o evento escrever escola essa esquema estado em e-mail ".repeat(150);
        let text = block.repeat(2000);
        assert!(text.len() > 20_000_000);
        let limit = if cfg!(debug_assertions) { 2000 } else { 16 };
        for word in ["esperar", "esperares", "eventoz"] {
            let word = w(word);
            let started = std::time::Instant::now();
            assert_eq!(find(&text, &word, 0), None);
            let ms = started.elapsed().as_millis();
            assert!(ms < limit, "{ms} ms");
        }
    }

    #[test]
    fn a_match_may_cross_several_joiners() {
        assert_eq!(find("x co-op_erate y", &w("cooperate"), 0), Some((2, 13)));
        assert_eq!(find("x co-op_erate y", &w("cooperate"), 3), None);
        assert_eq!(find("-api", &w("api"), 0), Some((1, 4)));
    }
}
