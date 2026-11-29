//! Finding sessions of any folder by their title, the prompts typed in them and Claude's
//! replies.

use std::rc::Rc;

use crate::ui::fold::{find, find_close, find_in, fold, Joiners, Query, Word};
use crate::ui::line::cells;

/// Where a session's words were found, in the order a match is preferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    Title,
    /// The prompts the owner typed.
    You,
    /// The text of Claude's replies.
    Claude,
}

impl Source {
    /// Every source, in the order a match is preferred.
    pub const ALL: [Source; 3] = [Source::Title, Source::You, Source::Claude];

    /// The source's position in [`Source::ALL`] and in [`Hit::sources`].
    pub fn index(self) -> usize {
        self as usize
    }
}

/// A session the search looks in, from any folder.
#[derive(Debug, Clone, PartialEq)]
pub struct Searchable {
    pub id: String,
    pub title: String,
    /// The folder's path, no trailing slash.
    pub path: String,
    /// The folder's last path component.
    pub name: String,
    pub last: f64,
    /// Whether the folder no longer exists.
    pub gone: bool,
    /// The title as searched, folded.
    title_folded: String,
    /// The prompts as searched, joined by `\n`, and folded alike.
    prompts: String,
    prompts_folded: String,
    /// Claude's replies and their folded copy; `None` while not indexed.
    replies: Option<Rc<str>>,
    replies_folded: Option<Rc<str>>,
    /// The joiners of each folded source, by [`Source::index`].
    joiners: [Joiners; 3],
}

impl Searchable {
    /// Builds a searchable session.
    ///
    /// # Arguments
    ///
    /// * `own_title` - whether `title` came from the transcript rather than the first prompt;
    ///   otherwise the first prompt is searched as the title and left out of the prompts.
    /// * `prompts` - every prompt typed in the session.
    /// * `replies` - the text of Claude's replies; `None` while not indexed.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: String,
        title: String,
        path: String,
        last: f64,
        gone: bool,
        own_title: bool,
        prompts: &[String],
        replies: Option<Rc<str>>,
    ) -> Self {
        // A first prompt title is the raw prompt, placeholders included; `prompts` has none
        let (title_folded, typed) = if own_title {
            (fold(&title), prompts)
        } else {
            let first = prompts.first().map_or_else(String::new, |p| fold(p));
            (first, prompts.get(1..).unwrap_or_default())
        };
        let prompts = typed.join("\n");
        let prompts_folded = fold(&prompts);
        let replies_folded: Option<Rc<str>> = replies.as_deref().map(|r| Rc::from(fold(r)));
        let joiners = [
            Joiners::new(&title_folded),
            Joiners::new(&prompts_folded),
            replies_folded
                .as_deref()
                .map(Joiners::new)
                .unwrap_or_default(),
        ];
        Self {
            id,
            title,
            name: name(&path),
            path,
            last,
            gone,
            title_folded,
            prompts_folded,
            prompts,
            replies,
            replies_folded,
            joiners,
        }
    }

    /// Gives the session Claude's replies already folded, all shared with other copies, so a
    /// reload does not fold megabytes again.
    ///
    /// # Arguments
    ///
    /// * `raw` - the text of Claude's replies.
    /// * `folded` - `raw` folded, as [`fold`] does.
    /// * `joiners` - the joiners of `folded`.
    pub fn with_replies(mut self, raw: Rc<str>, folded: Rc<str>, joiners: Joiners) -> Self {
        self.replies = Some(raw);
        self.replies_folded = Some(folded);
        self.joiners[Source::Claude.index()] = joiners;
        self
    }

    /// The folded text of `source`; empty when there is none.
    fn folded(&self, source: Source) -> &str {
        match source {
            Source::Title => &self.title_folded,
            Source::You => &self.prompts_folded,
            Source::Claude => self.replies_folded.as_deref().unwrap_or_default(),
        }
    }

    /// The original text of `source`, for excerpts; `None` for the title, not excerpted.
    fn original(&self, source: Source) -> Option<&str> {
        match source {
            Source::Title => None,
            Source::You => Some(&self.prompts),
            Source::Claude => self.replies.as_deref(),
        }
    }
}

/// A session found: its index in the searched slice and the sources that hold every word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub index: usize,
    /// By [`Source::index`], whether that source alone holds every word.
    pub sources: [bool; 3],
    /// The first source holding every word; `None` when the words are spread over sources.
    pub best: Option<Source>,
}

