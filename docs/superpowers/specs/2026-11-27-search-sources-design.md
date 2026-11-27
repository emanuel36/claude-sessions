# Session search by source: title, your prompts, Claude's replies

Decisions of 2026-11-27, taken from a prototype the owner picked from (variant C of three, run
on real data; branches `prop/search-view-a/b/c`, throwaway). The measurements behind each
decision were run over all 1 883 sessions and 1 642 transcripts of the owner's machine. This
design extends [the session search](2026-11-12-session-search-design.md) and lifts its
"no search in Claude's replies" anti-goal.

## Why

The owner could not find a session about a go-vehicle debt that put safety events seconds off.
They typed `debito atraso eventos` and `govertical` and got nothing, or the wrong session:

- They never wrote "atraso" in that session; Claude did ("atrasado"), and replies are not
  searched.
- Every word is required, and the search matches inside words: `sao` finds "versão", `api`
  finds "rápido".
- Accents split results: `debito tecnico` and `débito técnico` find different sessions.
- `govehicle` does not find `go-vehicle`.
- A result does not say why it showed, so a weak match looks like a strong one.

## Goals

- **Three sources:** the session's title, the prompts the owner typed, and the text of Claude's
  replies. The screen makes it plain which source matched.
- **Tabs:** a row above the results, `All N · Title N · You N · Claude N`, with `Tab ⇥` at its
  right. Tab moves to the next tab, Shift+Tab to the previous; typing goes back to All. The
  current tab is bold on a grey ground; a tab with no session is faint and Tab skips it.
- **What each tab holds:** a session is in a source's tab when **every** typed word occurs in that
  source alone. All holds every session whose sources together hold every word.
- **Rows:** one line a session: a mark, the title with the matched words bold in yellow, the
  folder's name in a dim column (struck through when the folder is gone), and the age against
  the right edge. In All the mark `●` takes the colour of the best source holding every word
  (title, then you, then Claude), and a hollow grey `○` says no single source holds them all; in
  a source's tab it takes that source's colour.
- **Detail box:** under the list, after a blank line, a rounded box for the selected session,
  titled with the source it shows (`Your prompts`, `Claude's replies` or `Title`). It holds 3
  lines of context wrapped at words, 4 when the list has 24 lines or more (the landing page),
  the matched words bold in yellow. The source is the tab's; in All the prompts or Claude's
  replies when they hold every word, else the best source, or for a hollow mark the source with
  most words. A session the title alone matched shows its title, then how its prompts open.
- **Excerpt:** the context is the original text around the first match, cut with `…` at whole
  words. The words fill the room on both sides of the match, a third of it kept for the words
  before; a cut end shows no lone mark such as a list's `-`.
- **Order:** in each tab, newest first, as today.
- **Size:** the results fill the room the list leaves over the detail box, one line a session;
  they scroll as today, the last line on show marked `▼` when more lie below. A list too short
  for the box above a few sessions shows no box.
- **Typing stays instant:** under 16 ms a key on the owner's history, replies included (measured
  p99 2.4 ms with the safeguards below).

## Matching

Applied the same to the query and to every source:

- **Case and accents:** lowercase, and diacritics removed (NFD, combining marks dropped).
  Measured: `opcao` goes from 0 to 358 sessions, `implementacao` from 1 to 261.
- **Word starts:** a query word matches at the start of a word in the text, not inside one. This
  removes the false matches folding brings (`sao` in "versão", `api` in "rápido", `mitac` in
  "limitação").
- **Hyphen and underscore:** a compound with `-` or `_` in the text also matches its parts
  joined: `go-vehicle` and `go_vehicle` match `govehicle`, `go-veh` and `go vehicle`. `-` and `_`
  typed in the query are dropped. Dots and spaces are never joined (measured noise: `todo`
  matching "to do", `a gente` matching "agente"). Measured effect: 14 of the 300 most frequent
  queries change, by at most 21 sessions; `govehicle` goes from 36 to 105 sessions.
- **Plural:** a query word also matches its singular: final `s`, `es`, and `ões` → `ão`
  (`eventos` matches "evento", `atrasos` matches "atraso"). No other suffix is cut: a general
  stemmer and cutting the last letters measured too noisy (`commit` matching "command").
- **Typos, as a last resort:** only when no session matches at all, the search tries again
  accepting one changed letter in words of 5 letters or more and two in words of 8 or more, and a
  grey line over the tabs says `No exact match · close matches`. Never mixed with exact results
  (measured noise when always on: `nessa` matching "essa" and "nossa", +448 sessions).
- **Dictation:** no rule reaches "GoVertical" or "GovErrible" for go-vehicle (3 to 4 letters
  off). Out of scope.

## Claude's replies

- **What is read:** the `text` parts of assistant messages in each session's transcript; not
  tool calls, tool results, thinking, or meta messages. 17.7 MB today, against 1.1 MB of titles and
  prompts.
- **Index:** kept in the state folder, folded as above, one entry per session with the transcript
  byte offset read so far. Transcripts only grow: a refresh stats them (3 to 5 ms for all) and
  reads the new bytes only (about 50 ms for a day's growth). A transcript that shrank or was
  replaced is read again from the start.
- **Building it:** the first build reads every transcript (measured 0.4 s with the page cache
  warm, 3 s cold, on 12 threads). It runs off the UI thread; until it ends, the Claude tab shows
  `indexing…` and the other sources work as usual.
- **Cost per key:** match with a substring finder over the folded text and count occurrences only
  for the rows on show. Counting every hit was the measured bottleneck (p99 50 ms).

## Non-goals

- No relevance ranking beyond the tabs and recency.
- No search in tool output or thinking.
- No aliases for dictated names.
- No change to text typed inside an open folder tree: it still searches the disk.

## Kept from the session search

Sessions open in a window are left out; a deleted folder's name is struck through and Enter
recreates it; Enter resumes.

Changed: while a query is typed, the list holds only the sessions found. Folder rows, the open
trees and the recent entry are not listed; a typed path (`/…`, `~…`) that names a folder keeps
its row above the results. With nothing typed, and for text typed inside an open folder tree,
the list is as before.

## Left to the builder

- The index's file format, and whether it lives in one file or one per session.
- How the panel and the landing page share the index and its refresh.
- Colours of the three sources and of the highlight, within the existing palette, so that the
  highlight never reads as the Claude source.
- Truncation of titles, folder names and excerpts at 77 and 48 columns.
