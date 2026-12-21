//! Start-menu state: search query + selection over the pinned apps.
//! Pure logic — the kernel owns drawing the menu and routing input
//! (pointer clicks on apps / the footer Power button) to it.
//!
//! `selected` is an index into the *filtered* match list (see
//! [`StartMenuState::matches`]), not into [`PINNED_APPS`].
//!
//! Key-ring byte conventions (matching the rest of win32k):
//! printable ASCII `0x20..=0x7E` appends to the query, `0x08`/`0x7F`
//! pops, CR/LF launches the selected match, ESC closes (and clears
//! the query), and `0x80`/`0x81` are the up/down-arrow ring codes.
//! No key ever yields [`StartAction::Power`] — that action comes
//! only from the footer Power button.

/// Maximum search-query length in bytes (overflow input is dropped).
pub const QUERY_CAP: usize = 32;

/// Key-ring code for the Up arrow.
pub const KEY_UP: u8 = 0x80;
/// Key-ring code for the Down arrow.
pub const KEY_DOWN: u8 = 0x81;

/// One pinned Start-menu app: a stable `id` plus a short label.
/// Labels are stored inline (no `&str`): bytes beyond `label_len`
/// are zero padding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PinnedApp {
    pub id: u8,
    pub label: [u8; 16],
    pub label_len: usize,
}

impl PinnedApp {
    /// Build from a label string, truncated to 16 bytes (the
    /// truncated length becomes `label_len`).
    pub const fn new(id: u8, label: &str) -> Self {
        let bytes = label.as_bytes();
        let mut buf = [0u8; 16];
        let mut n = 0usize;
        while n < bytes.len() && n < 16 {
            buf[n] = bytes[n];
            n += 1;
        }
        Self {
            id,
            label: buf,
            label_len: n,
        }
    }

    /// The label bytes (`label[..label_len]`).
    pub fn label_text(&self) -> &[u8] {
        &self.label[..self.label_len]
    }
}

/// The pinned apps, in display /\ match order (ids 0..9). Id 6 is
/// the GTA III / Win32 App Launcher entry (see kernel launcher path);
/// id 7 is Task Manager, id 8 is Event Viewer, id 9 is Device Manager.
pub const PINNED_APPS: [PinnedApp; 10] = [
    PinnedApp::new(0, "Terminal"),
    PinnedApp::new(1, "Monitor"),
    PinnedApp::new(2, "Explorer"),
    PinnedApp::new(3, "Notepad"),
    PinnedApp::new(4, "Calculator"),
    PinnedApp::new(5, "Settings"),
    PinnedApp::new(6, "GTA III"),
    PinnedApp::new(7, "Task Manager"),
    PinnedApp::new(8, "Event Viewer"),
    PinnedApp::new(9, "Device Manager"),
];

/// Number of pinned apps ([`PINNED_APPS`] length).
pub const PINNED_COUNT: usize = 10;

/// Outcome of feeding one key to the Start menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartAction {
    /// Byte consumed with no visible change (ignored byte, no backspace
    /// target, query overflow, arrow with <2 matches, Enter with no match).
    None,
    /// Query text and/or selection changed; caller should redraw.
    QueryChanged,
    /// Enter pressed with a selection: launch this pinned-app id.
    /// The query is left intact (the caller closes the menu).
    Launch(u8),
    /// Footer Power button activated. Never returned by
    /// [`StartMenuState::on_key`] — only the kernel's button hit-test
    /// routes this action.
    Power,
    /// ESC pressed: menu closes. The query is cleared (and the
    /// selection reset) before this is returned.
    Close,
}

/// Start-menu search/selection state over [`PINNED_APPS`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StartMenuState {
    pub query: [u8; 32],
    pub query_len: usize,
    /// Index into the filtered match list (see `matches()`).
    pub selected: usize,
}

impl StartMenuState {
    pub const fn new() -> Self {
        Self {
            query: [0; 32],
            query_len: 0,
            selected: 0,
        }
    }

    /// The current query bytes (`query[..query_len]`).
    pub fn query_text(&self) -> &[u8] {
        &self.query[..self.query_len.min(QUERY_CAP)]
    }

