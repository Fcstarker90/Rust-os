//! Pure terminal command parser.
//!
//! [`parse_command`] turns one terminal line (`&[u8]`) into a
//! [`Command`]. It performs no I/O: the kernel executes the parsed
//! command against the filesystem, scheduler, and network.
//!
//! Parsing rules (each is exercised by the unit tests below):
//!
//! - Leading spaces are trimmed. The space separator is `0x20`
//!   only — tabs and other control bytes are *not* separators, so
//!   they become part of the first word (and thus `Unknown`). A line
//!   that is empty, or contains only spaces, is [`Command::Empty`].
//! - The verb is the first word: the bytes up to the first space.
//!   Verb comparison is ASCII case-insensitive, so `help`, `Help`,
//!   and `HELP` are the same command. Matching is whole-word only:
//!   `lsx` and `hel` are [`Command::Unknown`].
//! - `ls [path]`: the path is the rest of the line after the verb,
//!   trimmed of surrounding spaces. Internal spaces are preserved.
//!   No path (plain `ls`, or only spaces after it) yields
//!   `len == 0`, meaning the current directory — not `Usage`.
//! - `cat <file>`: the file is the first word of the rest (a single
//!   token; it may contain path separators such as `\`). Extra
//!   words after the file are ignored. A missing file is `Usage`.
//! - `write <file> [text]`: the file is the first word of the rest.
//!   The text is the remainder after that *whole* file word and any
//!   following spaces (leading separator spaces are skipped;
//!   internal and trailing spaces are preserved verbatim). A
//!   missing file is `Usage`. Empty text is **allowed** and yields
//!   `Write` with `text_len == 0` (i.e. writing an empty file);
//!   `write <file>` with no text after it is not an error.
//! - `rm <file>`: the file is the first word of the rest; extra
//!   words are ignored. A missing file is `Usage`.
//! - `echo [text]`: the text is the rest of the line after the verb
//!   and its separating spaces (internal and trailing spaces are
//!   preserved verbatim). Empty text yields `Echo` with
//!   `len == 0`.
//! - The no-argument commands (`help`, `ps`, `mem`, `net`, `clear`,
//!   `uptime`) ignore any extra arguments: `ps foo` is still `Ps`.
//! - Any other first word is [`Command::Unknown`].
//! - Filename fields (`cat`/`write`/`rm` files and the `ls` path,
//!   including every path component) are ASCII uppercase-folded
//!   into their buffers, because FAT 8.3 names are uppercase:
//!   `cat hello.txt` parses with file `HELLO.TXT`. The `echo` text
//!   and the `write` text are *not* folded — they keep the exact
//!   bytes (and case) the user typed.
//! - Truncation is a plain byte truncation to the fixed buffer
//!   capacity (`len` is `min(input_len, capacity)`); bytes at and
//!   after `len` in each buffer are zero. For `write`, truncation
//!   of the file field does not affect where the text starts: the
//!   text offset is computed from the full, untruncated file word.

/// One parsed terminal command line. Fixed-size buffers are
/// zero-padded beyond their `len` field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Empty or whitespace-only (spaces) line.
    Empty,
    /// `help`
    Help,
    /// `ls [path]` — `len == 0` means the current directory.
    Ls { path: [u8; 48], len: usize },
    /// `cat <file>` — a missing file parses as [`Command::Usage`].
    Cat { file: [u8; 48], len: usize },
    /// `write <file> [text]` — empty text (`text_len == 0`) is allowed.
    Write {
        file: [u8; 32],
        file_len: usize,
        text: [u8; 64],
        text_len: usize,
    },
    /// `rm <file>` — a missing file parses as [`Command::Usage`].
    Rm { file: [u8; 32], len: usize },
    /// `ps` (extra arguments ignored)
    Ps,
    /// `mem` (extra arguments ignored)
    Mem,
    /// `net` (extra arguments ignored)
    Net,
    /// `clear` (extra arguments ignored)
    Clear,
    /// `uptime` (extra arguments ignored)
    Uptime,
    /// `echo [text]` — empty text parses as `Echo` with `len == 0`.
    Echo { text: [u8; 64], len: usize },
    /// Unrecognized first word.
    Unknown,
    /// Known command (`cat`/`write`/`rm`) with a missing file argument.
    Usage,
}

/// Trim leading `0x20` spaces.
fn trim_leading_spaces(s: &[u8]) -> &[u8] {
    let mut i = 0usize;
    while i < s.len() && s[i] == b' ' {
        i += 1;
    }
    &s[i..]
}

