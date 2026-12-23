//! Server-sent events, split at line feeds only. Dictated text may contain U+2028, U+2029 or U+0085, which many line
//! readers also take for the end of a line; that would cut the JSON in half.

#[derive(Default)]
pub(crate) struct Lines {
    waiting: Vec<u8>,
}

impl Lines {
    /// The data of every event line completed by `bytes`.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Vec<u8>> {
        let mut found = Vec::new();
        for &byte in bytes {
            if byte == b'\n' {
                found.extend(data(&std::mem::take(&mut self.waiting)));
            } else {
                self.waiting.push(byte);
            }
        }
        found
    }

    /// The last line may come without a line feed.
    pub fn finish(self) -> Option<Vec<u8>> {
        data(&self.waiting)
    }
}

fn data(line: &[u8]) -> Option<Vec<u8>> {
    let data = line.strip_prefix(b"data:")?.trim_ascii();
    (!data.is_empty()).then(|| data.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_line_feed_ends_a_line() {
        let text = "data: {\"t\":\"a\u{2028}b\u{2029}c\u{85}d\"}\r\n\r\n: comment\ndata:{\"t\":2}";
        let mut lines = Lines::default();
        let mut found = Vec::new();
        // One byte at a time, so letters are split too.
        for byte in text.as_bytes() {
            found.extend(lines.push(&[*byte]));
        }
        found.extend(lines.finish());
        assert_eq!(found, ["{\"t\":\"a\u{2028}b\u{2029}c\u{85}d\"}".as_bytes(), b"{\"t\":2}"]);
    }
}
