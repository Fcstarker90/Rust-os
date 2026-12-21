//! Notepad text buffer (post-v1.0 overhaul): bounded append-only
//! editing over a fixed 1 KiB buffer. Pure logic — the kernel owns
//! file I/O (load/save through the FAT32 layer) and rendering.

/// Maximum note size in bytes (overflow input is dropped, the
/// existing text stays intact — never wraps or overruns).
pub const CAPACITY: usize = 1024;

/// Viewport width in display cells: logical lines are hard-wrapped
/// after this many cells (no word-aware breaking).
pub const VIEW_COLS: usize = 60;

/// Viewport height in display rows. [`NotepadState::line_at`] /
/// [`NotepadState::display_lines`] are not capped at this value;
/// the kernel draws `VIEW_ROWS` rows at a time and uses the
/// display-line count plus [`scroll_for_cursor`] to pick the
/// first visible row.
pub const VIEW_ROWS: usize = 24;

#[derive(Clone, Copy, Debug)]
pub struct NotepadState {
    buf: [u8; CAPACITY],
    len: usize,
}

impl NotepadState {
    pub const fn new() -> Self {
        Self {
            buf: [0; CAPACITY],
            len: 0,
        }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn text(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// Number of lines in the buffer: empty -> 0, otherwise each
    /// line terminator (`\n`, `\r\n`, or a lone `\r` — the latter
    /// two only via `load`, since `feed_byte` normalizes CR to LF)
    /// ends a line and a trailing terminator does not add an extra
    /// empty line. So `"a"` -> 1, `"a\n"` -> 1, `"a\nb\n"` -> 2,
    /// `"\n"` -> 1, `"a\n\nb"` -> 3 (the blank line counts).
    pub fn line_count(&self) -> usize {
        let text = self.text();
        if text.is_empty() {
            return 0;
        }
        let mut breaks = 0usize;
        let mut ends_with_break = false;
        let mut i = 0usize;
        while i < text.len() {
            match text[i] {
                b'\r' => {
                    breaks += 1;
                    ends_with_break = true;
                    i += 1;
                    if i < text.len() && text[i] == b'\n' {
                        i += 1; // CRLF is a single terminator
                    }
                }
                b'\n' => {
                    breaks += 1;
                    ends_with_break = true;
                    i += 1;
                }
                _ => {
                    ends_with_break = false;
                    i += 1;
                }
            }
        }
        breaks + usize::from(!ends_with_break)
    }

    /// Number of words: maximal runs of non-whitespace bytes
    /// (`u8::is_ascii_whitespace` separates words, so spaces,
    /// tabs, CR, and LF all break). Empty or whitespace-only
    /// buffers -> 0. Non-ASCII bytes loaded verbatim count as
    /// word constituents, like other non-whitespace bytes.
    pub fn word_count(&self) -> usize {
        let mut count = 0usize;
        let mut in_word = false;
        for &b in self.text() {
            if b.is_ascii_whitespace() {
                in_word = false;
            } else if !in_word {
                in_word = true;
                count += 1;
            }
        }
        count
    }

    /// Single-pass wrap walk shared by [`Self::display_lines`] and
    /// [`Self::cursor_row_col`] so the two can never disagree.
    /// Returns `(display_lines, cursor_row, cursor_col)`.
    ///
    /// Semantics (mirrored by `line_at`):
    /// - `\n`, `\r\n` (one terminator), and a lone `\r` are hard
    ///   breaks: the current display row ends and the next logical
    ///   line starts at column 0 of the next row. A break right
    ///   after a full 60-cell row does not add an extra blank row.
    /// - Any other byte occupies one cell (non-printables render
    ///   as `.`, see `display_byte`); a byte that would land in
    ///   column `VIEW_COLS` first wraps to column 0 of the next row.
    /// - `display_lines`: rows that hold at least one cell, plus
    ///   empty rows terminated by a break. Empty text -> 0, a
    ///   trailing break adds no extra row (`"a\n"` -> 1, like
    ///   `line_count`), a partial last line counts.
    /// - Cursor is the insertion point for the next typed byte and
    ///   its column is always in `0..VIEW_COLS`: if the text ends
    ///   exactly filling a row, the cursor already points at
    ///   column 0 of the next row — the same cell a trailing
    ///   newline points to. Hence `cursor_row` may equal
    ///   `display_lines` (also for empty text: `(0, 0)` with 0
    ///   display lines); callers drawing the cursor must treat
    ///   that row as a blank row below the last display line.
    fn wrap_state(&self) -> (usize, usize, usize) {
        let text = self.text();
        let mut lines = 0usize; // display rows started/terminated so far
        let mut row = 0usize;
        let mut col = 0usize;
        let mut i = 0usize;
        while i < text.len() {
            match text[i] {
                b'\r' | b'\n' => {
                    if text[i] == b'\r' && i + 1 < text.len() && text[i + 1] == b'\n' {
                        i += 1; // CRLF is a single break
                    }
                    i += 1;
                    lines = row + 1; // the row this break terminates counts
                    row += 1;
                    col = 0;
                }
                _ => {
                    i += 1;
                    if col == VIEW_COLS {
                        row += 1;
                        col = 0;
                    }
                    lines = row + 1; // this cell starts/extends its row
                    col += 1;
                }
            }
        }
        let cursor = if col == VIEW_COLS {
            (row + 1, 0)
        } else {
            (row, col)
        };
        (lines, cursor.0, cursor.1)
    }

    /// Total number of hard-wrapped display lines (see
    /// `wrap_state`): each logical line of length `L` cells
    /// contributes `ceil(L / VIEW_COLS)` rows (or 1 row when
    /// `L == 0` and the line is terminated by a break). Empty
    /// text -> 0; a partial last line counts; the result is not
    /// capped at `VIEW_ROWS` (the kernel scrolls).
    pub fn display_lines(&self) -> usize {
        self.wrap_state().0
    }

    /// `(display_row, col)` of the end-of-text cursor under the
    /// same wrapping as `line_at` (see `wrap_state`). `col` is in
    /// `0..VIEW_COLS` (`0..=59`); after a newline it is `(row, 0)`
    /// on the following row.
    pub fn cursor_row_col(&self) -> (usize, usize) {
        let (_, row, col) = self.wrap_state();
        (row, col)
    }

    /// Copy display row `row` (0-based, in wrap order) into `out`
    /// — the caller-owned 80-byte scratch buffer — and return the
    /// number of valid cells in it (`0..=VIEW_COLS`). The rest of
    /// `out` is zeroed first, so no stale bytes survive. Returns
    /// 0 both for an empty row within the text (distinguish via
    /// [`Self::display_lines`]) and for a row beyond the last
    /// display line.
    ///
    /// Stack/allocation cost: this deliberately computes one row
    /// on demand by re-walking the text (at most `CAPACITY` bytes)
    /// instead of returning a by-value `[[u8; 80]; VIEW_ROWS]`
    /// (1920 bytes) snapshot — the kernel draws row-by-row, and
    /// 24 rows × a ≤1024-byte re-walk is trivially cheap with no
    /// heap use and nothing large on the stack. Non-printable
    /// bytes (anything outside `0x20..=0x7E`, e.g. loaded tabs or
    /// high bytes) render as `.`.
    pub fn line_at(&self, row: usize, out: &mut [u8; 80]) -> usize {
        out.fill(0);
        let text = self.text();
        let mut cur_row = 0usize;
        let mut col = 0usize;
        let mut len_in_row = 0usize;
        let mut i = 0usize;
        while i < text.len() {
            match text[i] {
                b'\r' | b'\n' => {
                    if text[i] == b'\r' && i + 1 < text.len() && text[i + 1] == b'\n' {
                        i += 1; // CRLF is a single break
                    }
                    i += 1;
                    cur_row += 1;
                    col = 0;
                }
                b => {
                    i += 1;
                    if col == VIEW_COLS {
                        cur_row += 1;
                        col = 0;
                    }
                    if cur_row == row {
                        out[col] = display_byte(b);
                        col += 1;
                        len_in_row = col;
                    } else {
                        col += 1;
                    }
                }
            }
        }
        len_in_row
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Replace the buffer with `data` (truncated to capacity).
    pub fn load(&mut self, data: &[u8]) {
        let n = data.len().min(CAPACITY);
        self.buf[..n].copy_from_slice(&data[..n]);
        self.len = n;
    }

    fn push(&mut self, b: u8) -> bool {
        if self.len >= CAPACITY {
            return false;
        }
        self.buf[self.len] = b;
        self.len += 1;
        true
    }

    /// Feed one key-ring byte. Returns true when the buffer changed.
    /// Printable ASCII appends, CR/LF appends `\n`, BS/DEL pops,
    /// ETX (Ctrl-C) clears; everything else is ignored.
    pub fn feed_byte(&mut self, b: u8) -> bool {
        match b {
            0x03 => {
                let had = self.len > 0;
                self.len = 0;
                had
            }
            b'\r' | b'\n' => self.push(b'\n'),
            0x08 | 0x7F => {
                if self.len == 0 {
                    false
                } else {
                    self.len -= 1;
                    true
                }
            }
            0x20..=0x7E => self.push(b),
            _ => false,
        }
    }
}

/// Map a stored byte to its display cell: printable ASCII
/// (`0x20..=0x7E`) verbatim, everything else `.`. Break bytes
/// never reach this (they are handled as row breaks first).
fn display_byte(b: u8) -> u8 {
    match b {
        0x20..=0x7E => b,
        _ => b'.',
    }
}

/// Scroll offset (first visible row) that keeps the last display
/// line — where the end-of-text cursor normally sits — visible
/// in a viewport of `visible` rows: `total.saturating_sub(visible)`.
/// `total <= visible` (including `total == 0`) -> 0. Note the
/// cursor can sit one row past the last display line after a
/// trailing newline or an exactly-full final row (see
/// `wrap_state`); pass `cursor_row + 1` as `total` if that row
/// must also be on screen.
pub fn scroll_for_cursor(total: usize, visible: usize) -> usize {
    total.saturating_sub(visible)
}

impl Default for NotepadState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_pop_newline_and_clear() {
        let mut np = NotepadState::new();
        assert!(np.is_empty());
        assert!(np.feed_byte(b'a'));
        assert!(np.feed_byte(b'b'));
        assert_eq!(np.text(), b"ab");
        assert!(np.feed_byte(b'\r'));
        assert_eq!(np.text(), b"ab\n");
        assert!(np.feed_byte(b'c'));
        assert!(np.feed_byte(0x08));
        assert_eq!(np.text(), b"ab\n");
        assert!(np.feed_byte(0x7F));
        assert_eq!(np.text(), b"ab");
        // Pop on empty is a no-op.
        np.clear();
        assert!(!np.feed_byte(0x08));
        assert!(np.is_empty());
        // Ctrl-C clears and reports the change once.
        assert!(np.feed_byte(b'x'));
        assert!(np.feed_byte(0x03));
        assert!(np.is_empty());
        assert!(!np.feed_byte(0x03));
        // Control bytes ignored.
        assert!(!np.feed_byte(0x1B));
        assert!(!np.feed_byte(0x80));
        assert!(np.is_empty());
    }

    #[test]
    fn capacity_bounded_and_load_truncates() {
        let mut np = NotepadState::new();
        for _ in 0..CAPACITY {
            assert!(np.feed_byte(b'x'));
        }
        assert_eq!(np.len(), CAPACITY);
        assert!(!np.feed_byte(b'y')); // full: dropped, intact
        assert_eq!(np.len(), CAPACITY);
        assert_eq!(np.text()[CAPACITY - 1], b'x');
        let big = [b'z'; CAPACITY + 100];
        np.load(&big);
        assert_eq!(np.len(), CAPACITY);
        assert_eq!(np.text()[0], b'z');
        np.load(b"hi");
        assert_eq!(np.text(), b"hi");
        np.load(b"");
        assert!(np.is_empty());
    }

    #[test]
    fn word_and_line_counts() {
        let mut np = NotepadState::new();
        // Empty buffer: no lines, no words.
        assert_eq!(np.line_count(), 0);
        assert_eq!(np.word_count(), 0);

        np.load(b"hello");
        assert_eq!(np.line_count(), 1);
        assert_eq!(np.word_count(), 1);

        np.load(b"hello world");
        assert_eq!(np.line_count(), 1);
        assert_eq!(np.word_count(), 2);

        // Trailing newline terminates the line; it does not add one.
        np.load(b"hello\n");
        assert_eq!(np.line_count(), 1);
        assert_eq!(np.word_count(), 1);

        np.load(b"a\nb\n");
        assert_eq!(np.line_count(), 2);
        assert_eq!(np.word_count(), 2);

        // A lone newline is one (empty) line; a blank middle line
        // counts as a line.
        np.load(b"\n");
        assert_eq!(np.line_count(), 1);
        assert_eq!(np.word_count(), 0);
        np.load(b"a\n\nb");
        assert_eq!(np.line_count(), 3);
        assert_eq!(np.word_count(), 2);

        // Runs of separators (incl. tabs) count once; leading and
        // trailing whitespace adds no words.
        np.load(b"  hello   world \t again  ");
        assert_eq!(np.line_count(), 1);
        assert_eq!(np.word_count(), 3);
        np.load(b"   \n  ");
        assert_eq!(np.word_count(), 0);

        // CRLF loaded verbatim is one terminator; a lone CR also
        // terminates a line.
        np.load(b"a\r\nb\r\n");
        assert_eq!(np.line_count(), 2);
        assert_eq!(np.word_count(), 2);
        np.load(b"a\rb");
        assert_eq!(np.line_count(), 2);
        assert_eq!(np.word_count(), 2);

        // Counts track feed_byte editing (CR normalized to LF).
        np.clear();
        assert!(np.feed_byte(b'a'));
        assert!(np.feed_byte(b'b'));
        assert!(np.feed_byte(b'\r'));
        assert!(np.feed_byte(b'c'));
        assert_eq!(np.text(), b"ab\nc");
        assert_eq!(np.line_count(), 2);
        assert_eq!(np.word_count(), 2);
        np.clear();
        assert_eq!(np.line_count(), 0);
        assert_eq!(np.word_count(), 0);
    }

    #[test]
    fn wrapping_at_exactly_view_cols_and_next() {
        let mut np = NotepadState::new();
        let mut out = [0xFFu8; 80];

        // Empty: no display lines, row 0 is already beyond the end.
        assert_eq!(np.display_lines(), 0);
        assert_eq!(np.line_at(0, &mut out), 0);
        assert!(out.iter().all(|&b| b == 0));

        // Exactly VIEW_COLS chars fill one row; nothing wraps yet.
        np.load(&[b'a'; 60]);
        assert_eq!(np.display_lines(), 1);
        out = [0xFF; 80];
        assert_eq!(np.line_at(0, &mut out), 60);
        assert!(out[..60].iter().all(|&b| b == b'a'));
        assert_eq!(out[60], 0); // zeroed past the returned length
        assert_eq!(np.line_at(1, &mut out), 0); // beyond the end

        // 61 chars: still 60 on row 0, the 61st wraps to row 1.
        np.load(&[b'a'; 61]);
        assert_eq!(np.display_lines(), 2);
        assert_eq!(np.line_at(0, &mut out), 60);
        assert!(out[..60].iter().all(|&b| b == b'a'));
        assert_eq!(np.line_at(1, &mut out), 1);
        assert_eq!(out[0], b'a');
        assert_eq!(out[1], 0);
        assert_eq!(np.line_at(2, &mut out), 0);

        // Two exactly-full rows, then one cell on a third.
        np.load(&[b'b'; 120]);
        assert_eq!(np.display_lines(), 2);
        assert_eq!(np.line_at(1, &mut out), 60);
        np.load(&[b'b'; 121]);
        assert_eq!(np.display_lines(), 3);
        assert_eq!(np.line_at(2, &mut out), 1);
        assert_eq!(out[0], b'b');
    }

    #[test]
    fn display_lines_empty_partial_and_newlines() {
        let mut np = NotepadState::new();
        let mut out = [0u8; 80];
        assert_eq!(np.display_lines(), 0);

        // Partial last line (no terminator) counts.
        np.load(b"abc");
        assert_eq!(np.display_lines(), 1);
        assert_eq!(np.line_at(0, &mut out), 3);
        assert_eq!(&out[..3], b"abc");

        // Trailing newline terminates the line; no extra empty row.
        np.load(b"abc\n");
        assert_eq!(np.display_lines(), 1);
        assert_eq!(np.line_at(1, &mut out), 0);

        // A lone newline is one (empty) display row: `line_at`
        // returns 0 just like beyond-the-end, but `display_lines`
        // distinguishes the two.
        np.load(b"\n");
        assert_eq!(np.display_lines(), 1);
        assert_eq!(np.line_at(0, &mut out), 0);
        assert_eq!(np.line_at(1, &mut out), 0);

        // Blank middle line counts and is an empty row.
        np.load(b"a\n\nb");
        assert_eq!(np.display_lines(), 3);
        assert_eq!(np.line_at(0, &mut out), 1);
        assert_eq!(out[0], b'a');
        assert_eq!(np.line_at(1, &mut out), 0);
        assert_eq!(np.line_at(2, &mut out), 1);
        assert_eq!(out[0], b'b');

        // CRLF loaded verbatim is one break; a lone CR breaks too.
        np.load(b"a\r\nb\r\n");
        assert_eq!(np.display_lines(), 2);
        assert_eq!(np.line_at(1, &mut out), 1);
        assert_eq!(out[0], b'b');
        np.load(b"a\rb");
        assert_eq!(np.display_lines(), 2);
        assert_eq!(np.line_at(1, &mut out), 1);
        assert_eq!(out[0], b'b');

        // Non-printables (NUL, tab, high bytes) render as '.'.
        np.load(&[b'a', 0x00, b'\t', 0x80, b'b']);
        assert_eq!(np.display_lines(), 1);
        assert_eq!(np.line_at(0, &mut out), 5);
        assert_eq!(&out[..5], b"a...b");

        // Beyond the end: 0 length and a fully zeroed buffer,
        // even when the caller left stale bytes in it.
        out = [0xFF; 80];
        assert_eq!(np.line_at(99, &mut out), 0);
        assert!(out.iter().all(|&b| b == 0));
    }

    #[test]
    fn newline_resets_column() {
        let mut np = NotepadState::new();
        let mut out = [0u8; 80];

        // Column does not carry across a newline: "abc" starts
        // at column 0 of the next row, not after the 70 x's.
        for _ in 0..70 {
            assert!(np.feed_byte(b'x'));
        }
        assert!(np.feed_byte(b'\r'));
        for &b in b"abc" {
            assert!(np.feed_byte(b));
        }
        assert_eq!(np.display_lines(), 3);
        assert_eq!(np.line_at(0, &mut out), 60);
        assert_eq!(np.line_at(1, &mut out), 10);
        assert_eq!(np.line_at(2, &mut out), 3);
        assert_eq!(&out[..3], b"abc");
        assert_eq!(np.cursor_row_col(), (2, 3));

        // A break immediately after an exactly-full row must not
        // manufacture an extra blank row (no double wrap).
        np.clear();
        for _ in 0..60 {
            assert!(np.feed_byte(b'x'));
        }
        assert_eq!(np.display_lines(), 1);
        assert!(np.feed_byte(b'\n'));
        assert_eq!(np.display_lines(), 1);
        assert_eq!(np.cursor_row_col(), (1, 0));
        assert!(np.feed_byte(b'y'));
        assert_eq!(np.display_lines(), 2);
        assert_eq!(np.line_at(1, &mut out), 1);
        assert_eq!(out[0], b'y');
        assert_eq!(np.cursor_row_col(), (1, 1));
    }

    #[test]
    fn cursor_row_col_after_appends_newline_and_pop() {
        let mut np = NotepadState::new();
        assert_eq!(np.cursor_row_col(), (0, 0));

        assert!(np.feed_byte(b'a'));
        assert_eq!(np.cursor_row_col(), (0, 1));
        assert!(np.feed_byte(b'b'));
        assert_eq!(np.cursor_row_col(), (0, 2));

        // Newline: cursor moves to column 0 of the next row.
        assert!(np.feed_byte(b'\r'));
        assert_eq!(np.cursor_row_col(), (1, 0));
        assert!(np.feed_byte(b'c'));
        assert_eq!(np.cursor_row_col(), (1, 1));

        // Popping the char keeps the row; popping the newline
        // returns to the end of the previous line.
        assert!(np.feed_byte(0x08));
        assert_eq!(np.cursor_row_col(), (1, 0));
        assert!(np.feed_byte(0x08));
        assert_eq!(np.cursor_row_col(), (0, 2));

        // Wrap boundary: the cursor is the next-char insertion
        // point, so filling row 0 exactly puts it at (1, 0);
        // one more char lands at (1, 1), and pops walk back.
        np.clear();
        for _ in 0..60 {
            assert!(np.feed_byte(b'x'));
        }
        assert_eq!(np.cursor_row_col(), (1, 0));
        assert_eq!(np.display_lines(), 1);
        assert!(np.feed_byte(b'x'));
        assert_eq!(np.cursor_row_col(), (1, 1));
        assert_eq!(np.display_lines(), 2);
        assert!(np.feed_byte(0x08));
        assert_eq!(np.cursor_row_col(), (1, 0));
        assert!(np.feed_byte(0x08));
        assert_eq!(np.cursor_row_col(), (0, 59));

        np.clear();
        assert_eq!(np.cursor_row_col(), (0, 0));
        assert_eq!(np.display_lines(), 0);
    }

    #[test]
    fn scroll_for_cursor_edges() {
        assert_eq!(scroll_for_cursor(0, VIEW_ROWS), 0);
        assert_eq!(scroll_for_cursor(1, VIEW_ROWS), 0);
        assert_eq!(scroll_for_cursor(VIEW_ROWS, VIEW_ROWS), 0);
        assert_eq!(scroll_for_cursor(VIEW_ROWS + 1, VIEW_ROWS), 1);
        assert_eq!(scroll_for_cursor(100, VIEW_ROWS), 76);
        // total <= visible always saturates to 0; visible == 0
        // degenerates to `total` per saturating_sub.
        assert_eq!(scroll_for_cursor(0, 0), 0);
        assert_eq!(scroll_for_cursor(10, 0), 10);
        assert_eq!(scroll_for_cursor(10, 1), 9);

        // Integration: 30 one-char lines in a 24-row viewport
        // scroll by 6, putting the cursor's row (29) last on screen.
        let mut np = NotepadState::new();
        for i in 0..30 {
            if i > 0 {
                assert!(np.feed_byte(b'\n'));
            }
            assert!(np.feed_byte(b'x'));
        }
        assert_eq!(np.display_lines(), 30);
        assert_eq!(np.cursor_row_col(), (29, 1));
        assert_eq!(scroll_for_cursor(np.display_lines(), VIEW_ROWS), 6);
    }
}
