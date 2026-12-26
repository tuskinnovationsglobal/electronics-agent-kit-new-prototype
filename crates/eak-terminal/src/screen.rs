//! A small model of a terminal screen: enough of the escape codes that shells, ConPTY and
//! full-screen programs use to know what a person would see. `strip_ansi` only deletes codes, so a
//! program that redraws its screen in place reads as every frame it ever drew; here a redraw
//! replaces what it covers. Lines that scroll off the top are kept in order.
//!
//! Limits: the whole output is replayed at the size the terminal has now, so text printed before
//! a resize may wrap in another place; colours and styles are dropped.

const TAB: usize = 8;

pub(crate) struct Screen {
    cols: usize,
    grid: Vec<Vec<char>>,
    row: usize,
    col: usize,
    /// The last column was just written: the next character starts a new line.
    wrap: bool,
    saved: (usize, usize),
    /// Scroll region, inclusive.
    top: usize,
    bottom: usize,
    /// The main screen, while the alternate one is shown.
    main: Option<(Vec<Vec<char>>, usize, usize)>,
    history: Vec<String>,
    /// The program asked for pasted text to be marked (`?2004`).
    pub(crate) paste: bool,
}

/// Cells a character takes: 0 for marks that join the one before.
fn width(c: char) -> usize {
    match u32::from(c) {
        0x300..=0x36F | 0x200B..=0x200F | 0xFE00..=0xFE0F => 0,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// The text of a row; the second cell of a wide character holds NUL.
fn text(row: &[char]) -> String {
    let s: String = row.iter().filter(|c| **c != '\0').collect();
    s.trim_end().to_string()
}

impl Screen {
    pub(crate) fn new(rows: usize, cols: usize) -> Screen {
        let (rows, cols) = (rows.max(2), cols.max(2));
        Screen {
            cols,
            grid: vec![vec![' '; cols]; rows],
            row: 0,
            col: 0,
            wrap: false,
            saved: (0, 0),
            top: 0,
            bottom: rows - 1,
            main: None,
            history: Vec::new(),
            paste: false,
        }
    }

    /// Cursor position as a terminal reports it: row and column from 1.
    pub(crate) fn cursor(&self) -> (usize, usize) {
        (self.row + 1, self.col + 1)
    }

    /// What scrolled away and what is on the screen, without trailing blank lines.
    pub(crate) fn lines(&self) -> Vec<String> {
        let mut out = self.history.clone();
        out.extend(self.grid.iter().map(|r| text(r)));
        while out.last().is_some_and(String::is_empty) {
            out.pop();
        }
        out
    }

    pub(crate) fn feed(&mut self, s: &str) {
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            match c {
                '\x1b' => match it.next() {
                    Some('[') => {
                        let mut params = String::new();
                        for d in it.by_ref() {
                            if ('@'..='~').contains(&d) {
                                self.csi(&params, d);
                                break;
                            }
                            params.push(d);
                        }
                    }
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
                    Some('(' | ')' | '*' | '+' | '#' | '%') => {
                        it.next();
                    }
                    Some('7') => self.saved = (self.row, self.col),
                    Some('8') => self.move_to(self.saved.0, self.saved.1),
                    Some('D') => self.line_feed(),
                    Some('E') => {
                        self.line_feed();
                        self.col = 0;
                    }
                    Some('M') => self.reverse_feed(),
                    Some('c') => {
                        let history = std::mem::take(&mut self.history);
                        *self = Screen::new(self.grid.len(), self.cols);
                        self.history = history;
                    }
                    _ => {}
                },
                '\r' => {
                    self.col = 0;
                    self.wrap = false;
                }
                '\n' | '\x0b' | '\x0c' => self.line_feed(),
                '\x08' => {
                    self.col = self.col.saturating_sub(1);
                    self.wrap = false;
                }
                '\t' => self.col = ((self.col / TAB + 1) * TAB).min(self.cols - 1),
                c if c.is_control() => {}
                c => self.put(c),
            }
        }
    }

    fn put(&mut self, c: char) {
        let w = width(c);
        if w == 0 {
            return;
        }
        if self.wrap || self.col + w > self.cols {
            self.col = 0;
            self.line_feed();
        }
        self.grid[self.row][self.col] = c;
        if w == 2 {
            self.grid[self.row][self.col + 1] = '\0';
        }
        self.wrap = self.col + w >= self.cols;
        self.col = (self.col + w).min(self.cols - 1);
    }

    fn move_to(&mut self, row: usize, col: usize) {
        self.row = row.min(self.grid.len() - 1);
        self.col = col.min(self.cols - 1);
        self.wrap = false;
    }

    fn line_feed(&mut self) {
        self.wrap = false;
        if self.row == self.bottom {
            self.scroll_up(1);
        } else if self.row + 1 < self.grid.len() {
            self.row += 1;
        }
    }

    fn reverse_feed(&mut self) {
        self.wrap = false;
        if self.row == self.top {
            self.insert_lines(self.top, 1);
        } else {
            self.row = self.row.saturating_sub(1);
        }
    }

    fn scroll_up(&mut self, n: usize) {
        for _ in 0..n.min(self.grid.len()) {
            let mut line = self.grid.remove(self.top);
            if self.top == 0 && self.main.is_none() {
                self.history.push(text(&line));
            }
            line.fill(' ');
            self.grid.insert(self.bottom, line);
        }
    }

    /// Blank lines at `at`; what they push past the scroll region is gone.
    fn insert_lines(&mut self, at: usize, n: usize) {
        for _ in 0..n.min(self.grid.len()) {
            let mut line = self.grid.remove(self.bottom);
            line.fill(' ');
            self.grid.insert(at, line);
        }
    }

    fn delete_lines(&mut self, at: usize, n: usize) {
        for _ in 0..n.min(self.grid.len()) {
            let mut line = self.grid.remove(at);
            line.fill(' ');
            self.grid.insert(self.bottom, line);
        }
    }

    fn csi(&mut self, params: &str, end: char) {
        if let Some(modes) = params.strip_prefix('?') {
            if matches!(end, 'h' | 'l') {
                for mode in modes.split(';') {
                    self.mode(mode, end == 'h');
                }
            }
            return;
        }
        if params.contains(|c: char| !c.is_ascii_digit() && c != ';' && c != ':') {
            return;
        }
        let p: Vec<usize> = params.split(';').map(|v| v.parse().unwrap_or(0)).collect();
        // Most codes read a missing or zero number as one.
        let n = |i: usize| p.get(i).copied().unwrap_or(0).max(1);
        let (row, col, cols) = (self.row, self.col, self.cols);
        match end {
            'A' => self.move_to(row.saturating_sub(n(0)), col),
            'B' | 'e' => self.move_to(row + n(0), col),
            'C' | 'a' => self.move_to(row, col + n(0)),
            'D' => self.move_to(row, col.saturating_sub(n(0))),
            'E' => self.move_to(row + n(0), 0),
            'F' => self.move_to(row.saturating_sub(n(0)), 0),
            'G' | '`' => self.move_to(row, n(0) - 1),
            'd' => self.move_to(n(0) - 1, col),
            'H' | 'f' => self.move_to(n(0) - 1, n(1) - 1),
            'J' => match p[0] {
                0 => {
                    self.grid[row][col..].fill(' ');
                    self.grid[row + 1..].iter_mut().for_each(|r| r.fill(' '));
                }
                1 => {
                    self.grid[..row].iter_mut().for_each(|r| r.fill(' '));
                    self.grid[row][..=col].fill(' ');
                }
                2 => self.grid.iter_mut().for_each(|r| r.fill(' ')),
                _ => self.history.clear(),
            },
            'K' => match p[0] {
                0 => self.grid[row][col..].fill(' '),
                1 => self.grid[row][..=col].fill(' '),
                _ => self.grid[row].fill(' '),
            },
            'L' if (self.top..=self.bottom).contains(&row) => self.insert_lines(row, n(0)),
            'M' if (self.top..=self.bottom).contains(&row) => self.delete_lines(row, n(0)),
            'P' => {
                let k = n(0).min(cols - col);
                self.grid[row][col..].rotate_left(k);
                self.grid[row][cols - k..].fill(' ');
            }
            '@' => {
                let k = n(0).min(cols - col);
                self.grid[row][col..].rotate_right(k);
                self.grid[row][col..col + k].fill(' ');
            }
            'X' => {
                let last = (col + n(0)).min(cols);
                self.grid[row][col..last].fill(' ');
            }
            'S' => self.scroll_up(n(0)),
            'T' => self.insert_lines(self.top, n(0)),
            'r' => {
                let last = self.grid.len();
                let bottom = match p.get(1) {
                    Some(b) if *b > 0 => (*b).min(last),
                    _ => last,
                };
                if n(0) < bottom {
                    self.top = n(0) - 1;
                    self.bottom = bottom - 1;
                    self.move_to(0, 0);
                }
            }
            's' => self.saved = (row, col),
            'u' => self.move_to(self.saved.0, self.saved.1),
            _ => {}
        }
    }

    fn mode(&mut self, mode: &str, on: bool) {
        match mode {
            "2004" => self.paste = on,
            "47" | "1047" | "1049" => {
                if !on {
                    if let Some((grid, row, col)) = self.main.take() {
                        self.grid = grid;
                        self.move_to(row, col);
                    }
                } else if self.main.is_none() {
                    let blank = vec![vec![' '; self.cols]; self.grid.len()];
                    let main = std::mem::replace(&mut self.grid, blank);
                    self.main = Some((main, self.row, self.col));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(rows: usize, cols: usize, s: &str) -> Vec<String> {
        let mut t = Screen::new(rows, cols);
        t.feed(s);
        t.lines()
    }

    #[test]
    fn a_redraw_in_place_replaces_the_frame_before_it() {
        // A spinner drawn three times, then the answer over it.
        let frames = "ask\r\n* one\x1b[1G\x1b[2K* two\r\x1b[K* three\r\x1b[2Kanswer\r\n";
        assert_eq!(shown(5, 40, frames), ["ask", "answer"]);
        // A two-line box moved up and drawn again.
        let boxed = "a1\r\nb1\r\n\x1b[2Aa2\r\nb2\r\n";
        assert_eq!(shown(5, 40, boxed), ["a2", "b2"]);
    }

    #[test]
    fn lines_that_scroll_away_are_kept_in_order() {
        assert_eq!(shown(2, 10, "1\r\n2\r\n3\r\n4"), ["1", "2", "3", "4"]);
        assert_eq!(shown(3, 4, "abcdefg"), ["abcd", "efg"]);
    }

    #[test]
    fn the_alternate_screen_gives_the_main_one_back() {
        assert_eq!(shown(4, 20, "main\r\n\x1b[?1049h\x1b[Hfull"), ["full"]);
        let back = "main\r\n\x1b[?1049hfull\x1b[?1049lnext";
        assert_eq!(shown(4, 20, back), ["main", "next"]);
    }

    #[test]
    fn cursor_paste_mode_and_wide_characters() {
        let mut t = Screen::new(10, 20);
        t.feed("\x1b[?2004h\x1b[3;5Hx\u{4f60}\x1b]0;title\x07");
        assert_eq!(t.cursor(), (3, 8));
        assert!(t.paste);
        assert_eq!(t.lines()[2], "    x\u{4f60}");
        t.feed("\x1b[?2004l");
        assert!(!t.paste);
    }

    #[test]
    fn odd_codes_never_move_outside_the_screen() {
        let mut t = Screen::new(3, 10);
        t.feed(
            "\x1b[99;99Hz\x1b[99S\x1b[99T\x1b[99L\x1b[99M\x1b[5;2r\x1b[99P\x1b[99@\x1b[99X\x1b[",
        );
        t.feed("\x1b[2;3r\x1b[1;1H\x1bM\x1bD\x1b[1J\x1b[1K\x1b[3J\x1bc\x1b[?1049l");
        assert!(t.cursor().0 <= 3 && t.cursor().1 <= 10);
    }
}
