# Search as you type

Decisions of 2026-12-05, taken from HTML mockups and test servers run with the owner's real
folders. It changes how the landing page and the Alt+n panel take keys;
[the folder list](2026-11-12-folder-tree-design.md),
[the session search](2026-11-12-session-search-design.md) and
[its source tabs](2026-11-27-search-sources-design.md) stay as they are.

## Why

The owner opens most sessions through the search. Today the search needs `/` first, an extra
key on every open. The folder list, used now and then, is easier to reach from the search when
folder names match too.

## Goals

- **Search as you type:** on the landing page and in the Alt+n panel, any printable character
  types into the search at once, with no `/`. The search results show as they do today. Clearing
  the text brings the folder list back.
- **Folder names match too:** while text is typed, the folders whose name matches it list above
  the session results, as folder rows that start a session like a folder does.
- **Entries keep working:** Recent sessions, New folder and Open another folder open under their
  row, as today, from ⌃r, ⌃n and ⌃o.

## Keys

| Keys | Does |
|---|---|
| any printable character | types into the search |
| ↑ / ↓ | moves in the list |
| → / ← | opens / closes a folder's sessions, as today |
| Enter on a folder | starts a session in it |
| Enter on a session | resumes it |
| Esc | clears the text; with nothing typed, closes the Alt+n panel |
| ⌃n / ⌃o / ⌃r | New folder / Open another folder / Recent sessions |
| ⌃q | ends `cst` from the landing page |
| Tab / Shift+Tab | while searching, the source tabs, as today |
| Backspace | deletes typed text; with nothing typed, does nothing |

`/`, `n`, `o`, `r` and `q` lose their single-key meaning: they type into the search. The
footer hints and the README key table change to match.

## Calls made for the owner

Settled while writing this design, from the owner's stated reason (most sessions open through
the search); each can be overruled.

- **Cursor while typing:** it lands on the first session result, never on a matching folder, so
  Enter resumes the top result. Matching folders still list above the results.
- **Which folders match:** every typed word must occur in the folder's name, not its full path.
  At most 3 folder rows show, most recently used first, and only in the All tab. When only
  folders match, the search is not "no match"; Tab has nothing to move to. → and ← do nothing on
  a folder row while searching.
- **Esc on the landing page:** clears the text; with nothing typed it does nothing, as today.
- **Backspace with nothing typed:** does nothing; today, in a tree, it does what ← does.
- **Search box:** the placeholder reads "Type to search…", with no `/`.

## Non-goals

- No change to the folder list's layout. Two columns (folders and the sessions of the one under
  the cursor) and a one-line-per-folder list with each folder's latest session were tried on a
  test server and dropped; ideas to make Recent sessions stand out were dropped too.
- No icons for New folder or Open another folder. A mockup with 📂 ✚ 🕘 was rejected.
- No change to how the search matches or ranks, or to its source tabs and detail box.

## Left to the builder

- Updating the golden screens, the README images and the README key table.