/// The sessions found, and whether they are close matches only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// Newest first.
    pub hits: Vec<Hit>,
    /// Whether nothing matched exactly, so the hits are close matches.
    pub close: bool,
}

/// About `width` columns of a source's text around a match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Excerpt {
    /// The original text, whitespace collapsed, cut with `…`.
    pub text: String,
    /// Byte ranges in `text` of the matched words, in order.
    pub marks: Vec<(usize, usize)>,
}

/// A folder's name: its last path component, or the whole path when it has none.
fn name(path: &str) -> String {
    match path.rsplit('/').next() {
        Some(last) if !last.is_empty() => last.to_owned(),
        _ => path.to_owned(),
    }
}

/// How a word may match.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Match {
    Exact,
    /// Exactly, else closely.
    Close,
    /// Closely only, for a word known to match exactly nowhere.
    OnlyClose,
}

/// The next match of `word` in `text` at or after `from`, as `how` allows.
fn locate(text: &str, word: &Word, from: usize, how: Match) -> Option<(usize, usize)> {
    match how {
        Match::Exact => find(text, word, from),
        Match::Close => find(text, word, from).or_else(|| find_close(text, word, from)),
        Match::OnlyClose => find_close(text, word, from),
    }
}

/// The hit `session` makes if its sources together hold every word, closely too when `close`.
///
/// `exact` holds, by word and then by [`Source::index`], whether the word matches exactly in
/// that source, `None` until looked for: what the exact pass learnt, the close pass reuses.
fn hit(
    index: usize,
    session: &Searchable,
    words: &[Word],
    close: bool,
    exact: &mut [[Option<bool>; 3]],
) -> Option<Hit> {
    let mut has = |source: Source, at: usize| {
        let (text, word) = (session.folded(source), &words[at]);
        let joiners = &session.joiners[source.index()];
        let known = &mut exact[at][source.index()];
        let exactly = *known.get_or_insert_with(|| find_in(text, joiners, word, 0).is_some());
        exactly || (close && find_close(text, word, 0).is_some())
    };
    let mut sources = [true; 3];
    for at in 0..words.len() {
        let before = sources;
        for source in Source::ALL {
            if before[source.index()] {
                sources[source.index()] = has(source, at);
            }
        }
        // A source that already missed a word may still hold this one for the union
        let held = sources.contains(&true)
            || Source::ALL
                .iter()
                .any(|&s| !before[s.index()] && has(s, at));
        if !held {
            return None;
        }
    }
    let best = Source::ALL.into_iter().find(|s| sources[s.index()]);
    Some(Hit {
        index,
        sources,
        best,
    })
}

/// Every session whose sources together hold every word of `query`, newest first.
///
/// Case, accents, `-` and `_` and plurals are ignored, and words match at word starts. When
/// nothing matches, the search runs again accepting a typo or two in long words, and the result
/// says so. Empty when `query` is blank.
pub fn hits(sessions: &[Searchable], query: &str) -> Found {
    let query = Query::parse(query);
    if query.is_blank() {
        return Found::default();
    }
    let words = query.words();
    let mut exact = vec![[None; 3]; sessions.len() * words.len()];
    let mut hits = Vec::new();
    let mut pass = |close: bool, hits: &mut Vec<Hit>| {
        let known = exact.chunks_mut(words.len());
        for ((index, s), known) in sessions.iter().enumerate().zip(known) {
            if let Some(hit) = hit(index, s, words, close, known) {
                hits.push(hit);
            }
        }
    };
    pass(false, &mut hits);
    // Short words take no typo, so they could not match closely where they missed exactly
    let close = hits.is_empty() && words.iter().any(Word::takes_typos);
    if close {
        pass(true, &mut hits);
    }
    hits.sort_by(|a, b| sessions[b.index].last.total_cmp(&sessions[a.index].last));
    Found { hits, close }
}

/// How many sessions `found` holds in a source's tab, or in All when `source` is `None`.
pub fn count(found: &Found, source: Option<Source>) -> usize {
    match source {
        None => found.hits.len(),
        Some(s) => found.hits.iter().filter(|h| h.sources[s.index()]).count(),
    }
}