    /// Empty the query and reset the selection to the first match.
    pub fn clear_query(&mut self) {
        self.query_len = 0;
        self.selected = 0;
    }

    /// Feed one key-ring byte.
    ///
    /// - Printable ASCII (`0x20..=0x7E`): append (cap 32; an
    ///   overflowing byte is dropped and reports `None` — the query
    ///   did not change), reset selection to the first match,
    ///   `QueryChanged`.
    /// - `0x08`/`0x7F`: pop one query byte, reset selection,
    ///   `QueryChanged` (`None` if the query was already empty).
    /// - CR/LF: `Launch(selected id)` if a match is selected,
    ///   else `None`. Query/selection are left unchanged.
    /// - ESC (`0x1B`): clear the query, reset selection, `Close`.
    /// - `0x80` (up) / `0x81` (down): move the selection within the
    ///   filtered matches, wrapping at both ends; `QueryChanged`
    ///   if the selection actually moved, else `None`.
    /// - Anything else: `None`. `Power` is never returned here.
    pub fn on_key(&mut self, byte: u8) -> StartAction {
        match byte {
            0x20..=0x7E => {
                if self.query_len >= QUERY_CAP {
                    return StartAction::None;
                }
                self.query[self.query_len] = byte;
                self.query_len += 1;
                self.selected = 0;
                StartAction::QueryChanged
            }
            0x08 | 0x7F => {
                if self.query_len == 0 {
                    StartAction::None
                } else {
                    self.query_len -= 1;
                    self.selected = 0;
                    StartAction::QueryChanged
                }
            }
            b'\r' | b'\n' => match self.selected_app() {
                Some(id) => StartAction::Launch(id),
                None => StartAction::None,
            },
            0x1B => {
                self.clear_query();
                StartAction::Close
            }
            KEY_UP => self.move_selection(false),
            KEY_DOWN => self.move_selection(true),
            _ => StartAction::None,
        }
    }

    /// Move `selected` within the filtered matches (wrap-around).
    /// Reports `QueryChanged` only when the effective selection moved.
    fn move_selection(&mut self, down: bool) -> StartAction {
        let count = self.match_count();
        if count == 0 {
            return StartAction::None;
        }
        let cur = self.selected.min(count - 1);
        let next = if down {
            if cur + 1 >= count {
                0
            } else {
                cur + 1
            }
        } else if cur == 0 {
            count - 1
        } else {
            cur - 1
        };
        let changed = next != cur;
        self.selected = next;
        if changed {
            StartAction::QueryChanged
        } else {
            StartAction::None
        }
    }

    /// `(ids, count)`: ids of apps whose label contains the query
    /// (ASCII case-insensitive; empty query matches all), in
    /// `PINNED_APPS` order. Entries at `[count..]` are 0 padding —
    /// use the count to slice.
    fn collect_matches(&self) -> ([u8; 16], usize) {
        let mut out = [0u8; 16];
        let mut n = 0usize;
        let mut i = 0usize;
        while i < PINNED_APPS.len() {
            if label_contains(&PINNED_APPS[i], self.query_text()) {
                out[n] = PINNED_APPS[i].id;
                n += 1;
            }
            i += 1;
        }
        (out, n)
    }

    /// Ids of the apps matching the current query, in `PINNED_APPS`
    /// order. Only the first [`match_count`](Self::match_count)
    /// entries are valid; the rest are 0 padding.
    pub fn matches(&self) -> [u8; 16] {
        self.collect_matches().0
    }

    /// Number of valid entries in [`matches`](Self::matches).
    pub fn match_count(&self) -> usize {
        self.collect_matches().1
    }

    /// The selected app id: `matches()[selected]`, with an
    /// out-of-range `selected` clamped to the last match.
    /// `None` when nothing matches.
    pub fn selected_app(&self) -> Option<u8> {
        let (ids, count) = self.collect_matches();
        if count == 0 {
            None
        } else {
            Some(ids[self.selected.min(count - 1)])
        }
    }
}

