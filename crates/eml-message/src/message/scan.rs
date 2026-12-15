//! One cached physical cursor and stack-scoped active-boundary trie.
use super::{Span, malformed};
use crate::{PREPARATION_CHUNK_BYTES, PreparationError, RunControl};
use std::collections::BTreeMap;
#[derive(Clone)]
pub(super) struct PhysicalLine {
    pub(super) content: Span,
    pub(super) end: usize,
}
pub(super) struct PhysicalCursor<'a> {
    pub(super) input: &'a [u8],
    pub(super) offset: usize,
    current: Option<PhysicalLine>,
    following: Option<PhysicalLine>,
}
impl<'a> PhysicalCursor<'a> {
    pub(super) fn new(input: &'a [u8]) -> Self {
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
    pub(super) fn peek(
        &mut self,
        control: &RunControl,
    ) -> Result<Option<PhysicalLine>, PreparationError> {
        if self.current.is_none() {
            self.current = self.line(self.offset, control)?;
        }
        Ok(self.current.clone())
    }
    pub(super) fn peek_following(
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
    pub(super) fn skip_bom(&mut self) {
        if self.input[self.offset..].starts_with(b"\xef\xbb\xbf") {
            self.offset += 3;
            self.current = None;
            self.following = None;
        }
    }
    pub(super) fn consume(&mut self) {
        if let Some(current) = self.current.take() {
            self.offset = current.end;
            self.current = self.following.take();
        }
    }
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
        ActiveBoundaries::new()
            .matches(b"--abcd  ", &control)
            .unwrap();
        assert_eq!(measured().bytes[&(Stage::SourceParse, Work::Padding)], 3);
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
    fn active_boundary_prefixes_respect_padding_closure_and_scope() {
        let control = RunControl::default();
        let mut active = ActiveBoundaries::new();
        let outer = active.register(b"A", 3).unwrap();
        let inner = active.register(b"A--", 7).unwrap();
        assert!(active.register(b"A", 8).is_err());
        for (line, expected) in [
            (b"--A".as_slice(), Some((3, false))),
            (b"--A \t", Some((3, false))),
            (b"--AX", None),
            (b"xx--A", None),
            (b"--A-- \t", Some((3, true))),
            (b"--A----", Some((7, true))),
            (b"--A----x", None),
        ] {
            assert_eq!(
                active.matches(line, &control).unwrap(),
                expected,
                "{line:?}"
            );
        }
        active.unregister(inner);
        assert_eq!(active.matches(b"--A----", &control).unwrap(), None);
        assert_eq!(active.matches(b"--A--", &control).unwrap(), Some((3, true)));
        active.unregister(outer);
        assert_eq!(active.matches(b"--A", &control).unwrap(), None);

        // The longer spelling belongs to the outer frame even when its trie
        // match follows a valid closing delimiter for an inner frame.
        active.register(b"A--", 3).unwrap();
        active.register(b"A", 7).unwrap();
        assert_eq!(
            active.matches(b"--A--", &control).unwrap(),
            Some((3, false))
        );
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
pub(super) fn field_colon(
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
#[derive(Default)]
struct TrieNode {
    edges: BTreeMap<u8, usize>,
    owner: Option<usize>,
}
pub(super) struct Registration {
    mark: usize,
    link: Option<(usize, u8)>,
    terminal: usize,
}
pub(super) struct ActiveBoundaries {
    nodes: Vec<TrieNode>,
}
impl ActiveBoundaries {
    pub(super) fn new() -> Self {
        Self {
            nodes: vec![TrieNode::default()],
        }
    }
    pub(super) fn register(
        &mut self,
        boundary: &[u8],
        owner: usize,
    ) -> Result<Registration, PreparationError> {
        let mark = self.nodes.len();
        let mut link = None;
        let mut node = 0;
        for byte in boundary {
            node = match self.nodes[node].edges.get(byte).copied() {
                Some(next) => next,
                None => {
                    let next = self.nodes.len();
                    self.nodes.push(TrieNode::default());
                    self.nodes[node].edges.insert(*byte, next);
                    if link.is_none() {
                        link = Some((node, *byte));
                    }
                    next
                }
            };
        }
        if self.nodes[node].owner.is_some() {
            return Err(malformed("Duplicate active multipart boundary"));
        }
        self.nodes[node].owner = Some(owner);
        Ok(Registration {
            mark,
            link,
            terminal: node,
        })
    }
    pub(super) fn unregister(&mut self, registration: Registration) {
        self.nodes[registration.terminal].owner = None;
        if let Some((parent, byte)) = registration.link {
            self.nodes[parent].edges.remove(&byte);
        }
        self.nodes.truncate(registration.mark);
    }
    pub(super) fn matches(
        &self,
        bytes: &[u8],
        control: &RunControl,
    ) -> Result<Option<(usize, bool)>, PreparationError> {
        let Some(bytes) = bytes.strip_prefix(b"--") else {
            return Ok(None);
        };
        let mut padding = bytes.len();
        'padding: for chunk in bytes.rchunks(PREPARATION_CHUNK_BYTES) {
            control.checkpoint()?;
            for (visited, byte) in chunk.iter().rev().enumerate() {
                if !matches!(byte, b' ' | b'\t') {
                    #[cfg(test)]
                    crate::work_bounds::record(
                        crate::work_bounds::Work::Padding,
                        visited + 1,
                        control,
                    )?;
                    break 'padding;
                }
                let _ = visited;
                padding -= 1;
            }
            #[cfg(test)]
            crate::work_bounds::record(crate::work_bounds::Work::Padding, chunk.len(), control)?;
        }
        let mut node = 0;
        let mut found: Option<(usize, bool)> = None;
        for (offset, byte) in bytes.iter().take(200).enumerate() {
            let Some(next) = self.nodes[node].edges.get(byte) else {
                break;
            };
            node = *next;
            if let Some(owner) = self.nodes[node].owner {
                let end = offset + 1;
                let closing = bytes.get(end..end + 2) == Some(b"--") && end + 2 >= padding;
                if (end >= padding || closing) && found.is_none_or(|(previous, _)| owner < previous)
                {
                    found = Some((owner, closing));
                }
            }
        }
        Ok(found)
    }
}