/// The original text of `source` around its first match of a word of `query`, in about `width`
/// columns, the words matched in it marked.
///
/// When `close`, as when [`Found::close`] says the hits are close matches, a word with no exact
/// match there is looked for as a close match; else only exact matches count. `None` for the
/// title, which shows whole, and for a source no word matches.
pub fn excerpt(
    session: &Searchable,
    source: Source,
    query: &str,
    width: usize,
    close: bool,
) -> Option<Excerpt> {
    let original = session.original(source)?;
    let folded = session.folded(source);
    let query = Query::parse(query);
    // Each word with its first match, exact if any
    let firsts: Vec<(&Word, bool, (usize, usize))> = query
        .words()
        .iter()
        .filter_map(|w| {
            let closely = || close.then(|| find_close(folded, w, 0)).flatten();
            find(folded, w, 0)
                .map(|m| (w, false, m))
                .or_else(|| closely().map(|m| (w, true, m)))
        })
        .collect();
    let anchor = firsts.iter().map(|&(_, _, (start, _))| start).min()?;
    let window = Window::around(original, folded, anchor, width);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let text = &folded[..window.end];
    for &(word, close, _) in &firsts {
        let mut from = window.start;
        let how = if close {
            Match::OnlyClose
        } else {
            Match::Exact
        };
        while let Some((start, end)) = locate(text, word, from, how) {
            ranges.push((start, end));
            from = end;
        }
    }
    ranges.sort_unstable();
    Some(window.excerpt(&ranges))
}

