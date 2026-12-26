//! Plain-text helpers over terminal output.

/// Remove terminal escape sequences (CSI, OSC, other ESC codes) and carriage returns that
/// only rewind the cursor, leaving the text a human would read.
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\x1b' => match it.next() {
                // CSI: parameters, then one final byte in @..~
                Some('[') => {
                    let mut params = String::new();
                    for d in it.by_ref() {
                        if ('@'..='~').contains(&d) {
                            // Cursor-forward (`CSI n C`) is how full-screen TUIs space words;
                            // dropping it glues them together, so emit the blanks.
                            if d == 'C' {
                                let n = params.parse::<usize>().unwrap_or(1).clamp(1, 200);
                                out.extend(std::iter::repeat_n(' ', n));
                            }
                            break;
                        }
                        params.push(d);
                    }
                }
                // OSC / DCS / APC / PM / SOS: up to BEL or ST (ESC \)
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while let Some(d) = it.next() {
                        if d == '\x07' {
                            break;
                        }
                        if d == '\x1b' && it.peek() == Some(&'\\') {
                            it.next();
                            break;
                        }
                    }
                }
                // Charset selection and similar two-byte forms take one more char.
                Some('(' | ')' | '*' | '+' | '#' | '%') => {
                    it.next();
                }
                _ => {}
            },
            '\r' => {
                if it.peek() != Some(&'\n') {
                    // A lone CR rewinds the line; keep the line break semantics simple.
                    out.push('\n');
                }
            }
            '\x07' | '\x08' | '\x0e' | '\x0f' => {}
            _ => out.push(c),
        }
    }
    out
}

/// Supplementary heuristic: does this last output line look like a question waiting for an
/// answer? Only used after the output has gone quiet, and always labelled as a heuristic.
pub fn looks_like_prompt(line: &str) -> bool {
    let l = line.trim_end().to_ascii_lowercase();
    const ENDINGS: [&str; 8] = [
        "(y/n)",
        "[y/n]",
        "(yes/no)",
        "[yes/no]",
        "?",
        "password:",
        "passphrase:",
        "(y/n)?",
    ];
    ENDINGS.iter().any(|e| l.ends_with(e))
        || l.contains("[y/n]")
        || l.contains("(y/n)")
        || l.contains("press enter")
}

/// Whether `data` is a terminal's answer to "where is the cursor?" (`ESC [ row ; column R`), alone
/// or among other answers.
pub fn reports_cursor(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    text.split("\x1b[").skip(1).any(|part| {
        let numbers = part.split_once('R').and_then(|(n, _)| n.split_once(';'));
        numbers.is_some_and(|(row, col)| {
            let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
            number(row) && number(col)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_report_is_told_from_typing() {
        assert!(reports_cursor(b"\x1b[1;1R"));
        assert!(reports_cursor(b"\x1b[?62;22c\x1b[12;80R"));
        assert!(!reports_cursor(b"echo R;1R\r"));
        assert!(!reports_cursor(b"\x1b[A"));
        assert!(!reports_cursor(b"\x1b[;R"));
    }

    #[test]
    fn strips_colour_osc_and_cursor_codes() {
        let raw = "\x1b]0;title\x07\x1b[1;32mok\x1b[0m done\r\n\x1b[?2004hnext";
        assert_eq!(strip_ansi(raw), "ok done\nnext");
    }

    #[test]
    fn cursor_forward_becomes_spaces() {
        // Claude Code style output: words separated only by `CSI n C`.
        assert_eq!(
            strip_ansi("Accessing\x1b[1Cworkspace:\x1b[3Cx\x1b[Cy"),
            "Accessing workspace:   x y"
        );
    }

    #[test]
    fn prompt_heuristic_matches_questions_only() {
        assert!(looks_like_prompt("Overwrite file? [y/N]"));
        assert!(looks_like_prompt("Continue (y/n)"));
        assert!(looks_like_prompt("[sudo] password:"));
        assert!(!looks_like_prompt("Compiling eak-core v0.1.4"));
        assert!(!looks_like_prompt("$ "));
    }
}
