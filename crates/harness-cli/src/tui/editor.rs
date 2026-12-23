//! Multi-line prompt editor with history.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthChar;

#[derive(Default)]
pub struct Editor {
    buf: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    /// Position while browsing history, plus the draft that was being typed.
    browsing: Option<(usize, String)>,
}

impl Editor {
    pub fn text(&self) -> String {
        self.buf.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    pub fn set(&mut self, text: &str) {
        self.buf = text.chars().collect();
        self.cursor = self.buf.len();
    }

    pub fn clear(&mut self) {
        self.set("");
        self.browsing = None;
    }

    pub fn insert(&mut self, text: &str) {
        for c in text.chars().filter(|c| *c == '\n' || !c.is_control()) {
            self.buf.insert(self.cursor, c);
            self.cursor += 1;
        }
    }

    /// Take the buffer for submission. Secrets must pass `remember = false`.
    pub fn take(&mut self, remember: bool) -> String {
        let text = self.text();
        if remember && self.history.last() != Some(&text) {
            self.history.push(text.clone());
        }
        self.clear();
        text
    }

    fn line_start(&self) -> usize {
        self.buf[..self.cursor]
            .iter()
            .rposition(|&c| c == '\n')
            .map_or(0, |i| i + 1)
    }

    fn line_end(&self) -> usize {
        self.buf[self.cursor..]
            .iter()
            .position(|&c| c == '\n')
            .map_or(self.buf.len(), |i| self.cursor + i)
    }

    fn word_left(&self) -> usize {
        let mut i = self.cursor;
        while i > 0 && self.buf[i - 1].is_whitespace() {
            i -= 1;
        }
        while i > 0 && !self.buf[i - 1].is_whitespace() {
            i -= 1;
        }
        i
    }

    fn word_right(&self) -> usize {
        let mut i = self.cursor;
        while i < self.buf.len() && self.buf[i].is_whitespace() {
            i += 1;
        }
        while i < self.buf.len() && !self.buf[i].is_whitespace() {
            i += 1;
        }
        i
    }

    fn delete(&mut self, from: usize, to: usize) {
        self.buf.drain(from..to);
        self.cursor = from;
    }

    fn up(&mut self) {
        let start = self.line_start();
        if start > 0 {
            let col = self.cursor - start;
            self.cursor = start - 1;
            self.cursor = (self.line_start() + col).min(start - 1);
            return;
        }
        let next = match &self.browsing {
            Some((i, _)) => i.checked_sub(1),
            None => self.history.len().checked_sub(1),
        };
        if let Some(i) = next {
            let draft = match self.browsing.take() {
                Some((_, draft)) => draft,
                None => self.text(),
            };
            let entry = self.history[i].clone();
            self.set(&entry);
            self.browsing = Some((i, draft));
        }
    }

    fn down(&mut self) {
        let end = self.line_end();
        if end < self.buf.len() {
            let col = self.cursor - self.line_start();
            self.cursor = end + 1;
            self.cursor = (end + 1 + col).min(self.line_end());
            return;
        }
        if let Some((i, draft)) = self.browsing.take() {
            if let Some(entry) = self.history.get(i + 1).cloned() {
                self.set(&entry);
                self.browsing = Some((i + 1, draft));
            } else {
                self.set(&draft);
            }
        }
    }

    pub fn key(&mut self, key: KeyEvent) {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        match key.code {
            KeyCode::Char('a') if ctrl => self.cursor = self.line_start(),
            KeyCode::Char('e') if ctrl => self.cursor = self.line_end(),
            KeyCode::Char('u') if ctrl => self.delete(self.line_start(), self.cursor),
            KeyCode::Char('k') if ctrl => {
                let at = self.cursor;
                self.delete(at, self.line_end());
            }
            KeyCode::Char('w') if ctrl => self.delete(self.word_left(), self.cursor),
            KeyCode::Char('b') if alt => self.cursor = self.word_left(),
            KeyCode::Char('f') if alt => self.cursor = self.word_right(),
            KeyCode::Char('j') if ctrl => self.insert("\n"),
            KeyCode::Char(c) if !ctrl => self.insert(&c.to_string()),
            KeyCode::Backspace if alt => self.delete(self.word_left(), self.cursor),
            KeyCode::Backspace if self.cursor > 0 => self.delete(self.cursor - 1, self.cursor),
            KeyCode::Delete if self.cursor < self.buf.len() => {
                self.delete(self.cursor, self.cursor + 1)
            }
            KeyCode::Left if alt || ctrl => self.cursor = self.word_left(),
            KeyCode::Right if alt || ctrl => self.cursor = self.word_right(),
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.buf.len()),
            KeyCode::Home => self.cursor = self.line_start(),
            KeyCode::End => self.cursor = self.line_end(),
            KeyCode::Up => self.up(),
            KeyCode::Down => self.down(),
            _ => {}
        }
    }

    /// Hard-wrap into visual rows of `max` columns, masking characters from
    /// `mask_from` onwards. Returns the rows and the cursor's (row, column).
    pub fn layout(&self, max: usize, mask_from: Option<usize>) -> (Vec<String>, (usize, usize)) {
        let mut rows = vec![String::new()];
        let mut col = 0;
        let mut cursor = (0, 0);
        for (i, &c) in self.buf.iter().enumerate() {
            let shown = match mask_from {
                Some(from) if i >= from && c != '\n' => '•',
                _ => c,
            };
            let w = UnicodeWidthChar::width(shown).unwrap_or(0);
            if c != '\n' && col + w > max {
                rows.push(String::new());
                col = 0;
            }
            if i == self.cursor {
                cursor = (rows.len() - 1, col);
            }
            if c == '\n' {
                rows.push(String::new());
                col = 0;
            } else {
                rows.last_mut().expect("rows is never empty").push(shown);
                col += w;
            }
        }
        if self.cursor == self.buf.len() {
            if col >= max {
                rows.push(String::new());
                col = 0;
            }
            cursor = (rows.len() - 1, col);
        }
        (rows, cursor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(e: &mut Editor, code: KeyCode) {
        e.key(KeyEvent::new(code, KeyModifiers::NONE));
    }

    #[test]
    fn history_restores_draft_and_skips_secrets() {
        let mut e = Editor::default();
        e.set("first");
        e.take(true);
        e.set("/key sk-secret");
        e.take(false);
        e.set("draft");
        press(&mut e, KeyCode::Up);
        assert_eq!(e.text(), "first");
        press(&mut e, KeyCode::Down);
        assert_eq!(e.text(), "draft");
    }

    #[test]
    fn layout_wraps_masks_and_tracks_cursor() {
        let mut e = Editor::default();
        e.set("abcdef\ng");
        let (rows, cursor) = e.layout(4, None);
        assert_eq!(rows, ["abcd", "ef", "g"]);
        assert_eq!(cursor, (2, 1));
        e.set("/key sk");
        assert_eq!(e.layout(20, Some(5)).0, ["/key ••"]);
    }
}