/// The first `width` columns or so of the owner's prompts in `session`, whitespace collapsed,
/// cut at a word with `…`; `None` when there is none.
pub fn opening(session: &Searchable, width: usize) -> Option<String> {
    let text = session
        .prompts
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        return None;
    }
    if cells_of(&text) <= width {
        return Some(text);
    }
    let mut out = String::new();
    for word in text.split(' ') {
        if cells_of(&out) + 1 + cells_of(word) + 1 > width {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out.push('…');
    Some(out)
}

/// The columns `text` takes.
fn cells_of(text: &str) -> usize {
    text.chars().map(cells).sum()
}

/// The char ranges of the words of `query` in the title of `session` as it shows, its
/// whitespace collapsed to single spaces, closely too when `close`; none when the title shown
/// is not the one searched.
pub fn title_marks(session: &Searchable, query: &str, close: bool) -> Vec<(usize, usize)> {
    let folded = session.title_folded.as_str();
    if folded.chars().count() != session.title.chars().count() {
        return Vec::new();
    }
    // Each char's index in the title shown: a run of whitespace is one space, none at the ends
    let mut shown = Vec::with_capacity(session.title.len());
    let (mut n, mut blank) = (0, false);
    for c in session.title.chars() {
        if c.is_whitespace() {
            blank = n > 0;
        } else if blank {
            n += 1;
            blank = false;
        }
        shown.push(n);
        if !c.is_whitespace() {
            n += 1;
        }
    }
    let how = if close { Match::Close } else { Match::Exact };
    let query = Query::parse(query);
    let mut out = Vec::new();
    for word in query.words() {
        let mut from = 0;
        while let Some((start, end)) = locate(folded, word, from, how) {
            if end <= from {
                break;
            }
            let (first, past) = (
                folded[..start].chars().count(),
                folded[..end].chars().count(),
            );
            if past > first {
                out.push((shown[first], shown[past - 1] + 1));
            }
            from = end;
        }
    }
    out.sort_unstable();
    out
}

/// The source of `session` holding the most words of `query`, closely too when `close`: what a
/// session whose words are spread over sources is excerpted from. On a tie the prompts come
/// first, then Claude's replies: the title shows whole already, an excerpt adds to it.
pub fn richest(session: &Searchable, query: &str, close: bool) -> Source {
    let query = Query::parse(query);
    let how = if close { Match::Close } else { Match::Exact };
    let held = |source: Source| {
        let text = session.folded(source);
        let found = |w: &Word| locate(text, w, 0, how).is_some();
        query.words().iter().filter(|w| found(w)).count()
    };
    // `max_by_key` keeps the last of equals: the least wanted first
    [Source::Title, Source::Claude, Source::You]
        .into_iter()
        .max_by_key(|&s| held(s))
        .unwrap_or(Source::You)
}

/// A stretch of a source's text to excerpt.
struct Window {
    /// Folded byte offsets where the stretch starts and ends.
    start: usize,
    end: usize,
    /// The stretch's chars, by folded byte offset, from the original, whitespace collapsed.
    chars: Vec<(usize, char)>,
    /// Whether text was cut before and after the stretch.
    cut_before: bool,
    cut_after: bool,
}

impl Window {
    /// The stretch of about `width` columns around the folded byte `anchor`: a third of them
    /// before it, more when the text ends sooner after it.
    fn around(original: &str, folded: &str, anchor: usize, width: usize) -> Window {
        // Fold maps one char to one char, so the anchor's char index is the same in both
        let at = folded[..anchor].chars().count();
        let split = original
            .char_indices()
            .nth(at)
            .map_or(original.len(), |(i, _)| i);
        // Room for an ellipsis at either end
        let room = width.saturating_sub(2);
        let forward = folded[anchor..]
            .char_indices()
            .zip(original[split..].chars())
            .map(|((i, _), c)| (anchor + i, c));
        // Twice the room each way, so whole words can fill it whichever way the text runs
        let (after, far_next) = take(forward, room * 2);
        let backward = folded[..anchor]
            .char_indices()
            .rev()
            .zip(original[..split].chars().rev())
            .map(|((i, _), c)| (i, c));
        let (mut before, far_left) = take(backward, room * 2);
        before.reverse();
        let is_blank = |o: usize| folded[o..].chars().next().is_some_and(char::is_whitespace);
        let mut before = words_of(&before);
        // A word the reach halved is no word to show
        if far_left.is_some_and(|o| !is_blank(o)) && !before.is_empty() {
            before.remove(0);
        }
        let mut after = words_of(&after);
        if far_next.is_some_and(|o| !is_blank(o)) && after.len() > 1 {
            after.pop();
        }
        let (mut taken_before, mut taken_after) = (0, 0);
        let mut used = 0;
        let fits = |used: usize, word: &[(usize, char)]| used + columns(word) <= room;
        // After the anchor first, leaving a third of the room for the words before it
        let before_cells: usize = before.iter().map(|w| columns(w)).sum();
        let keep = (room / 3).min(before_cells);
        while taken_after < after.len() && used + columns(&after[taken_after]) + keep <= room {
            used += columns(&after[taken_after]);
            taken_after += 1;
        }
        while taken_before < before.len() && fits(used, &before[before.len() - 1 - taken_before]) {
            used += columns(&before[before.len() - 1 - taken_before]);
            taken_before += 1;
        }
        while taken_after < after.len() && fits(used, &after[taken_after]) {
            used += columns(&after[taken_after]);
            taken_after += 1;
        }
        let mut chars: Vec<(usize, char)> = before[before.len() - taken_before..].concat();
        chars.extend(after[..taken_after].concat());
        let mut next = after.get(taken_after).map(|w| w[0].0).or(far_next);
        // An anchor word longer than the room shows as much of it as fits
        if taken_after == 0 {
            if let Some(word) = after.first() {
                let (part, rest) = take(word.iter().copied(), room.saturating_sub(used));
                chars.extend(part);
                next = rest.or(next);
            }
        }
        // A cut end shows no lone mark, as a list's `-`, next to its ellipsis
        let lone = |w: &Vec<(usize, char)>| !w.iter().any(|&(_, c)| c.is_alphanumeric());
        let cut = taken_after < after.len() || far_next.is_some();
        while cut && taken_after > 1 && lone(&after[taken_after - 1]) {
            taken_after -= 1;
            let word = &after[taken_after];
            chars.truncate(chars.len() - word.len());
            next = Some(word[0].0);
        }
        let cut_before = taken_before < before.len() || far_left.is_some();
        // A cut end shows no space next to its ellipsis; the text's own end shows none at all
        while chars.first().is_some_and(|&(_, c)| c == ' ') {
            chars.remove(0);
        }
        while let Some(&(o, ' ')) = chars.last() {
            chars.pop();
            if next.is_some() {
                next = Some(o);
            }
        }
        Window {
            start: chars.first().map_or(anchor, |&(i, _)| i),
            end: next.unwrap_or(folded.len()),
            chars,
            cut_before,
            cut_after: next.is_some(),
        }
    }

    /// The excerpt of the stretch, the folded byte `ranges` marked where they fall in it.
    fn excerpt(&self, ranges: &[(usize, usize)]) -> Excerpt {
        let mut text = String::new();
        if self.cut_before {
            text.push('…');
        }
        // Where each char starts in `text`
        let mut at: Vec<usize> = Vec::with_capacity(self.chars.len());
        for &(_, c) in &self.chars {
            at.push(text.len());
            text.push(c);
        }
        let mut marks: Vec<(usize, usize)> = Vec::new();
        for &(start, end) in ranges {
            // The chars shown from the range's first to its last
            let first = self.chars.partition_point(|&(o, _)| o < start);
            let past = self.chars.partition_point(|&(o, _)| o < end);
            if first >= past {
                continue;
            }
            let last = past - 1;
            let (start, end) = (at[first], at[last] + self.chars[last].1.len_utf8());
            match marks.last_mut() {
                Some(mark) if start <= mark.1 => mark.1 = mark.1.max(end),
                _ => marks.push((start, end)),
            }
        }
        if self.cut_after {
            text.push('…');
        }
        Excerpt { text, marks }
    }
}

/// Splits a stretch into words, each with the space after it.
fn words_of(chars: &[(usize, char)]) -> Vec<Vec<(usize, char)>> {
    let mut out: Vec<Vec<(usize, char)>> = Vec::new();
    for &(o, c) in chars {
        match out.last_mut() {
            Some(word) if c == ' ' || word.last().is_some_and(|&(_, l)| l != ' ') => {
                word.push((o, c));
            }
            _ => out.push(vec![(o, c)]),
        }
    }
    out
}

/// How many columns `chars` take.
fn columns(chars: &[(usize, char)]) -> usize {
    chars.iter().map(|&(_, c)| cells(c)).sum()
}

/// Takes `(offset, char)` pairs while they fit in `room` columns, each run of whitespace and
/// control chars as one space.
///
/// Returns the pairs taken and the offset of the first pair left, `None` when none is left.
fn take(
    chars: impl Iterator<Item = (usize, char)>,
    room: usize,
) -> (Vec<(usize, char)>, Option<usize>) {
    let mut taken: Vec<(usize, char)> = Vec::new();
    let mut used = 0;
    for (offset, c) in chars {
        let c = if c.is_whitespace() || c.is_control() {
            ' '
        } else {
            c
        };
        if c == ' ' && taken.last().is_some_and(|&(_, last)| last == ' ') {
            continue;
        }
        if used + cells(c) > room {
            return (taken, Some(offset));
        }
        used += cells(c);
        taken.push((offset, c));
    }
    (taken, None)
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;
    use crate::ui::line::width_of;

    fn searchable(id: &str, title: &str, last: f64, prompts: &[&str]) -> Searchable {
        let prompts: Vec<String> = prompts.iter().map(|p| (*p).to_owned()).collect();
        let (id, title) = (id.to_owned(), title.to_owned());
        Searchable::new(id, title, "/p".into(), last, false, true, &prompts, None)
    }

    #[test]
    fn words_may_sit_in_different_prompts() {
        let s = [searchable(
            "a",
            "Banner",
            10.0,
            &["about LinkedIn", "em inglês"],
        )];
        let want = Hit {
            index: 0,
            sources: [false, true, false],
            best: Some(Source::You),
        };
        assert_eq!(hits(&s, "linkedin INGLÊS").hits, [want]);
    }

    #[test]
    fn every_word_must_occur() {
        let s = [searchable("a", "Banner", 10.0, &["about LinkedIn"])];
        assert!(hits(&s, "linkedin python").hits.is_empty());
    }

    fn untitled(id: &str, first_prompt: &str, prompts: &[&str]) -> Searchable {
        let prompts: Vec<String> = prompts.iter().map(|p| (*p).to_owned()).collect();
        let title = first_prompt.to_owned();
        Searchable::new(
            id.into(),
            title,
            "/p".into(),
            1.0,
            false,
            false,
            &prompts,
            None,
        )
    }

    #[test]
    fn a_first_prompt_title_is_the_title_only() {
        let s = [untitled("a", "linkedin", &["linkedin", "other"])];
        assert_eq!(hits(&s, "linkedin").hits[0].sources, [true, false, false]);
    }

    #[test]
    fn a_placeholder_first_prompt_is_not_a_title_match() {
        let s = [untitled("a", "[Pasted text #1 +20 lines]", &[])];
        assert!(hits(&s, "pasted").hits.is_empty());
    }

    #[test]
    fn a_first_prompt_title_ignores_placeholders() {
        let s = [untitled(
            "a",
            "[Image #1] LinkedIn banner",
            &["LinkedIn banner"],
        )];
        assert_eq!(hits(&s, "linkedin").hits[0].best, Some(Source::Title));
    }

    #[test]
    fn blank_text_finds_nothing() {
        let s = [searchable("a", "x", 1.0, &["y"])];
        assert_eq!(hits(&s, "   "), Found::default());
    }

    #[test]
    fn the_name_is_the_last_component_or_the_whole_path() {
        assert_eq!(name("/a/b"), "b");
        assert_eq!(name("/"), "/");
    }

    /// A session titled `title`, with `prompts` typed and Claude's `replies`.
    fn sourced(title: &str, prompts: &[&str], replies: Option<&str>) -> Searchable {
        let prompts: Vec<String> = prompts.iter().map(|p| (*p).to_owned()).collect();
        Searchable::new(
            "a".into(),
            title.into(),
            "/p".into(),
            1.0,
            false,
            true,
            &prompts,
            replies.map(Rc::from),
        )
    }

    #[test]
    fn a_session_matches_by_each_source() {
        let s = [sourced("tablet", &["tablet adb"], Some("adb tablet"))];
        let found = hits(&s, "tablet adb");
        assert!(!found.close);
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].sources, [false, true, true]);
        assert_eq!(found.hits[0].best, Some(Source::You));
    }

    #[test]
    fn words_spread_over_sources_show_with_no_best() {
        let s = [sourced("tablet", &[], Some("adb"))];
        let found = hits(&s, "tablet adb");
        assert_eq!(found.hits.len(), 1);
        assert_eq!(found.hits[0].best, None);
        assert_eq!(found.hits[0].sources, [false; 3]);
    }

    #[test]
    fn close_matches_only_when_nothing_matches() {
        let s = [sourced("x", &["the vehicle"], None)];
        let close = hits(&s, "vechicle");
        assert!(close.close);
        assert_eq!(close.hits.len(), 1);
        let exact = hits(&s, "vehicle");
        assert!(!exact.close);
        assert_eq!(exact.hits.len(), 1);
    }

    #[test]
    fn the_excerpt_shows_the_original_text_around_the_match() {
        let filler = "palavra ".repeat(20);
        let replies = format!("{filler}o horário sai atrasado em até 40 s {filler}");
        let s = sourced("x", &[], Some(&replies));
        let e = excerpt(&s, Source::Claude, "atrasado", 40, false).expect("an excerpt");
        assert_eq!(e.marks.len(), 1, "{e:?}");
        let (start, end) = e.marks[0];
        assert_eq!(&e.text[start..end], "atrasado");
        assert!(e.text.contains("horário"), "{e:?}");
        assert!(e.text.starts_with('…') && e.text.ends_with('…'), "{e:?}");
        assert!(width_of(&e.text) <= 40, "{e:?}");
    }

    #[test]
    fn the_excerpt_marks_accented_words_in_the_original() {
        let s = sourced("x", &["Débito técnico na ação"], None);
        let e = excerpt(&s, Source::You, "debito acao", 70, false).expect("an excerpt");
        let marked: Vec<&str> = e.marks.iter().map(|&(a, b)| &e.text[a..b]).collect();
        assert_eq!(marked, ["Débito", "ação"]);
        assert_eq!(e.text, "Débito técnico na ação");
    }

    #[test]
    fn the_excerpt_cuts_at_whole_words() {
        let words = [
            "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india",
            "juliett", "kilo", "lima", "mike", "november", "oscar", "papa", "quebec", "romeo",
        ];
        let s = sourced("x", &[], Some(&words.join(" ")));
        for width in 20..40 {
            let e = excerpt(&s, Source::Claude, "kilo", width, false).expect("an excerpt");
            assert!(width_of(&e.text) <= width, "{e:?}");
            assert!(e.text.starts_with('…') && e.text.ends_with('…'), "{e:?}");
            // No word halved at either cut, and no space left next to an ellipsis
            let inner = e.text.trim_matches('…');
            assert_eq!(inner, inner.trim(), "{e:?}");
            for word in inner.split(' ') {
                assert!(words.contains(&word), "{word:?} in {e:?}");
            }
            assert!(inner.contains("kilo"), "{e:?}");
        }
    }

    #[test]
    fn a_cut_excerpt_ends_on_a_word_not_a_lone_mark() {
        let filler = "and more words ".repeat(10);
        let s = sourced(
            "x",
            &[&format!("the vehicle - a list - of items - {filler}")],
            None,
        );
        for width in 15..40 {
            let e = excerpt(&s, Source::You, "vehicle", width, false).expect("an excerpt");
            let inner = e.text.trim_end_matches('…');
            assert!(!inner.ends_with('-'), "{e:?}");
        }
    }

    #[test]
    fn trailing_whitespace_at_the_end_of_the_text_shows_no_ellipsis() {
        let s = sourced("x", &["the vehicle list\n"], None);
        let e = excerpt(&s, Source::You, "vehicle", 70, false).expect("an excerpt");
        assert_eq!(e.text, "the vehicle list");
    }

    #[test]
    fn title_marks_are_the_char_ranges_of_the_words_found() {
        let s = sourced("Débito na ação, débito", &[], None);
        assert_eq!(
            title_marks(&s, "debito acao", false),
            [(0, 6), (10, 14), (16, 22)]
        );
        assert_eq!(title_marks(&s, "usb", false), []);
        // A close match is marked only for close hits
        assert_eq!(title_marks(&s, "debitu", false), []);
        assert_eq!(title_marks(&s, "debitu", true), [(0, 6), (16, 22)]);
    }

    #[test]
    fn title_marks_fall_on_the_title_as_shown_its_whitespace_collapsed() {
        let s = sourced("  fix  the\nadb bridge", &[], None);
        assert_eq!(title_marks(&s, "adb", false), [(8, 11)]);
    }

    #[test]
    fn no_excerpt_for_the_title_or_a_source_without_a_match() {
        let s = sourced("tablet", &["adb"], None);
        assert_eq!(excerpt(&s, Source::Title, "tablet", 70, false), None);
        assert_eq!(excerpt(&s, Source::You, "tablet", 70, false), None);
        assert_eq!(excerpt(&s, Source::Claude, "adb", 70, false), None);
    }

    #[test]
    fn the_richest_source_holds_the_most_words_the_prompts_on_a_tie() {
        let s = sourced("tablet", &["usb"], Some("adb usb"));
        assert_eq!(richest(&s, "tablet adb usb", false), Source::Claude);
        assert_eq!(richest(&s, "tablet usb", false), Source::You);
        let s = sourced("tablet", &[], Some("usb"));
        assert_eq!(richest(&s, "tablet usb", false), Source::Claude);
    }

    #[test]
    fn exact_hits_mark_and_pick_exact_matches_only() {
        // `nessa` matches exactly across sources; `nossa` is one letter off it
        let s = sourced("nessa", &["nossa casa"], Some("a casa nossa"));
        let found = hits(std::slice::from_ref(&s), "nessa casa");
        assert!(!found.close);
        assert_eq!(found.hits[0].best, None);
        let e = excerpt(&s, Source::You, "nessa casa", 70, false).expect("an excerpt");
        let marked: Vec<&str> = e.marks.iter().map(|&(a, b)| &e.text[a..b]).collect();
        assert_eq!(marked, ["casa"]);
        let e = excerpt(&s, Source::You, "nessa casa", 70, true).expect("an excerpt");
        let marked: Vec<&str> = e.marks.iter().map(|&(a, b)| &e.text[a..b]).collect();
        assert_eq!(marked, ["nossa", "casa"]);
        // Exactly, only the title holds `nessa`; closely, the replies' `nossa` ties it and wins
        let s = sourced("nessa", &["casa"], Some("nossa"));
        assert_eq!(richest(&s, "nessa casa", false), Source::You);
        assert_eq!(richest(&s, "nessa", false), Source::Title);
        assert_eq!(richest(&s, "nessa", true), Source::Claude);
    }

    #[test]
    fn counts_are_by_source_or_all() {
        let s = [
            sourced("tablet", &["tablet"], None),
            sourced("x", &[], Some("tablet")),
        ];
        let found = hits(&s, "tablet");
        assert_eq!(count(&found, None), 2);
        assert_eq!(count(&found, Some(Source::Title)), 1);
        assert_eq!(count(&found, Some(Source::You)), 1);
        assert_eq!(count(&found, Some(Source::Claude)), 1);
    }

    #[test]
    fn hits_are_newest_first() {
        let mut s = [
            sourced("old tablet", &[], None),
            sourced("x", &["tablet"], None),
            sourced("y", &[], Some("tablet")),
        ];
        (s[0].last, s[1].last, s[2].last) = (1.0, 3.0, 2.0);
        let order: Vec<usize> = hits(&s, "tablet").hits.iter().map(|h| h.index).collect();
        assert_eq!(order, [1, 2, 0]);
    }

    /// A deterministic pseudo-random number generator, so the test data is the same every run.
    struct Lcg(u64);

    impl Lcg {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            ((self.0 >> 33) % n as u64) as usize
        }
    }

    // Takes seconds unoptimised, where its budget only catches gross slowdowns; CI runs it
    // optimised, where the budget is one frame
    #[test]
    #[ignore = "slow unoptimised; run with cargo nextest run --cargo-profile fast \
                --run-ignored only --lib -E 'test(typing_stays_fast)'"]
    fn typing_stays_fast_on_a_big_history() {
        const VOCAB: &[&str] = &[
            "the",
            "session",
            "search",
            "tablet",
            "evento",
            "eventos",
            "atrasado",
            "horário",
            "ação",
            "débito",
            "técnico",
            "função",
            "config",
            "build",
            "release",
            "cargo",
            "panel",
            "landing",
            "picker",
            "query",
            "folder",
            "transcript",
            "reply",
            "prompt",
            "commit",
            "branch",
            "merge",
            "test",
            "fail",
            "pass",
            "go-vehicle",
            "safety",
            "segundos",
            "publica",
            "mensagem",
            "fila",
            "kafka",
            "consumer",
            "producer",
            "lag",
            "timeout",
            "retry",
            "erro",
            "logs",
            "deploy",
            "staging",
            "produção",
            "versão",
            "rápido",
            "lento",
            "memória",
            "cpu",
            "thread",
            "async",
            "tokio",
            "serde",
            "json",
            "parse",
            "struct",
            "enum",
            "trait",
            "impl",
            "fn",
            "let",
            "match",
            "option",
            "result",
            "não",
            "sim",
            "para",
            "com",
            "uma",
            "que",
            "isso",
            "aqui",
            "mais",
            "como",
            "onde",
        ];
        let mut rng = Lcg(7);
        let words = |rng: &mut Lcg, n: usize| -> String {
            let mut out = String::with_capacity(n * 8);
            for i in 0..n {
                if i > 0 {
                    out.push(if rng.below(12) == 0 { '\n' } else { ' ' });
                }
                out.push_str(VOCAB[rng.below(VOCAB.len())]);
            }
            out
        };
        let sessions: Vec<Searchable> = (0..1_900)
            .map(|i| {
                let title = words(&mut rng, 4);
                let prompts: Vec<String> = (0..4).map(|_| words(&mut rng, 30)).collect();
                // About 20 MB of replies over all the sessions, some much longer than others
                let n = if i % 50 == 0 { 15_000 } else { 1_350 };
                let replies = words(&mut rng, n);
                Searchable::new(
                    i.to_string(),
                    title,
                    "/p".into(),
                    f64::from(i),
                    false,
                    true,
                    &prompts,
                    Some(Rc::from(replies)),
                )
            })
            .collect();
        let size: usize = sessions
            .iter()
            .map(|s| s.replies.as_ref().map_or(0, |r| r.len()))
            .sum();
        assert!(size > 20_000_000, "{size}");
        let queries = [
            "atrasado eventos",
            "govehicle safety",
            "kubernetes",
            "débito técnico função",
            "vechicle",
            "commit branch merge",
            "consumer lag timeout",
            "zebra unicórnio",
            "tokio async",
            "produção versão",
            // Typos next to common words: the close pass runs where the common words are found
            "eventos atrazados",
            "para com eventos atrazdos",
            "configuracoa do servidor",
        ];
        assert!(hits(&sessions, "eventos atrazados").close);
        let mut slowest = std::time::Duration::ZERO;
        let mut worst = "";
        for query in queries {
            for (end, _) in query.char_indices().skip(1).chain([(query.len(), ' ')]) {
                let typed = &query[..end];
                // The best of three runs, so a busy machine does not fail the test
                let took = (0..3)
                    .map(|_| {
                        let start = std::time::Instant::now();
                        std::hint::black_box(hits(&sessions, typed));
                        start.elapsed()
                    })
                    .min()
                    .unwrap_or_default();
                if took > slowest {
                    (slowest, worst) = (took, typed);
                }
            }
        }
        let budget = if cfg!(debug_assertions) { 160 } else { 16 };
        assert!(
            slowest < std::time::Duration::from_millis(budget),
            "{worst:?} took {slowest:?}"
        );
    }
}