/// Trim trailing `0x20` spaces.
fn trim_trailing_spaces(s: &[u8]) -> &[u8] {
    let mut end = s.len();
    while end > 0 && s[end - 1] == b' ' {
        end -= 1;
    }
    &s[..end]
}

/// Split `s` into its first word and the remainder: (head, rest),
/// where the head is trimmed of leading spaces and stops at the
/// first space, and the rest is trimmed of leading spaces (its
/// internal and trailing spaces are preserved).
fn split_first_word(s: &[u8]) -> (&[u8], &[u8]) {
    let s = trim_leading_spaces(s);
    let mut i = 0usize;
    while i < s.len() && s[i] != b' ' {
        i += 1;
    }
    (&s[..i], trim_leading_spaces(&s[i..]))
}

/// ASCII case-insensitive equality of a verb word against a
/// (lowercase) verb literal.
fn verb_eq(word: &[u8], verb: &[u8]) -> bool {
    word.len() == verb.len()
        && word
            .iter()
            .zip(verb.iter())
            .all(|(&a, &b)| a.to_ascii_uppercase() == b.to_ascii_uppercase())
}

/// Copy `src` into `dst`, ASCII uppercase-folding each byte, and
/// return the number of bytes copied (`min(src.len(), dst.len())`).
/// Bytes past the returned length are left as-is (callers pass a
/// freshly zeroed buffer).
fn copy_upper(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    for i in 0..n {
        dst[i] = src[i].to_ascii_uppercase();
    }
    n
}

/// Copy `src` into `dst` verbatim and return the number of bytes
/// copied (`min(src.len(), dst.len())`).
fn copy_plain(dst: &mut [u8], src: &[u8]) -> usize {
    let n = src.len().min(dst.len());
    dst[..n].copy_from_slice(&src[..n]);
    n
}

