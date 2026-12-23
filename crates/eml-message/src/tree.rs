//! Iterative MIME framing. Each span indexes immutable source bytes.
use crate::{
    Filename, MimeBound, PreparationError, Refusal, RunControl, error, grammar,
    message::scan::{PhysicalCursor, PhysicalLine, field_colon, match_boundary},
};
use std::{collections::BTreeMap, ops::Range};

pub(crate) type Span = Range<usize>;

pub(crate) struct Field {
    pub(crate) name: String,
    pub(crate) value: Vec<u8>,
    pub(crate) span: Span,
}

pub(crate) struct Entity {
    pub(crate) span: Span,
    pub(crate) header: Span,
    pub(crate) payload: Span,
    pub(crate) envelope: Span,
    pub(crate) fields: Vec<Field>,
    pub(crate) media: String,
    pub(crate) disposition: Option<String>,
    pub(crate) filename: Option<Filename>,
    pub(crate) transfer: String,
    pub(crate) charset: Option<Vec<u8>>,
    pub(crate) content_id: Option<Vec<u8>>,
    pub(crate) content_location: Option<Vec<u8>>,
    pub(crate) related_start: Option<Vec<u8>>,
    pub(crate) section: String,
    pub(crate) parent: Option<usize>,
    pub(crate) opening: Option<Span>,
    pub(crate) end_delimiter: Option<usize>,
    pub(crate) body: Body,
    pub(crate) scope: usize,
    pub(crate) opaque: Option<OpaqueReason>,
    separated: bool,
    opaque_framing: Option<OpaqueFraming>,
}

impl Entity {
    pub(crate) fn attached(&self) -> bool {
        self.disposition
            .as_deref()
            .is_some_and(|disposition| disposition != "inline")
    }

    pub(crate) fn has_field(&self, name: &str) -> bool {
        self.fields.iter().any(|field| field.name == name)
    }

    pub(crate) fn framing(&self) -> Option<(&Span, &Span)> {
        if let Body::Multipart {
            preamble, epilogue, ..
        } = &self.body
        {
            return Some((preamble, epilogue));
        }
        let (preamble, epilogue) = self.opaque_framing.as_ref()?.spans.as_ref()?;
        Some((preamble, epilogue))
    }
}

struct OpaqueFraming {
    boundary: Vec<u8>,
    spans: Option<(Span, Span)>,
}

impl OpaqueFraming {
    fn scan(
        &mut self,
        input: &[u8],
        payload: &Span,
        control: &RunControl,
    ) -> Result<(), PreparationError> {
        let mut cursor = PhysicalCursor::new(&input[..payload.end]);
        cursor.seek(payload.start);
        let prefix = [b"--".as_slice(), &self.boundary].concat();
        let mut first = None;
        while cursor.seek_delimiter_line(&prefix, control)? {
            let Some(line) = cursor.peek(control)? else {
                break;
            };
            if let Some(closing) =
                match_boundary(&input[line.content.clone()], &self.boundary, control)?
            {
                if closing {
                    if let Some(first) = first {
                        self.spans = Some((payload.start..first, line.end..payload.end));
                    }
                    break;
                }
                first.get_or_insert(line.content.start);
            }
            cursor.consume();
        }
        Ok(())
    }
}

