//! One cached physical cursor and a single outer delimiter.
use crate::tree::Span;
use crate::{PREPARATION_CHUNK_BYTES, PreparationError, RunControl};

#[derive(Clone)]
pub(crate) struct PhysicalLine {
    pub(crate) content: Span,
    pub(crate) end: usize,
}
pub(crate) struct PhysicalCursor<'a> {
    pub(crate) input: &'a [u8],
    pub(crate) offset: usize,
    current: Option<PhysicalLine>,
    following: Option<PhysicalLine>,
}
impl<'a> PhysicalCursor<'a> {
    pub(crate) fn new(input: &'a [u8]) -> Self {
        Self {
            input,
            offset: 0,
            current: None,
            following: None,
        }
    }
    fn line(
        &self,
        start: usize,
        control: &RunControl,
    ) -> Result<Option<PhysicalLine>, PreparationError> {
        if start == self.input.len() {
            return Ok(None);
        }
        let mut scanned = start;
        for chunk in self.input[start..].chunks(PREPARATION_CHUNK_BYTES) {
            control.checkpoint()?;
            if let Some(offset) = memchr::memchr2(b'\r', b'\n', chunk) {
                #[cfg(test)]
                crate::work_bounds::record(
                    crate::work_bounds::Work::Physical,
                    offset + 1,
                    control,
                )?;
                let end = scanned + offset;
                let width = if self.input[end..].starts_with(b"\r\n") {
                    2
                } else {
                    1
                };
                return Ok(Some(PhysicalLine {
                    content: start..end,
                    end: end + width,
                }));
            }
            #[cfg(test)]
            crate::work_bounds::record(crate::work_bounds::Work::Physical, chunk.len(), control)?;
            scanned += chunk.len();
        }
        Ok(Some(PhysicalLine {
            content: start..self.input.len(),
            end: self.input.len(),
        }))
    }
    /// Advance over payload without building a descriptor for each ordinary line.
    /// Search windows overlap just enough to catch a prefix split at a boundary.
    pub(crate) fn seek_delimiter_line(
        &mut self,
        prefix: &[u8],
        control: &RunControl,
    ) -> Result<bool, PreparationError> {
        let start = self.offset;
        let length = self.input.len();
        let finder = memchr::memmem::Finder::new(prefix);
        for base in (start..length).step_by(PREPARATION_CHUNK_BYTES) {
            control.checkpoint()?;
            let candidates = PREPARATION_CHUNK_BYTES.min(length - base);
            let stop = (base + candidates + prefix.len() - 1).min(length);
            let found = finder
                .find_iter(&self.input[base..stop])
                .take_while(|&offset| offset < candidates)
                .find(|&offset| {
                    let position = base + offset;
                    position == start || matches!(self.input[position - 1], b'\r' | b'\n')
                });
            #[cfg(test)]
            crate::work_bounds::record(
                crate::work_bounds::Work::Physical,
                found.map_or(candidates, |offset| (offset + prefix.len()).min(candidates)),
                control,
            )?;
            if let Some(offset) = found {
                self.seek(base + offset);
                return Ok(true);
            }
        }
        self.seek(length);
        Ok(false)
    }

    pub(crate) fn seek(&mut self, offset: usize) {
        self.offset = offset;
        self.current = None;
        self.following = None;
    }

    pub(crate) fn peek(
        &mut self,
        control: &RunControl,
    ) -> Result<Option<PhysicalLine>, PreparationError> {
        if self.current.is_none() {
            self.current = self.line(self.offset, control)?;
        }
        Ok(self.current.clone())
    }
    pub(crate) fn peek_following(
        &mut self,
        control: &RunControl,
    ) -> Result<Option<PhysicalLine>, PreparationError> {
        let Some(current) = self.peek(control)? else {
            return Ok(None);
        };
        if self.following.is_none() {
            self.following = self.line(current.end, control)?;
        }
        Ok(self.following.clone())
    }
    pub(crate) fn skip_bom(&mut self) {
        if self.input[self.offset..].starts_with(b"\xef\xbb\xbf") {
            self.offset += 3;
            self.current = None;
            self.following = None;
        }
    }
    pub(crate) fn consume(&mut self) {
        if let Some(current) = self.current.take() {
            self.offset = current.end;
            self.current = self.following.take();
        }
    }
}

pub(crate) fn field_colon(
    bytes: &[u8],
    control: &RunControl,
) -> Result<Option<usize>, PreparationError> {
    let mut offset = 0;
    for chunk in bytes.chunks(PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        for (visited, byte) in chunk.iter().enumerate() {
            if *byte == b':' {
                #[cfg(test)]
                crate::work_bounds::record(
                    crate::work_bounds::Work::Classification,
                    visited + 1,
                    control,
                )?;
                return Ok((offset > 0).then_some(offset));
            }
            if !matches!(byte, 0x21..=0x39 | 0x3b..=0x7e) {
                #[cfg(test)]
                crate::work_bounds::record(
                    crate::work_bounds::Work::Classification,
                    visited + 1,
                    control,
                )?;
                return Ok(None);
            }
            let _ = visited;
            offset += 1;
        }
        #[cfg(test)]
        crate::work_bounds::record(
            crate::work_bounds::Work::Classification,
            chunk.len(),
            control,
        )?;
    }
    Ok(None)
}