impl Default for StartMenuState {
    fn default() -> Self {
        Self::new()
    }
}

/// ASCII case-insensitive substring test: does `app`'s label contain
/// `query`? (Empty query matches every label.)
fn label_contains(app: &PinnedApp, query: &[u8]) -> bool {
    if query.len() > app.label_len {
        return false;
    }
    let mut i = 0usize;
    while i + query.len() <= app.label_len {
        let mut j = 0usize;
        while j < query.len()
            && app.label[i + j].to_ascii_lowercase() == query[j].to_ascii_lowercase()
        {
            j += 1;
        }
        if j == query.len() {
            return true;
        }
        i += 1;
    }
    // Covers the empty-query case (loop above returns at i=0, j=0).
    query.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_str(st: &mut StartMenuState, s: &str) {
        for &b in s.as_bytes() {
            assert_eq!(st.on_key(b), StartAction::QueryChanged);
        }
    }

    #[test]
    fn pinned_apps_table() {
        assert_eq!(PINNED_APPS.len(), 10);
        assert_eq!(PINNED_COUNT, 10);
        assert_eq!(PINNED_APPS[0].id, 0);
        assert_eq!(PINNED_APPS[0].label_text(), b"Terminal");
        assert_eq!(PINNED_APPS[1].id, 1);
        assert_eq!(PINNED_APPS[1].label_text(), b"Monitor");
        assert_eq!(PINNED_APPS[2].id, 2);
        assert_eq!(PINNED_APPS[2].label_text(), b"Explorer");
        assert_eq!(PINNED_APPS[3].id, 3);
        assert_eq!(PINNED_APPS[3].label_text(), b"Notepad");
        assert_eq!(PINNED_APPS[4].id, 4);
        assert_eq!(PINNED_APPS[4].label_text(), b"Calculator");
        assert_eq!(PINNED_APPS[5].id, 5);
        assert_eq!(PINNED_APPS[5].label_text(), b"Settings");
        assert_eq!(PINNED_APPS[6].id, 6);
        assert_eq!(PINNED_APPS[6].label_text(), b"GTA III");
        assert_eq!(PINNED_APPS[7].id, 7);
        assert_eq!(PINNED_APPS[7].label_text(), b"Task Manager");
        assert_eq!(PINNED_APPS[8].id, 8);
        assert_eq!(PINNED_APPS[8].label_text(), b"Event Viewer");
        assert_eq!(PINNED_APPS[9].id, 9);
        assert_eq!(PINNED_APPS[9].label_text(), b"Device Manager");
        // new() truncates labels longer than the 16-byte field.
        let long = PinnedApp::new(9, "AVeryLongAppNameIndeed");
        assert_eq!(long.id, 9);
        assert_eq!(long.label_len, 16);
        assert_eq!(long.label_text(), b"AVeryLongAppName");
    }

    #[test]
    fn empty_query_lists_all() {
        let st = StartMenuState::new();
        assert_eq!(st.query_len, 0);
        assert_eq!(st.match_count(), 10);
        assert_eq!(
            st.matches(),
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 0, 0, 0, 0, 0]
        );
        assert_eq!(st.selected_app(), Some(0));
    }

    #[test]
    fn filter_term_and_case_insensitive() {
        let mut st = StartMenuState::new();
        type_str(&mut st, "term");
        assert_eq!(st.query_text(), b"term");
        assert_eq!(st.match_count(), 1);
        assert_eq!(&st.matches()[..st.match_count()], &[0]);
        assert_eq!(st.selected_app(), Some(0));
        // Case does not matter, in the query or the label.
        let mut st = StartMenuState::new();
        type_str(&mut st, "TERM");
        assert_eq!(st.match_count(), 1);
        assert_eq!(st.selected_app(), Some(0));
        let mut st = StartMenuState::new();
        type_str(&mut st, "MoNi");
        assert_eq!(st.match_count(), 1);
        assert_eq!(st.selected_app(), Some(1));
        // Substring anywhere in the label, not just a prefix.
        let mut st = StartMenuState::new();
        type_str(&mut st, "pad");
        assert_eq!(st.match_count(), 1);
        assert_eq!(st.selected_app(), Some(3));
        // No match at all.
        let mut st = StartMenuState::new();
        type_str(&mut st, "zzz");
        assert_eq!(st.match_count(), 0);
        assert_eq!(st.selected_app(), None);
        assert_eq!(st.on_key(b'\r'), StartAction::None);
    }

    #[test]
    fn filter_e_matches_several() {
        // "e" occurs in Terminal, Explorer, Notepad, Settings,
        // Task Manager, Event Viewer, Device Manager — not Monitor/GTA III.
        let mut st = StartMenuState::new();
        type_str(&mut st, "e");
        assert_eq!(st.match_count(), 7);
        assert_eq!(&st.matches()[..st.match_count()], &[0, 2, 3, 5, 7, 8, 9]);
        assert_eq!(st.selected_app(), Some(0));
    }

    #[test]
    fn arrows_wrap_over_filtered_set() {
        let mut st = StartMenuState::new();
        type_str(&mut st, "e"); // filtered: [Terminal=0, Explorer=2, Notepad=3, Settings=5, TaskMgr=7, EventViewer=8, DeviceMgr=9]
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected, 1);
        assert_eq!(st.selected_app(), Some(2));
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected_app(), Some(3));
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected_app(), Some(5));
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected_app(), Some(7));
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected_app(), Some(8));
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected_app(), Some(9));
        // Down past the end wraps to the first match.
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected, 0);
        assert_eq!(st.selected_app(), Some(0));
        // Up from the first match wraps to the last (Device Manager=9).
        assert_eq!(st.on_key(KEY_UP), StartAction::QueryChanged);
        assert_eq!(st.selected, 6);
        assert_eq!(st.selected_app(), Some(9));
        assert_eq!(st.on_key(KEY_UP), StartAction::QueryChanged);
        assert_eq!(st.selected_app(), Some(8));
    }

    #[test]
    fn arrows_noop_with_fewer_than_two_matches() {
        // Exactly one match: selection cannot move.
        let mut st = StartMenuState::new();
        type_str(&mut st, "term");
        assert_eq!(st.on_key(KEY_DOWN), StartAction::None);
        assert_eq!(st.on_key(KEY_UP), StartAction::None);
        assert_eq!(st.selected, 0);
        assert_eq!(st.selected_app(), Some(0));
        // No matches: arrows are no-ops too.
        let mut st = StartMenuState::new();
        type_str(&mut st, "zzz");
        assert_eq!(st.on_key(KEY_DOWN), StartAction::None);
        assert_eq!(st.on_key(KEY_UP), StartAction::None);
        assert_eq!(st.selected_app(), None);
    }

    #[test]
    fn enter_launches_selected() {
        let mut st = StartMenuState::new();
        assert_eq!(st.on_key(b'\r'), StartAction::Launch(0));
        assert_eq!(st.on_key(b'\n'), StartAction::Launch(0));
        // Move to Explorer within the "e" filter, then launch it.
        type_str(&mut st, "e");
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.on_key(b'\n'), StartAction::Launch(2));
        // Launching does not clear the query (caller closes the menu).
        assert_eq!(st.query_text(), b"e");
        assert_eq!(st.match_count(), 7);
    }

    #[test]
    fn backspace_restores_matches() {
        let mut st = StartMenuState::new();
        type_str(&mut st, "termx"); // no longer matches Terminal
        assert_eq!(st.match_count(), 0);
        assert_eq!(st.on_key(0x08), StartAction::QueryChanged);
        assert_eq!(st.query_text(), b"term");
        assert_eq!(st.match_count(), 1);
        assert_eq!(st.selected_app(), Some(0));
        // DEL (0x7F) pops too; popping to empty restores all ten.
        assert_eq!(st.on_key(0x7F), StartAction::QueryChanged);
        type_str(&mut st, "x");
        while st.query_len > 0 {
            assert_eq!(st.on_key(0x7F), StartAction::QueryChanged);
        }
        assert_eq!(st.match_count(), 10);
        // Backspace on an empty query is a no-op.
        assert_eq!(st.on_key(0x08), StartAction::None);
        assert_eq!(st.on_key(0x7F), StartAction::None);
    }

    #[test]
    fn esc_closes_and_clears() {
        let mut st = StartMenuState::new();
        type_str(&mut st, "note");
        assert_eq!(st.on_key(KEY_DOWN), StartAction::None); // 1 match
        assert_eq!(st.on_key(0x1B), StartAction::Close);
        assert_eq!(st.query_len, 0);
        assert_eq!(st.query_text(), b"");
        assert_eq!(st.selected, 0);
        assert_eq!(st.match_count(), 10);
        // ESC on an already-empty query still closes.
        assert_eq!(st.on_key(0x1B), StartAction::Close);
    }

    #[test]
    fn query_cap_32_overflow_dropped() {
        let mut st = StartMenuState::new();
        for _ in 0..QUERY_CAP {
            assert_eq!(st.on_key(b'x'), StartAction::QueryChanged);
        }
        assert_eq!(st.query_len, 32);
        // 33rd byte: dropped, nothing changed -> None.
        assert_eq!(st.on_key(b'y'), StartAction::None);
        assert_eq!(st.query_len, 32);
        assert_eq!(st.query_text(), &[b'x'; 32][..]);
        // One backspace frees a slot; the next byte fits again.
        assert_eq!(st.on_key(0x7F), StartAction::QueryChanged);
        assert_eq!(st.on_key(b'y'), StartAction::QueryChanged);
        assert_eq!(st.query_len, 32);
        assert_eq!(st.query_text()[31], b'y');
    }

    #[test]
    fn selection_resets_on_query_change() {
        let mut st = StartMenuState::new();
        // Move selection away from the first match (empty query: all 10).
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected, 2);
        assert_eq!(st.selected_app(), Some(2));
        // Typing resets to the first match of the new filter.
        type_str(&mut st, "e"); // first match is Terminal (0)
        assert_eq!(st.selected, 0);
        assert_eq!(st.selected_app(), Some(0));
        // Moving then backspacing also resets.
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected, 1);
        assert_eq!(st.on_key(0x08), StartAction::QueryChanged);
        assert_eq!(st.selected, 0);
        assert_eq!(st.match_count(), 10);
        assert_eq!(st.selected_app(), Some(0));
    }

    #[test]
    fn selected_app_clamps_out_of_range() {
        let mut st = StartMenuState::new();
        st.selected = 99; // stale index past the match list
        assert_eq!(st.selected_app(), Some(9)); // clamped to last match (Device Manager)
                                                // Arrows normalize from the clamped position (99 -> 9, wrap -> 0).
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        assert_eq!(st.selected, 0);
        assert_eq!(st.selected_app(), Some(0));
    }

    #[test]
    fn clear_query_resets() {
        let mut st = StartMenuState::new();
        type_str(&mut st, "e");
        assert_eq!(st.on_key(KEY_DOWN), StartAction::QueryChanged);
        st.clear_query();
        assert_eq!(st.query_len, 0);
        assert_eq!(st.selected, 0);
        assert_eq!(st.match_count(), 10);
        assert_eq!(st.selected_app(), Some(0));
    }

    #[test]
    fn ignored_bytes_and_never_power() {
        let mut st = StartMenuState::new();
        // Representative control / non-printable bytes are ignored.
        for b in [
            0x00u8, 0x01, 0x02, 0x03, 0x04, 0x09, 0x0B, 0x0C, 0x0E, 0x1F, 0x82, 0xFF,
        ] {
            assert_eq!(st.on_key(b), StartAction::None, "byte {b:#04x}");
        }
        assert_eq!(st.query_len, 0);
        assert_eq!(st.match_count(), 10);
        // No key byte at all may produce Power (footer button only).
        let mut byte = 0u16;
        while byte <= 0xFF {
            let mut fresh = StartMenuState::new();
            assert_ne!(
                fresh.on_key(byte as u8),
                StartAction::Power,
                "byte {byte:#04x}"
            );
            byte += 1;
        }
    }
}