pub(crate) enum Body {
    Leaf,
    Multipart {
        boundary: Vec<u8>,
        preamble: Span,
        children: Vec<usize>,
        closing: Span,
        epilogue: Span,
    },
    Message {
        inner: usize,
    },
    Opaque,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum OpaqueReason {
    Signed,
    Encrypted,
    EncodedForward,
    AttachedMultipart,
}

pub(crate) struct Tree {
    pub(crate) nodes: Vec<Entity>,
}

impl Tree {
    pub(crate) fn removal_section(&self, id: usize) -> &str {
        match self.nodes[id].section.as_str() {
            "" => "1",
            path => path,
        }
    }
}

fn located(mut failure: PreparationError, section: &str) -> PreparationError {
    if let PreparationError::Refused {
        section: location, ..
    } = &mut failure
        && location.is_none()
        && !section.is_empty()
    {
        *location = Some(section.to_owned());
    }
    failure
}

fn malformed(detail: &'static str) -> PreparationError {
    error(Refusal::Malformed, detail)
}

fn previous_terminator(input: &[u8], end: usize, minimum: usize) -> usize {
    if end >= minimum + 2 && &input[end - 2..end] == b"\r\n" {
        end - 2
    } else if end > minimum && matches!(input[end - 1], b'\r' | b'\n') {
        end - 1
    } else {
        end
    }
}

pub(crate) fn trim_ascii(bytes: &[u8]) -> &[u8] {
    bytes.trim_ascii()
}

pub(crate) fn content_id(value: &[u8]) -> Vec<u8> {
    let mut result = Vec::new();
    let mut comments = 0usize;
    let mut escaped = false;
    for &byte in value {
        if std::mem::take(&mut escaped) {
            continue;
        }
        match byte {
            b'\\' if comments > 0 => escaped = true,
            b'(' => comments += 1,
            b')' if comments > 0 => comments -= 1,
            b' ' | b'\t' | b'\r' | b'\n' if comments == 0 => (),
            _ if comments == 0 => result.push(byte),
            _ => (),
        }
    }
    if comments != 0 {
        return value.trim_ascii().to_vec();
    }
    if result.starts_with(b"<") && result.ends_with(b">") {
        result.pop();
        result.remove(0);
    }
    result
}

fn identity_encoding(transfer: &str) -> bool {
    matches!(transfer, "7bit" | "8bit" | "binary")
}

fn valid_boundary(boundary: &[u8]) -> bool {
    (1..=70).contains(&boundary.len())
        && !boundary.ends_with(b" ")
        && boundary
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || b"'()+_,-./:=? ".contains(byte))
}

fn is_report_part(media: &str) -> bool {
    matches!(
        media,
        "message/delivery-status"
            | "message/global-delivery-status"
            | "message/disposition-notification"
            | "message/global-disposition-notification"
            | "text/rfc822-headers"
            | "message/global-headers"
    )
}

pub(crate) fn in_report(tree: &Tree, entity: &Entity) -> bool {
    entity.parent.is_some_and(|id| {
        tree.nodes[id].media == "multipart/report" && is_report_part(&entity.media)
    })
}

struct Parser<'a, 'c> {
    input: &'a [u8],
    cursor: PhysicalCursor<'a>,
    control: &'c RunControl,
    tree: Tree,
    stack: Vec<usize>,
    boundaries: BTreeMap<Vec<u8>, usize>,
    field_count: usize,
    header_bytes: usize,
    parameters: usize,
    mailbox: bool,
}

