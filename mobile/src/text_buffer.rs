//! Minimal caret text buffer for the IME editor/search/capture fields.
//! gpui-mobile delivers committed text fragments, `\x08` for backspace and
//! escape sequences for cursor keys (see its form example); composition is
//! the platform IME's job and arrives already committed.

#[derive(Debug, Clone, Default)]
pub struct TextBuffer {
    pub text: String,
    /// Caret as a byte index, always on a char boundary.
    pub cursor: usize,
}

impl TextBuffer {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.len();
        Self { text, cursor }
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    pub fn insert(&mut self, fragment: &str) {
        self.text.insert_str(self.cursor, fragment);
        self.cursor += fragment.len();
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = prev_boundary(&self.text, self.cursor);
        self.text.replace_range(prev..self.cursor, "");
        self.cursor = prev;
    }

    pub fn move_left(&mut self) {
        self.cursor = prev_boundary(&self.text, self.cursor);
    }

    pub fn move_right(&mut self) {
        self.cursor = next_boundary(&self.text, self.cursor);
    }

    pub fn move_home(&mut self) {
        self.cursor = self.text[..self.cursor]
            .rfind('\n')
            .map(|i| i + 1)
            .unwrap_or(0);
    }

    pub fn move_end(&mut self) {
        self.cursor = self.text[self.cursor..]
            .find('\n')
            .map(|i| self.cursor + i)
            .unwrap_or(self.text.len());
    }

    /// Apply one fragment from the gpui-mobile text callback.
    /// Returns true when the buffer changed.
    pub fn apply_fragment(&mut self, fragment: &str) -> bool {
        match fragment {
            "\x08" | "\x7f" => {
                self.backspace();
                true
            }
            "\x1b[D" => {
                self.move_left();
                false
            }
            "\x1b[C" => {
                self.move_right();
                false
            }
            "\x1b[H" => {
                self.move_home();
                false
            }
            "\x1b[F" => {
                self.move_end();
                false
            }
            "\r" => {
                self.insert("\n");
                true
            }
            other if !other.is_empty() => {
                self.insert(other);
                true
            }
            _ => false,
        }
    }

    /// Text with a visible caret, for painting the editor.
    pub fn with_caret(&self) -> String {
        let mut out = String::with_capacity(self.text.len() + 3);
        out.push_str(&self.text[..self.cursor]);
        out.push('▏');
        out.push_str(&self.text[self.cursor..]);
        out
    }
}

fn prev_boundary(text: &str, at: usize) -> usize {
    let mut i = at.saturating_sub(1);
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn next_boundary(text: &str, at: usize) -> usize {
    let mut i = (at + 1).min(text.len());
    while i < text.len() && !text.is_char_boundary(i) {
        i += 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_backspace_caret_unicode() {
        let mut b = TextBuffer::new("héllo");
        b.apply_fragment("\x1b[D"); // left, over 'o'
        b.insert("!");
        assert_eq!(b.text, "héll!o");
        b.apply_fragment("\x08");
        assert_eq!(b.text, "héllo");
        b.move_home();
        b.backspace(); // no-op at start
        assert_eq!(b.cursor, 0);
        assert_eq!(b.with_caret(), "▏héllo");
    }

    #[test]
    fn newline_and_line_motions() {
        let mut b = TextBuffer::default();
        b.apply_fragment("one");
        b.apply_fragment("\r");
        b.apply_fragment("two");
        assert_eq!(b.text, "one\ntwo");
        b.move_home();
        assert_eq!(b.cursor, 4);
        b.move_end();
        assert_eq!(b.cursor, 7);
    }
}
