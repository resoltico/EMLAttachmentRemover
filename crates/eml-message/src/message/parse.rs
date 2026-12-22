//! Root admission and scanning of the direct mixed entities only.
use super::scan::{PhysicalCursor, PhysicalLine, field_colon, match_boundary};
use super::{
    Child, Field, Message, Mixed, Node, Span, limit, located, malformed, previous_terminator,
};
use crate::{PreparationError, Refusal, RunControl, grammar};

struct Parser<'a, 'c> {
    input: &'a [u8],
    cursor: PhysicalCursor<'a>,
    boundary: Option<Vec<u8>>,
    control: &'c RunControl,
    parts: usize,
    fields: usize,
    header_bytes: usize,
    parameters: usize,
}

impl Parser<'_, '_> {
    fn delimiter(&self, line: &PhysicalLine) -> Result<Option<bool>, PreparationError> {
        match &self.boundary {
            Some(boundary) => {
                match_boundary(&self.input[line.content.clone()], boundary, self.control)
            }
            None => Ok(None),
        }
    }
    fn headers(
        &mut self,
        start: usize,
        root: bool,
    ) -> Result<(Vec<Field>, bool, Span), PreparationError> {
        let mut envelope = start..start;
        if root {
            self.cursor.skip_bom();
            envelope.end = self.cursor.offset;
        }
        if root
            && let Some(first) = self.cursor.peek(self.control)?
            && self.input[first.content.clone()].starts_with(b"From ")
            && let Some(next) = self.cursor.peek_following(self.control)?
            && field_colon(&self.input[next.content], self.control)?.is_some()
        {
            envelope.end = first.end;
            self.cursor.consume();
        }

        let mut fields: Vec<Field> = Vec::new();
        let mut bytes_used = 0usize;
        let mut line_number = 0;
        while let Some(current) = self.cursor.peek(self.control)? {
            self.control.checkpoint()?;
            line_number += 1;
            if self.delimiter(&current)?.is_some() {
                break;
            }
            let bytes = &self.input[current.content.clone()];
            if bytes.is_empty() {
                self.cursor.consume();
                return Ok((fields, true, envelope));
            }
            let end = current.end;
            let continuation = matches!(bytes.first(), Some(b' ' | b'\t'));
            let colon = field_colon(bytes, self.control)?;
            if fields.is_empty() && !continuation && colon.is_none() {
                return Ok((fields, false, envelope));
            }
            let charge = end.checked_sub(current.content.start).ok_or_else(limit)?;
            bytes_used = bytes_used.checked_add(charge).ok_or_else(limit)?;
            self.header_bytes = self.header_bytes.checked_add(charge).ok_or_else(limit)?;
            if bytes_used > 1024 * 1024 || self.header_bytes > 8 * 1024 * 1024 {
                return Err(limit());
            }
            if continuation {
                let previous = fields.last_mut().ok_or_else(|| {
                    if root {
                        crate::error(Refusal::NotEmail, "Orphan MIME header continuation")
                    } else {
                        malformed("Orphan MIME header continuation")
                    }
                })?;
                previous.value.extend_from_slice(bytes);
                previous.span.end = end;
            } else {
                let colon = colon.ok_or_else(|| {
                    crate::error(
                        Refusal::HeaderSyntax { line: line_number },
                        "Invalid line after MIME headers began",
                    )
                })?;
                if fields.len() >= 4096 || self.fields >= 65_536 {
                    return Err(limit());
                }
                self.fields += 1;
                fields.push(Field {
                    name: String::from_utf8(bytes[..colon].to_ascii_lowercase())
                        .map_err(|_| malformed("Invalid header name"))?,
                    value: bytes[colon + 1..].to_vec(),
                    span: current.content.start..end,
                });
            }
            self.cursor.consume();
        }
        Ok((fields, false, envelope))
    }
    fn shallow(
        &mut self,

        source_section: Option<String>,
        root: bool,
    ) -> Result<Node, PreparationError> {
        let location = source_section.clone();
        let result = (|| {
            self.control.checkpoint()?;
            if self.parts >= crate::MAX_MESSAGE_PARTS {
                return Err(limit());
            }
            #[cfg(test)]
            crate::work_bounds::record(crate::work_bounds::Work::Node, 1, self.control)?;
            let start = self.cursor.offset;
            let (fields, separator, envelope) = self
                .headers(start, root)
                .map_err(|e| located(e, source_section.clone()))?;
            // A message root must establish header syntax. Ordinary MIME parts
            // can omit fields; their default media type comes from the container.
            if root && fields.is_empty() {
                return Err(crate::error(
                    Refusal::NotEmail,
                    "Message root has no valid header fields",
                ));
            }
            let unique = |name: &str| -> Result<Option<&Field>, PreparationError> {
                let mut values = fields.iter().filter(|field| field.name == name);
                let first = values.next();
                if values.next().is_some() {
                    return Err(malformed("Duplicate MIME control field"));
                }
                Ok(first)
            };
            let content_type = match unique("content-type")? {
                Some(field) => grammar::structured(&field.value, true, &mut self.parameters)?,
                None => grammar::Structured {
                    primary: "text/plain".into(),
                    parameters: Vec::new(),
                },
            };
            let disposition = unique("content-disposition")?
                .map(|field| grammar::structured(&field.value, false, &mut self.parameters))
                .transpose()?;
            self.control.checkpoint()?;
            if !root
                && let Some(field) = &disposition
                && field.primary == "attachment"
            {
                grammar::validate_attachment(field)?;
            }
            let filename = grammar::display_name(disposition.as_ref(), &content_type)?;
            self.control.checkpoint()?;
            self.parts += 1;
            Ok(Node {
                span: start..self.input.len(),

                separated: separator,
                envelope,
                fields,
                media: content_type.primary.clone(),
                disposition: disposition.map(|field| field.primary),
                filename,

                content_type,
            })
        })();
        result.map_err(|e| located(e, location))
    }