impl Parser<'_, '_> {
    fn delimiter(&self, line: &PhysicalLine) -> Result<Option<(usize, bool)>, PreparationError> {
        let bytes = &self.input[line.content.clone()];
        let Some(tail) = bytes.strip_prefix(b"--") else {
            return Ok(None);
        };
        // At most 70 boundary octets and two close-marker octets can precede
        // transport padding. The shared matcher checks the full padding span.
        let prefix = &tail[..tail.len().min(72)];
        let prefix = prefix.trim_ascii_end();
        let mut matched = None;
        for boundary in [Some(prefix), prefix.strip_suffix(b"--")]
            .into_iter()
            .flatten()
        {
            if let Some(&id) = self.boundaries.get(boundary)
                && let Some(closing) = match_boundary(bytes, boundary, self.control)?
            {
                if matched.is_some() {
                    return Err(malformed("Ambiguous nested multipart delimiter"));
                }
                matched = Some((id, closing));
            }
        }
        Ok(matched)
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
            let continuation = matches!(bytes.first(), Some(b' ' | b'\t'));
            let colon = field_colon(bytes, self.control)?;
            if fields.is_empty() && !continuation && colon.is_none() {
                return Ok((fields, false, envelope));
            }
            let charge = current.end - current.content.start;
            bytes_used += charge;
            self.header_bytes += charge;
            if bytes_used > MimeBound::HeaderBytes.max() {
                return Err(MimeBound::HeaderBytes.refused());
            }
            if self.header_bytes > MimeBound::TotalHeaderBytes.max() {
                return Err(MimeBound::TotalHeaderBytes.refused());
            }
            if continuation {
                let previous = fields.last_mut().ok_or_else(|| {
                    if root {
                        error(Refusal::NotEmail, "Orphan MIME header continuation")
                    } else {
                        malformed("Orphan MIME header continuation")
                    }
                })?;
                previous.value.extend_from_slice(bytes);
                previous.span.end = current.end;
            } else {
                let colon = colon.ok_or_else(|| {
                    error(
                        Refusal::HeaderSyntax { line: line_number },
                        "Invalid line after MIME headers began",
                    )
                })?;
                if fields.len() >= MimeBound::HeaderFields.max() {
                    return Err(MimeBound::HeaderFields.refused());
                }
                if self.field_count >= MimeBound::TotalHeaderFields.max() {
                    return Err(MimeBound::TotalHeaderFields.refused());
                }
                self.field_count += 1;
                fields.push(Field {
                    name: String::from_utf8(bytes[..colon].to_ascii_lowercase())
                        .map_err(|_| malformed("Invalid header name"))?,
                    value: bytes[colon + 1..].to_vec(),
                    span: current.content.start..current.end,
                });
            }
            self.cursor.consume();
        }
        Ok((fields, false, envelope))
    }

    fn parse_entity(
        &mut self,
        parent: Option<usize>,
        section: &str,
        opening: Option<Span>,
    ) -> Result<Entity, PreparationError> {
        self.control.checkpoint()?;
        if self.tree.nodes.len() >= MimeBound::Parts.max() {
            return Err(MimeBound::Parts.refused());
        }
        if self.stack.len() >= MimeBound::Nesting.max() {
            return Err(MimeBound::Nesting.refused());
        }
        #[cfg(test)]
        crate::work_bounds::record(crate::work_bounds::Work::Node, 1, self.control)?;

        let root = opening.is_none();
        let start = self.cursor.offset;
        let (fields, separated, envelope) = self.headers(start, root)?;
        let body_start = self.cursor.offset;
        if root && fields.is_empty() {
            return Err(error(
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
        let default = if opening.is_some()
            && parent.is_some_and(|id| self.tree.nodes[id].media == "multipart/digest")
        {
            "message/rfc822"
        } else {
            "text/plain"
        };
        let content_type = match unique("content-type")? {
            Some(field) => grammar::structured(&field.value, true, &mut self.parameters)?,
            None => grammar::Structured {
                primary: default.into(),
                parameters: Vec::new(),
            },
        };
        let disposition = unique("content-disposition")?
            .map(|field| disposition(&field.value, &mut self.parameters))
            .transpose()?;
        let transfer = unique("content-transfer-encoding")?
            .map(|field| grammar::transfer(&field.value))
            .transpose()?
            .unwrap_or_else(|| "7bit".into());
        let filename = grammar::display_name(disposition.as_ref(), &content_type)?;
        let parameter = |name| -> Result<Option<Vec<u8>>, PreparationError> {
            Ok(
                grammar::parameter_value(&content_type.parameters, name, true)?
                    .map(|value| value.bytes),
            )
        };
        let owner = self.tree.nodes.len();
        let scope = if root {
            owner
        } else {
            self.tree.nodes[parent.unwrap()].scope
        };
        let media = &content_type.primary;
        let mut opaque = None;
        let mut body = Body::Leaf;
        let mut opaque_framing = None;
        let attached = disposition
            .as_ref()
            .is_some_and(|value| value.primary != "inline");

        if parent.is_some_and(|id| self.tree.nodes[id].media == "multipart/report")
            && is_report_part(media)
        {
            // Report control parts have no children even when their media is message/*.
        } else if matches!(
            media.as_str(),
            "multipart/encrypted" | "application/pkcs7-mime" | "application/x-pkcs7-mime"
        ) {
            opaque = Some(OpaqueReason::Encrypted);
            body = Body::Opaque;
            if media == "multipart/encrypted"
                && separated
                && identity_encoding(&transfer)
                && let Ok(Some(boundary)) = parameter(b"boundary")
                && valid_boundary(&boundary)
            {
                opaque_framing = Some(OpaqueFraming {
                    boundary,
                    spans: None,
                });
            }
        } else if media.starts_with("message/") && !identity_encoding(&transfer) {
            opaque = Some(OpaqueReason::EncodedForward);
            body = Body::Opaque;
        } else if media.starts_with("multipart/")
            && !root
            && attached
            && media != "multipart/signed"
        {
            // Keeping an explicitly attached multipart as a referenced resource
            // also preserves every byte inside it.
            opaque = Some(OpaqueReason::AttachedMultipart);
            body = Body::Opaque;
        } else if media.starts_with("multipart/") {
            if !separated {
                return Err(malformed("Multipart has no header separator"));
            }
            if !identity_encoding(&transfer) {
                return Err(malformed("Multipart has an encoded transfer encoding"));
            }
            let boundary =
                parameter(b"boundary")?.ok_or_else(|| malformed("Multipart has no boundary"))?;
            if !valid_boundary(&boundary) {
                return Err(malformed("Multipart boundary is invalid"));
            }
            if self.boundaries.contains_key(&boundary) {
                return Err(malformed("Multipart repeats an active boundary"));
            }
            if media == "multipart/signed" {
                opaque = Some(OpaqueReason::Signed);
            }
            body = Body::Multipart {
                boundary,
                preamble: body_start..body_start,
                children: Vec::new(),
                closing: 0..0,
                epilogue: 0..0,
            };
        } else if matches!(media.as_str(), "message/rfc822" | "message/global") && separated {
            body = Body::Message { inner: owner + 1 };
        }

        let id_header = unique("content-id")?.map(|field| content_id(&field.value));
        let content_location =
            unique("content-location")?.map(|field| field.value.trim_ascii().to_vec());
        let related_start = if media == "multipart/related" {
            parameter(b"start")?.map(|start| content_id(&start))
        } else {
            None
        };
        let charset = if matches!(media.as_str(), "text/html" | "text/css") {
            parameter(b"charset")?
        } else {
            None
        };
        Ok(Entity {
            span: start..body_start,
            header: envelope.end..body_start,
            payload: body_start..body_start,
            envelope,
            fields,
            media: content_type.primary,
            disposition: disposition.map(|value| value.primary),
            filename,
            transfer,
            charset,
            content_id: id_header,
            content_location,
            related_start,
            section: section.to_owned(),
            parent,
            opening,
            end_delimiter: None,
            body,
            scope,
            opaque,
            separated,
            opaque_framing,
        })
    }

    fn push_entity(
        &mut self,
        mut parent: Option<usize>,
        section: &str,
        mut opening: Option<Span>,
    ) -> Result<(), PreparationError> {
        loop {
            let id = self.tree.nodes.len();
            let embedded = parent.is_some() && opening.is_none();
            let entity =
                self.parse_entity(parent, section, opening.take())
                    .map_err(|mut failure| {
                        if embedded
                            && let PreparationError::Refused { kind, .. } = &mut failure
                            && *kind == Refusal::NotEmail
                        {
                            *kind = Refusal::Malformed;
                        }
                        located(failure, section)
                    })?;
            if id == 0 {
                let envelope = &self.input[entity.envelope.clone()];
                self.mailbox = envelope
                    .strip_prefix(b"\xef\xbb\xbf")
                    .unwrap_or(envelope)
                    .starts_with(b"From ");
            }
            let forward = matches!(entity.body, Body::Message { .. });
            if let Body::Multipart { boundary, .. } = &entity.body {
                self.boundaries.insert(boundary.clone(), id);
            }
            self.tree.nodes.push(entity);
            self.stack.push(id);
            if !forward {
                return Ok(());
            }
            parent = Some(id);
        }
    }

    fn finish(
        &mut self,
        id: usize,
        position: usize,
        boundary: bool,
    ) -> Result<(), PreparationError> {
        let entity = &mut self.tree.nodes[id];
        let section = entity.section.as_str();
        if let Body::Multipart {
            closing, epilogue, ..
        } = &mut entity.body
        {
            if closing.start == closing.end {
                return Err(located(
                    malformed("Multipart lacks a closing delimiter"),
                    section,
                ));
            }
            let end = if boundary {
                previous_terminator(self.input, position, entity.payload.start)
                    .max(closing.end.min(position))
            } else {
                position
            };
            *epilogue = closing.end..end;
        }
        if !entity.separated && entity.opening.is_some() && position != entity.span.start {
            return Err(located(
                malformed("MIME entity has no header separator"),
                section,
            ));
        }
        let end = if boundary {
            previous_terminator(self.input, position, entity.payload.start)
        } else {
            position
        };
        let end = match &entity.body {
            Body::Multipart { epilogue, .. } => epilogue.end,
            _ => end,
        };
        entity.span.end = end;
        entity.payload.end = end;
        if let Some(framing) = &mut entity.opaque_framing {
            framing.scan(self.input, &entity.payload, self.control)?;
        }
        if entity.opening.is_some() {
            entity.end_delimiter = Some(position);
        }
        Ok(())
    }

    fn next_line(&mut self) -> Result<Option<PhysicalLine>, PreparationError> {
        if !self.mailbox {
            if self.boundaries.is_empty() {
                self.cursor.seek(self.input.len());
                return Ok(None);
            }
            if !self.cursor.seek_delimiter_line(b"--", self.control)? {
                return Ok(None);
            }
        }
        self.cursor.peek(self.control)
    }

    fn add_delimiter(
        &mut self,
        id: usize,
        line: PhysicalLine,
        closing_line: bool,
    ) -> Result<(), PreparationError> {
        while let Some(&child) = self.stack.last().filter(|&&child| child != id) {
            self.finish(child, line.content.start, true)?;
            self.stack.pop();
        }
        let next_id = self.tree.nodes.len();
        let node = &mut self.tree.nodes[id];
        let Body::Multipart {
            boundary,
            preamble,
            children,
            closing,
            ..
        } = &mut node.body
        else {
            unreachable!("only a multipart owns a boundary");
        };
        if children.is_empty() {
            if closing_line {
                return Err(located(
                    malformed("Multipart lacks an opening delimiter"),
                    &node.section,
                ));
            }
            preamble.end = line.content.start;
        }
        let position = line.content.start..line.end;
        self.cursor.consume();
        if closing_line {
            *closing = position;
            self.boundaries.remove(boundary);
            return Ok(());
        }
        let sequence = children.len() + 1;
        let section = if node.section.is_empty() {
            sequence.to_string()
        } else {
            format!("{}.{sequence}", node.section)
        };
        children.push(next_id);
        self.push_entity(Some(id), &section, Some(position))
    }

    fn scan(&mut self) -> Result<(), PreparationError> {
        while let Some(line) = self.next_line()? {
            self.control.checkpoint()?;
            if self.mailbox && self.input[line.content.clone()].starts_with(b"From ") {
                let start = line.content.start;
                let previous = previous_terminator(self.input, start, 0);
                if previous != start
                    && previous_terminator(self.input, previous, 0) != previous
                    && let Some(next) = self.cursor.peek_following(self.control)?
                    && field_colon(&self.input[next.content], self.control)?.is_some()
                {
                    return Err(error(
                        Refusal::MailboxFile,
                        "Input contains several mailbox messages",
                    ));
                }
            }
            match self.delimiter(&line)? {
                Some((id, closing)) => self.add_delimiter(id, line, closing)?,
                None => self.cursor.consume(),
            }
        }
        while let Some(id) = self.stack.pop() {
            self.finish(id, self.input.len(), false)?;
        }
        Ok(())
    }
}

fn disposition(value: &[u8], count: &mut usize) -> Result<grammar::Structured, PreparationError> {
    let value = trim_ascii(value);
    if value.is_empty()
        || value.starts_with(b";")
        || value.starts_with(b"=")
        || value
            .iter()
            .take_while(|&&byte| byte != b';')
            .any(|&byte| byte == b'=')
    {
        // Retain a parameter-first filename for display while classifying the
        // unexplained disposition as an attachment.
        let mut normalized = b"attachment".to_vec();
        if !value.starts_with(b";") {
            normalized.push(b';');
        }
        normalized.extend_from_slice(value);
        return grammar::structured(&normalized, false, count);
    }
    grammar::structured(value, false, count)
}

pub(crate) fn parse(input: &[u8], control: &RunControl) -> Result<Tree, PreparationError> {
    let mut parser = Parser {
        input,
        cursor: PhysicalCursor::new(input),
        control,
        tree: Tree { nodes: Vec::new() },
        stack: Vec::new(),
        boundaries: BTreeMap::new(),
        field_count: 0,
        header_bytes: 0,
        parameters: 0,
        mailbox: false,
    };
    parser.push_entity(None, "", None)?;
    parser.scan()?;
    Ok(parser.tree)
}