pub(crate) fn match_boundary(
    line: &[u8],
    boundary: &[u8],
    control: &RunControl,
) -> Result<Option<bool>, PreparationError> {
    let Some(tail) = line
        .strip_prefix(b"--")
        .and_then(|line| line.strip_prefix(boundary))
    else {
        return Ok(None);
    };
    let (closing, padding) = tail
        .strip_prefix(b"--")
        .map_or((false, tail), |tail| (true, tail));
    for chunk in padding.chunks(PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        #[cfg(test)]
        crate::work_bounds::record(crate::work_bounds::Work::Padding, chunk.len(), control)?;
        if chunk.iter().any(|byte| !matches!(byte, b' ' | b'\t')) {
            return Ok(None);
        }
    }
    Ok(Some(closing))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work_bounds::{Stage, Work, measured};

    #[test]
    fn scan_work_counts_the_stop_byte_in_each_visited_span() {
        let control = RunControl::default();
        let cursor = PhysicalCursor::new(b"abcd\r\n");
        cursor.line(0, &control).unwrap();
        assert_eq!(measured().bytes[&(Stage::SourceParse, Work::Physical)], 5);
        assert_eq!(field_colon(b"abcd:value", &control).unwrap(), Some(4));
        assert_eq!(
            measured().bytes[&(Stage::SourceParse, Work::Classification)],
            5
        );
        assert_eq!(field_colon(b"abcd value", &control).unwrap(), None);
        assert_eq!(
            measured().bytes[&(Stage::SourceParse, Work::Classification)],
            10
        );
        match_boundary(b"--abcd  ", b"abcd", &control).unwrap();
        assert_eq!(measured().bytes[&(Stage::SourceParse, Work::Padding)], 2);
    }

    #[test]
    fn field_delimiter_requires_nonempty_printable_ascii_name() {
        let control = RunControl::default();
        for (input, expected) in [
            (b":value".as_slice(), None),
            (b"name", None),
            (b"a b:value", None),
            (b"a\x7f:value", None),
            (b"a\xff:value", None),
            (b"!:value", Some(1)),
            (b"X~:value", Some(2)),
            (b"date:12:34", Some(4)),
        ] {
            assert_eq!(field_colon(input, &control).unwrap(), expected, "{input:?}");
        }
    }

    #[test]
    fn boundary_requires_exact_spelling_and_optional_padding() {
        let control = RunControl::default();
        for (line, expected) in [
            (b"--A".as_slice(), Some(false)),
            (b"--A \t", Some(false)),
            (b"--A-- \t", Some(true)),
            (b"--AX", None),
            (b"xx--A", None),
            (b"--A----", None),
        ] {
            assert_eq!(match_boundary(line, b"A", &control).unwrap(), expected);
        }
    }
    #[test]
    fn delimiter_seek_crosses_search_windows_and_starts_only_at_physical_lines() {
        let control = RunControl::default();
        for start in [64 * 1024 - 1, 64 * 1024, 64 * 1024 + 1] {
            let mut input = b"before--boundary\r\n".to_vec();
            input.resize(start - 2, b'x');
            input.extend_from_slice(b"\r\n--boundary--\r\n");
            let mut cursor = PhysicalCursor::new(&input);
            assert!(cursor.seek_delimiter_line(b"--boundary", &control).unwrap());
            assert_eq!(cursor.offset, start);
            assert_eq!(
                cursor.peek(&control).unwrap().unwrap().content,
                start..start + 12
            );
            cursor.consume();
            assert!(!cursor.seek_delimiter_line(b"--boundary", &control).unwrap());
        }
    }

    #[test]
    fn line_end_advances_across_empty_lines_and_stops_at_unterminated_eof() {
        let control = RunControl::default();
        let mut cursor = PhysicalCursor::new(b"\r\n\n\rX");
        for (content, end) in [(0..0, 2), (2..2, 3), (3..3, 4), (4..5, 5)] {
            let line = cursor.peek(&control).unwrap().unwrap();
            assert_eq!(line.content, content);
            assert_eq!(line.end, end);
            cursor.consume();
        }
        assert!(cursor.peek(&control).unwrap().is_none());
        for size in [64 * 1024 - 1, 64 * 1024 + 3] {
            let mut input = vec![b'x'; size];
            input.extend_from_slice(b"\r\nZ");
            let mut cursor = PhysicalCursor::new(&input);
            let line = cursor.peek(&control).unwrap().unwrap();
            assert_eq!(line.content, 0..size);
            assert_eq!(line.end, size + 2);
            cursor.consume();
            let tail = cursor.peek(&control).unwrap().unwrap();
            assert_eq!(tail.content, size + 2..size + 3);
            assert_eq!(tail.end, size + 3);
            cursor.consume();
            assert!(cursor.peek(&control).unwrap().is_none());
        }
    }
}