/// Parse one terminal line into a [`Command`]. See the module
/// documentation for the full parsing rules.
pub fn parse_command(line: &[u8]) -> Command {
    let (verb, rest) = split_first_word(line);
    if verb.is_empty() {
        return Command::Empty;
    }
    if verb_eq(verb, b"help") {
        Command::Help
    } else if verb_eq(verb, b"ls") {
        // Path = rest, trimmed of surrounding spaces, folded.
        let path = trim_trailing_spaces(rest);
        let mut buf = [0u8; 48];
        let len = copy_upper(&mut buf, path);
        Command::Ls { path: buf, len }
    } else if verb_eq(verb, b"cat") {
        // File = first word of rest; extra words are ignored.
        let (file, _) = split_first_word(rest);
        if file.is_empty() {
            return Command::Usage;
        }
        let mut buf = [0u8; 48];
        let len = copy_upper(&mut buf, file);
        Command::Cat { file: buf, len }
    } else if verb_eq(verb, b"write") {
        // File = first word of rest; text = remainder after the
        // whole file word (split_first_word skips the following
        // spaces). Empty text is allowed (text_len == 0).
        let (file, text) = split_first_word(rest);
        if file.is_empty() {
            return Command::Usage;
        }
        let mut fbuf = [0u8; 32];
        let file_len = copy_upper(&mut fbuf, file);
        let mut tbuf = [0u8; 64];
        let text_len = copy_plain(&mut tbuf, text);
        Command::Write {
            file: fbuf,
            file_len,
            text: tbuf,
            text_len,
        }
    } else if verb_eq(verb, b"rm") {
        // File = first word of rest; extra words are ignored.
        let (file, _) = split_first_word(rest);
        if file.is_empty() {
            return Command::Usage;
        }
        let mut buf = [0u8; 32];
        let len = copy_upper(&mut buf, file);
        Command::Rm { file: buf, len }
    } else if verb_eq(verb, b"ps") {
        Command::Ps
    } else if verb_eq(verb, b"mem") {
        Command::Mem
    } else if verb_eq(verb, b"net") {
        Command::Net
    } else if verb_eq(verb, b"clear") {
        Command::Clear
    } else if verb_eq(verb, b"uptime") {
        Command::Uptime
    } else if verb_eq(verb, b"echo") {
        // Text = rest verbatim (case and internal/trailing spaces
        // preserved); may be empty.
        let mut buf = [0u8; 64];
        let len = copy_plain(&mut buf, rest);
        Command::Echo { text: buf, len }
    } else {
        Command::Unknown
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected `Ls` value for a (already folded) path of len <= 48.
    fn ls(path: &[u8]) -> Command {
        let mut buf = [0u8; 48];
        buf[..path.len()].copy_from_slice(path);
        Command::Ls {
            path: buf,
            len: path.len(),
        }
    }

    /// Expected `Cat` value for a (already folded) file of len <= 48.
    fn cat(file: &[u8]) -> Command {
        let mut buf = [0u8; 48];
        buf[..file.len()].copy_from_slice(file);
        Command::Cat {
            file: buf,
            len: file.len(),
        }
    }

    /// Expected `Rm` value for a (already folded) file of len <= 32.
    fn rm(file: &[u8]) -> Command {
        let mut buf = [0u8; 32];
        buf[..file.len()].copy_from_slice(file);
        Command::Rm {
            file: buf,
            len: file.len(),
        }
    }

    /// Expected `Write` value (file already folded; both truncated
    /// to their capacities by the explicit slices given).
    fn write_cmd(file: &[u8], text: &[u8]) -> Command {
        let mut fbuf = [0u8; 32];
        fbuf[..file.len().min(32)].copy_from_slice(&file[..file.len().min(32)]);
        let mut tbuf = [0u8; 64];
        tbuf[..text.len().min(64)].copy_from_slice(&text[..text.len().min(64)]);
        Command::Write {
            file: fbuf,
            file_len: file.len().min(32),
            text: tbuf,
            text_len: text.len().min(64),
        }
    }

    /// Expected `Echo` value for text of len <= 64.
    fn echo(text: &[u8]) -> Command {
        let mut buf = [0u8; 64];
        buf[..text.len()].copy_from_slice(text);
        Command::Echo {
            text: buf,
            len: text.len(),
        }
    }

    /// Build `prefix` followed by `fill_count` copies of `fill`.
    fn repeated(prefix: &[u8], fill: u8, fill_count: usize) -> ([u8; 160], usize) {
        let mut buf = [0u8; 160];
        buf[..prefix.len()].copy_from_slice(prefix);
        for i in 0..fill_count {
            buf[prefix.len() + i] = fill;
        }
        (buf, prefix.len() + fill_count)
    }

    #[test]
    fn empty_line_is_empty() {
        assert_eq!(parse_command(b""), Command::Empty);
    }

    #[test]
    fn whitespace_only_line_is_empty() {
        assert_eq!(parse_command(b"     "), Command::Empty);
    }

    #[test]
    fn leading_spaces_before_verb_are_trimmed() {
        assert_eq!(parse_command(b"   help"), Command::Help);
        assert_eq!(parse_command(b"       ls"), ls(b""));
        assert_eq!(parse_command(b"  cat hello.txt"), cat(b"HELLO.TXT"));
    }

    #[test]
    fn help_command() {
        assert_eq!(parse_command(b"help"), Command::Help);
    }

    #[test]
    fn ls_no_arg_len_zero_means_current_dir() {
        assert_eq!(parse_command(b"ls"), ls(b""));
        // Only spaces after the verb is still "no path", not Usage.
        assert_eq!(parse_command(b"ls    "), ls(b""));
    }

    #[test]
    fn ls_with_path_is_uppercase_folded() {
        assert_eq!(parse_command(b"ls docs"), ls(b"DOCS"));
        assert_eq!(parse_command(b"ls docs\\sub"), ls(b"DOCS\\SUB"));
        assert_eq!(parse_command(b"ls /"), ls(b"/"));
    }

    #[test]
    fn ls_path_trimming_multiple_and_trailing_spaces() {
        assert_eq!(parse_command(b"ls    docs   "), ls(b"DOCS"));
    }

    #[test]
    fn ls_path_truncated_to_48() {
        let (line, n) = repeated(b"ls ", b'a', 60);
        let mut expected_buf = [0u8; 48];
        expected_buf.fill(b'A');
        assert_eq!(
            parse_command(&line[..n]),
            Command::Ls {
                path: expected_buf,
                len: 48
            }
        );
    }

    #[test]
    fn cat_happy_path_folds_filename() {
        assert_eq!(parse_command(b"cat hello.txt"), cat(b"HELLO.TXT"));
        assert_eq!(parse_command(b"cat HELLO.TXT"), cat(b"HELLO.TXT"));
    }

    #[test]
    fn cat_path_with_backslash() {
        assert_eq!(
            parse_command(b"cat docs\\hello.txt"),
            cat(b"DOCS\\HELLO.TXT")
        );
    }

    #[test]
    fn cat_missing_file_is_usage() {
        assert_eq!(parse_command(b"cat"), Command::Usage);
        assert_eq!(parse_command(b"cat    "), Command::Usage);
    }

    #[test]
    fn cat_extra_words_ignored_first_word_is_file() {
        assert_eq!(parse_command(b"cat hello.txt extra"), cat(b"HELLO.TXT"));
    }

    #[test]
    fn cat_file_truncated_to_48() {
        let (line, n) = repeated(b"cat ", b'b', 60);
        let mut expected_buf = [0u8; 48];
        expected_buf.fill(b'B');
        assert_eq!(
            parse_command(&line[..n]),
            Command::Cat {
                file: expected_buf,
                len: 48
            }
        );
    }

    #[test]
    fn write_happy_path() {
        assert_eq!(
            parse_command(b"write note.txt hello world"),
            write_cmd(b"NOTE.TXT", b"hello world")
        );
    }

    #[test]
    fn write_missing_file_is_usage() {
        assert_eq!(parse_command(b"write"), Command::Usage);
        assert_eq!(parse_command(b"write    "), Command::Usage);
    }

    #[test]
    fn write_empty_text_is_allowed() {
        // DEFINED RULE: empty text writes an empty file (text_len 0).
        assert_eq!(
            parse_command(b"write empty.txt"),
            write_cmd(b"EMPTY.TXT", b"")
        );
        assert_eq!(
            parse_command(b"write empty.txt   "),
            write_cmd(b"EMPTY.TXT", b"")
        );
    }

    #[test]
    fn write_text_internal_spaces_preserved() {
        assert_eq!(
            parse_command(b"write f.txt a  b   c"),
            write_cmd(b"F.TXT", b"a  b   c")
        );
    }

    #[test]
    fn write_text_case_preserved_file_folded() {
        assert_eq!(
            parse_command(b"write f.txt Hello World"),
            write_cmd(b"F.TXT", b"Hello World")
        );
    }

    #[test]
    fn write_multiple_separator_spaces() {
        assert_eq!(
            parse_command(b"write    f.txt    hi there"),
            write_cmd(b"F.TXT", b"hi there")
        );
    }

    #[test]
    fn write_file_truncated_to_32_text_starts_after_full_word() {
        // 40-char file word: buffer keeps 32, but the text must be
        // read after the whole 40-char word, not after byte 32.
        let mut line = [0u8; 80];
        line[..6].copy_from_slice(b"write ");
        for i in 0..40 {
            line[6 + i] = b'a';
        }
        line[46] = b' ';
        line[47..55].copy_from_slice(b"hi there");
        assert_eq!(
            parse_command(&line[..55]),
            write_cmd(&[b'A'; 40], b"hi there")
        );
    }

    #[test]
    fn write_text_truncated_to_64() {
        let (line, n) = repeated(b"write f.txt ", b'x', 80);
        let mut expected_text = [0u8; 64];
        expected_text.fill(b'x');
        let mut expected_file = [0u8; 32];
        expected_file[..5].copy_from_slice(b"F.TXT");
        assert_eq!(
            parse_command(&line[..n]),
            Command::Write {
                file: expected_file,
                file_len: 5,
                text: expected_text,
                text_len: 64,
            }
        );
    }

    #[test]
    fn rm_happy_path_folds_filename() {
        assert_eq!(parse_command(b"rm old.txt"), rm(b"OLD.TXT"));
    }

    #[test]
    fn rm_missing_file_is_usage() {
        assert_eq!(parse_command(b"rm"), Command::Usage);
        assert_eq!(parse_command(b"rm   "), Command::Usage);
    }

    #[test]
    fn rm_extra_words_ignored() {
        assert_eq!(parse_command(b"rm old.txt extra"), rm(b"OLD.TXT"));
    }

    #[test]
    fn rm_file_truncated_to_32() {
        let (line, n) = repeated(b"rm ", b'c', 40);
        let mut expected_buf = [0u8; 32];
        expected_buf.fill(b'C');
        assert_eq!(
            parse_command(&line[..n]),
            Command::Rm {
                file: expected_buf,
                len: 32
            }
        );
    }

    #[test]
    fn ps_command() {
        assert_eq!(parse_command(b"ps"), Command::Ps);
    }

    #[test]
    fn mem_command() {
        assert_eq!(parse_command(b"mem"), Command::Mem);
    }

    #[test]
    fn net_command() {
        assert_eq!(parse_command(b"net"), Command::Net);
    }

    #[test]
    fn clear_command() {
        assert_eq!(parse_command(b"clear"), Command::Clear);
    }

    #[test]
    fn uptime_command() {
        assert_eq!(parse_command(b"uptime"), Command::Uptime);
    }

    #[test]
    fn extra_args_ignored_for_no_arg_commands() {
        assert_eq!(parse_command(b"ps foo"), Command::Ps);
        assert_eq!(parse_command(b"mem x y"), Command::Mem);
        assert_eq!(parse_command(b"net foo"), Command::Net);
        assert_eq!(parse_command(b"clear now"), Command::Clear);
        assert_eq!(parse_command(b"uptime 99"), Command::Uptime);
        assert_eq!(parse_command(b"help anything"), Command::Help);
    }

    #[test]
    fn echo_happy_path() {
        assert_eq!(parse_command(b"echo hello world"), echo(b"hello world"));
    }

    #[test]
    fn echo_empty_text_is_echo_len_zero() {
        assert_eq!(parse_command(b"echo"), echo(b""));
        assert_eq!(parse_command(b"echo    "), echo(b""));
    }

    #[test]
    fn echo_preserves_case_and_internal_spaces() {
        assert_eq!(parse_command(b"echo Hello  World"), echo(b"Hello  World"));
    }

    #[test]
    fn echo_text_truncated_to_64() {
        let (line, n) = repeated(b"echo ", b'y', 80);
        let mut expected_buf = [0u8; 64];
        expected_buf.fill(b'y');
        assert_eq!(
            parse_command(&line[..n]),
            Command::Echo {
                text: expected_buf,
                len: 64
            }
        );
    }

    #[test]
    fn uppercase_verbs_match() {
        assert_eq!(parse_command(b"HELP"), Command::Help);
        assert_eq!(parse_command(b"LS"), ls(b""));
        assert_eq!(parse_command(b"CAT hello.txt"), cat(b"HELLO.TXT"));
        assert_eq!(parse_command(b"WRITE f.txt hi"), write_cmd(b"F.TXT", b"hi"));
        assert_eq!(parse_command(b"RM old.txt"), rm(b"OLD.TXT"));
        assert_eq!(parse_command(b"PS"), Command::Ps);
        assert_eq!(parse_command(b"MEM"), Command::Mem);
        assert_eq!(parse_command(b"NET"), Command::Net);
        assert_eq!(parse_command(b"CLEAR"), Command::Clear);
        assert_eq!(parse_command(b"UPTIME"), Command::Uptime);
        assert_eq!(parse_command(b"ECHO hi"), echo(b"hi"));
    }

    #[test]
    fn mixed_case_verbs_match() {
        assert_eq!(parse_command(b"HeLp"), Command::Help);
        assert_eq!(parse_command(b"Ls"), ls(b""));
        assert_eq!(parse_command(b"Cat hello.txt"), cat(b"HELLO.TXT"));
        assert_eq!(parse_command(b"Ps"), Command::Ps);
        assert_eq!(parse_command(b"Echo hi"), echo(b"hi"));
    }

    #[test]
    fn unknown_verb() {
        assert_eq!(parse_command(b"frobnicate"), Command::Unknown);
        assert_eq!(parse_command(b"frobnicate with args"), Command::Unknown);
    }

    #[test]
    fn verb_prefix_is_not_a_match() {
        // Whole-word matching only: prefixes/suffixes are Unknown.
        assert_eq!(parse_command(b"lsx"), Command::Unknown);
        assert_eq!(parse_command(b"hel"), Command::Unknown);
        assert_eq!(parse_command(b"catx file"), Command::Unknown);
        assert_eq!(parse_command(b"echoes hi"), Command::Unknown);
    }

    #[test]
    fn buffers_zero_padded_beyond_len() {
        match parse_command(b"cat a.txt") {
            Command::Cat { file, len } => {
                assert_eq!(len, 5);
                assert!(file[len..].iter().all(|&b| b == 0));
            }
            other => panic!("expected Cat, got {:?}", other),
        }
        match parse_command(b"echo hi") {
            Command::Echo { text, len } => {
                assert_eq!(len, 2);
                assert!(text[len..].iter().all(|&b| b == 0));
            }
            other => panic!("expected Echo, got {:?}", other),
        }
    }
}