    fn scan(&mut self, mailbox: bool) -> Result<Option<(PhysicalLine, bool)>, PreparationError> {
        let prefix = self
            .boundary
            .as_ref()
            .filter(|_| !mailbox)
            .map(|boundary| [b"--".as_slice(), boundary].concat());
        loop {
            if let Some(prefix) = &prefix
                && !self.cursor.seek_delimiter_line(prefix, self.control)?
            {
                return Ok(None);
            }
            let Some(line) = self.cursor.peek(self.control)? else {
                return Ok(None);
            };
            self.control.checkpoint()?;
            if mailbox && self.input[line.content.clone()].starts_with(b"From ") {
                let start = line.content.start;
                let previous = previous_terminator(self.input, start, 0);
                if previous != start
                    && previous_terminator(self.input, previous, 0) != previous
                    && let Some(next) = self.cursor.peek_following(self.control)?
                    && field_colon(&self.input[next.content], self.control)?.is_some()
                {
                    return Err(crate::error(
                        Refusal::MailboxFile,
                        "Input contains several mailbox messages",
                    ));
                }
            }
            let delimiter = self.delimiter(&line)?;
            self.cursor.consume();
            if let Some(closing) = delimiter {
                return Ok(Some((line, closing)));
            }
        }
    }

    fn mixed(&mut self, root: &Node, mailbox: bool) -> Result<Mixed, PreparationError> {
        if !root.separated {
            return Err(malformed("Mixed root has no header separator"));
        }
        let boundary = grammar::parameter_value(&root.content_type.parameters, b"boundary", true)?
            .ok_or_else(|| malformed("Mixed root has no boundary"))?
            .bytes;
        if !(1..=70).contains(&boundary.len())
            || boundary.ends_with(b" ")
            || !boundary
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(byte))
        {
            return Err(malformed("Multipart boundary is invalid"));
        }
        let mut encodings = root
            .fields
            .iter()
            .filter(|field| field.name == "content-transfer-encoding");
        if let Some(field) = encodings.next()
            && (encodings.next().is_some()
                || !matches!(
                    grammar::transfer(&field.value)?.as_str(),
                    "7bit" | "8bit" | "binary"
                ))
        {
            return Err(malformed(
                "Mixed root has an ambiguous or encoded transfer encoding",
            ));
        }
        self.boundary = Some(boundary);
        let Some((mut opening, false)) = self.scan(mailbox)? else {
            return Err(malformed("Multipart lacks an opening delimiter"));
        };
        let prefix_end = opening.content.start;
        let mut children = Vec::new();
        loop {
            let section = (children.len() + 1).to_string();
            let mut node = self.shallow(Some(section.clone()), false)?;
            let Some((next, closing)) = self.scan(mailbox)? else {
                return Err(located(
                    malformed("Multipart lacks a closing delimiter"),
                    Some(section),
                ));
            };
            if !node.separated && node.span.start != next.content.start {
                return Err(located(
                    malformed("Direct entity has no header separator"),
                    Some(section),
                ));
            }
            node.span.end = previous_terminator(self.input, next.content.start, node.span.start);
            children.push(Child {
                node,
                opening: opening.content.start..opening.end,
                next_delimiter: next.content.start,
            });
            if closing {
                self.boundary = None;
                if mailbox {
                    self.scan(true)?;
                }
                return Ok(Mixed {
                    children,
                    prefix_end,
                    closing: next.content.start..next.end,
                });
            }
            opening = next;
        }
    }
}

pub(crate) fn parse<'a>(
    input: &'a [u8],
    control: &RunControl,
) -> Result<Message<'a>, PreparationError> {
    let mut parser = Parser {
        input,
        cursor: PhysicalCursor::new(input),
        boundary: None,
        control,
        parts: 0,
        fields: 0,
        header_bytes: 0,
        parameters: 0,
    };
    let root = parser.shallow(None, true)?;
    let prefix = &input[root.envelope.clone()];
    let mailbox = prefix
        .strip_prefix(b"\xef\xbb\xbf")
        .unwrap_or(prefix)
        .starts_with(b"From ");
    let mixed = if root.media == "multipart/mixed" {
        Some(parser.mixed(&root, mailbox)?)
    } else {
        if mailbox {
            parser.scan(true)?;
        }
        None
    };
    Ok(Message { input, root, mixed })
}
