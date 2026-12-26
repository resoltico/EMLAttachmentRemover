//! Scope-local resource references. A stylesheet is scanned once when reached.
use crate::{
    PREPARATION_CHUNK_BYTES, PreparationError, RunControl, transfer,
    tree::{Entity, Tree},
};
use aho_corasick::AhoCorasick;
use std::{
    borrow::Cow,
    collections::{BTreeMap, VecDeque},
};

#[derive(Default)]
struct Scope {
    targets: Vec<usize>,
    ids: BTreeMap<Vec<u8>, Targets>,
    locations: BTreeMap<Vec<u8>, Targets>,
    path_tails: BTreeMap<Vec<u8>, Vec<usize>>,
    verbatim: Option<(AhoCorasick, Vec<Option<Vec<u8>>>)>,
    longest: usize,
    #[cfg(test)]
    work: std::cell::Cell<usize>,
}

#[derive(Default)]
struct Targets {
    entities: Vec<usize>,
    reported_possible: bool,
}

impl Targets {
    fn possible(&mut self, found: &mut Vec<(usize, Reference)>) {
        if !std::mem::replace(&mut self.reported_possible, true) {
            found.extend(self.entities.iter().map(|&id| (id, Reference::Possible)));
        }
    }

    fn confirmed(self, found: &mut Vec<(usize, Reference)>) {
        found.extend(
            self.entities
                .into_iter()
                .map(|id| (id, Reference::Confirmed)),
        );
    }
}

impl Scope {
    fn insert(&mut self, id: usize, entity: &Entity) {
        if let Some(value) = entity.content_id.as_ref().filter(|value| !value.is_empty()) {
            self.longest = self.longest.max(value.len());
            self.ids
                .entry(value.to_ascii_lowercase())
                .or_default()
                .entities
                .push(id);
        }
        if let Some(value) = entity
            .content_location
            .as_ref()
            .filter(|value| !value.is_empty())
        {
            self.longest = self.longest.max(value.len());
            self.locations
                .entry(value.clone())
                .or_default()
                .entities
                .push(id);
            let tail = path_tail(value).unwrap_or(value);
            self.path_tails.entry(tail.to_vec()).or_default().push(id);
        }
        self.targets.push(id);
    }

    fn build_verbatim(&mut self) -> bool {
        let patterns: Vec<_> = self
            .locations
            .keys()
            .filter(|value| value.contains(&b':') || value.contains(&b'/'))
            .cloned()
            .collect();
        if patterns.is_empty() {
            return true;
        }
        let Ok(matcher) = AhoCorasick::new(&patterns) else {
            return false;
        };
        self.verbatim = Some((matcher, patterns.into_iter().map(Some).collect()));
        true
    }

    fn scan(
        &mut self,
        bytes: &[u8],
        resolve_tails: bool,
        found: &mut Vec<(usize, Reference)>,
        control: &RunControl,
    ) -> Result<bool, PreparationError> {
        if let Some((matcher, patterns)) = &mut self.verbatim {
            // Search overlapping windows so cancellation is bounded even when
            // a page contains no matches. Cap reporting work and conservatively
            // keep resources if a dense set of overlapping URLs exceeds it.
            let longest = matcher.max_pattern_len();
            let window = PREPARATION_CHUNK_BYTES.max(longest);
            let mut visits = 0usize;
            for start in (0..bytes.len()).step_by(window) {
                control.checkpoint()?;
                let run_end = bytes.len().min(start + window);
                let search_end = bytes.len().min(run_end + longest.saturating_sub(1));
                #[cfg(test)]
                self.work.set(self.work.get() + search_end - start);
                for matched in matcher.find_overlapping_iter(&bytes[start..search_end]) {
                    visits += 1;
                    if visits > bytes.len().saturating_add(patterns.len()) {
                        return Ok(false);
                    }
                    if matched.start() >= run_end - start {
                        // Results are ordered by end offset. A later overlapping
                        // result may still start in this window.
                        continue;
                    }
                    if let Some(pattern) = patterns[matched.pattern().as_usize()].take() {
                        #[cfg(test)]
                        self.work.set(self.work.get() + pattern.len());
                        if let Some(targets) = self.locations.get_mut(&pattern) {
                            targets.possible(found);
                        }
                    }
                }
            }
        }

        let mut scanner = Scanner {
            bytes,
            scope: self,
            found,
            resolve_tails,
            control,
        };
        scanner.scan()?;
        Ok(true)
    }
}

fn path_tail(value: &[u8]) -> Option<&[u8]> {
    let slash = value.iter().rposition(|&byte| byte == b'/')?;
    let tail = &value[slash + 1..];
    (!tail.is_empty()).then_some(tail)
}

fn cid_end(byte: u8) -> bool {
    matches!(
        byte,
        b'"' | b'\'' | b'<' | b'>' | b' ' | b'\t' | b'\r' | b'\n' | b')'
    )
}

fn nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn percent_decode(mut bytes: &[u8]) -> Vec<u8> {
    let mut result = Vec::new();
    while let Some((&byte, rest)) = bytes.split_first() {
        if let [b'%', a, b, tail @ ..] = bytes
            && let (Some(a), Some(b)) = (nibble(*a), nibble(*b))
        {
            result.push((a * 16 + b).to_ascii_lowercase());
            bytes = tail;
        } else {
            result.push(byte.to_ascii_lowercase());
            bytes = rest;
        }
    }
    result
}

fn prefixed(bytes: &[u8], prefix: &[u8]) -> bool {
    bytes
        .get(..prefix.len())
        .is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

struct Scanner<'a, 'b> {
    bytes: &'a [u8],
    scope: &'b mut Scope,
    found: &'b mut Vec<(usize, Reference)>,
    resolve_tails: bool,
    control: &'b RunControl,
}

impl Scanner<'_, '_> {
    fn find(
        &self,
        offset: usize,
        predicate: impl Fn(u8) -> bool,
    ) -> Result<usize, PreparationError> {
        self.find_in(offset, self.bytes.len(), predicate)
    }

    fn find_in(
        &self,
        mut offset: usize,
        end: usize,
        predicate: impl Fn(u8) -> bool,
    ) -> Result<usize, PreparationError> {
        for chunk in self.bytes[offset..end].chunks(PREPARATION_CHUNK_BYTES) {
            self.control.checkpoint()?;
            let found = chunk.iter().copied().position(&predicate);
            #[cfg(test)]
            self.scope
                .work
                .set(self.scope.work.get() + found.map_or(chunk.len(), |offset| offset + 1));
            if let Some(relative) = found {
                return Ok(offset + relative);
            }
            offset += chunk.len();
        }
        Ok(offset)
    }

    fn cid(
        &mut self,
        start: usize,
        limit: usize,
        property_value: bool,
    ) -> Result<usize, PreparationError> {
        let mut tail = start + 4;
        if tail < limit && self.bytes.get(tail) == Some(&b'<') {
            tail += 1;
        }
        let end = self.find_in(tail, limit, cid_end)?;
        // A percent-encoded token can occupy up to three bytes per ID octet.
        if end - tail <= self.scope.longest.saturating_mul(3) {
            let normalized = percent_decode(&self.bytes[tail..end]);
            if property_value {
                if let Some(targets) = self.scope.ids.remove(&normalized) {
                    targets.confirmed(self.found);
                }
            } else if let Some(targets) = self.scope.ids.get_mut(&normalized) {
                targets.possible(self.found);
            }
        }
        Ok(end)
    }

    fn location(&mut self, value: &[u8]) {
        let value = value.trim_ascii();
        if value.len() <= self.scope.longest
            && let Some(targets) = self.scope.locations.remove(value)
        {
            targets.confirmed(self.found);
        }
        if self.resolve_tails {
            let tail = path_tail(value).unwrap_or(value);
            if let Some(entities) = self.scope.path_tails.remove(tail) {
                self.found
                    .extend(entities.into_iter().map(|id| (id, Reference::Possible)));
            }
        }
    }

    fn scan_value(
        &mut self,
        start: usize,
        end: usize,
        srcset: bool,
    ) -> Result<(), PreparationError> {
        let mut index = start;
        if srcset {
            while index < end {
                index = self.find_in(index, end, |byte| {
                    !byte.is_ascii_whitespace() && byte != b','
                })?;
                let candidate_end = self.find_in(index, end, |byte| {
                    byte.is_ascii_whitespace() || byte == b','
                })?;
                self.location(&self.bytes[index..candidate_end]);
                index = self
                    .find_in(candidate_end, end, |byte| byte == b',')?
                    .saturating_add(1);
            }
        } else {
            self.location(&self.bytes[start..end]);
        }
        index = start;
        while index < end {
            let position = self.find_in(index, end, |byte| matches!(byte, b'c' | b'C'))?;
            index = if prefixed(&self.bytes[position..end], b"cid:") {
                self.cid(position, end, true)?
            } else {
                position + 1
            };
        }
        Ok(())
    }

    fn scan(&mut self) -> Result<(), PreparationError> {
        let mut index = 0;
        let mut checkpoint_at = 0;
        while index < self.bytes.len() {
            if index >= checkpoint_at {
                self.control.checkpoint()?;
                checkpoint_at = index + PREPARATION_CHUNK_BYTES;
            }
            #[cfg(test)]
            self.scope.work.set(self.scope.work.get() + 1);
            let tail = &self.bytes[index..];
            if prefixed(tail, b"cid:") {
                index = self.cid(index, self.bytes.len(), false)?;
                continue;
            }
            let separated = index == 0
                || !matches!(self.bytes[index - 1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'-');
            if separated && prefixed(tail, b"url(") {
                let start = self.find(index + 4, |byte| !byte.is_ascii_whitespace())?;
                let (start, end) = match self.bytes.get(start) {
                    Some(&quote @ (b'"' | b'\'')) => {
                        (start + 1, self.find(start + 1, |byte| byte == quote)?)
                    }
                    _ => (start, self.find(start, |byte| byte == b')')?),
                };
                self.scan_value(start, end, false)?;
                index = end;
                continue;
            }
            const ATTRIBUTES: [&[u8]; 5] = [b"srcset", b"src", b"href", b"background", b"poster"];
            if separated
                && let Some(attribute) = ATTRIBUTES.into_iter().find(|name| prefixed(tail, name))
            {
                let equal =
                    self.find(index + attribute.len(), |byte| !byte.is_ascii_whitespace())?;
                if self.bytes.get(equal) == Some(&b'=') {
                    let start = self.find(equal + 1, |byte| !byte.is_ascii_whitespace())?;
                    let (start, end) = match self.bytes.get(start) {
                        Some(&quote @ (b'"' | b'\'')) => {
                            (start + 1, self.find(start + 1, |byte| byte == quote)?)
                        }
                        _ => (
                            start,
                            self.find(start, |byte| byte.is_ascii_whitespace() || byte == b'>')?,
                        ),
                    };
                    self.scan_value(start, end, attribute == b"srcset")?;
                    index = end;
                    continue;
                }
            }
            index += 1;
        }
        Ok(())
    }
}

fn html_reference(bytes: &[u8]) -> Option<(usize, char)> {
    let tail = bytes.strip_prefix(b"&")?;
    let terminator = tail.iter().take(12).position(|&byte| byte == b';')?;
    let name = &tail[..terminator];
    let character = match name {
        b"colon" => ':',
        b"lpar" => '(',
        b"rpar" => ')',
        b"amp" => '&',
        b"lt" => '<',
        b"gt" => '>',
        b"quot" => '"',
        b"apos" => '\'',
        [b'#', b'x' | b'X', hex @ ..] => {
            char::from_u32(u32::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?)?
        }
        [b'#', decimal @ ..] => char::from_u32(std::str::from_utf8(decimal).ok()?.parse().ok()?)?,
        _ => return None,
    };
    Some((terminator + 2, character))
}

fn decode_html<'a>(
    bytes: &'a [u8],
    control: &RunControl,
) -> Result<Cow<'a, [u8]>, PreparationError> {
    let mut decoded = Vec::new();
    let mut previous = 0;
    for start in (0..bytes.len()).step_by(PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        let end = bytes.len().min(start + PREPARATION_CHUNK_BYTES);
        for offset in memchr::memchr_iter(b'&', &bytes[start..end]) {
            let position = start + offset;
            if position >= previous
                && let Some((length, character)) = html_reference(&bytes[position..])
            {
                decoded.extend_from_slice(&bytes[previous..position]);
                let mut utf8 = [0; 4];
                decoded.extend_from_slice(character.encode_utf8(&mut utf8).as_bytes());
                previous = position + length;
            }
        }
    }
    if previous == 0 {
        return Ok(Cow::Borrowed(bytes));
    }
    decoded.extend_from_slice(&bytes[previous..]);
    Ok(Cow::Owned(decoded))
}

fn wide_encoding(bytes: &[u8], charset: Option<&[u8]>) -> Option<(usize, bool, usize)> {
    for (bom, encoding) in [
        (b"\xff\xfe\0\0".as_slice(), (4, true, 4)),
        (b"\0\0\xfe\xff", (4, false, 4)),
        (b"\xff\xfe", (2, true, 2)),
        (b"\xfe\xff", (2, false, 2)),
    ] {
        if bytes.starts_with(bom) {
            return Some(encoding);
        }
    }
    if let Some(label) = charset {
        let label = label.trim_ascii().to_ascii_lowercase();
        let width = if label.starts_with(b"utf-16") || label.starts_with(b"ucs-2") {
            2
        } else if label.starts_with(b"utf-32") || label.starts_with(b"ucs-4") {
            4
        } else {
            0
        };
        if width != 0 {
            return Some((width, label.ends_with(b"le"), 0));
        }
    }
    let head = &bytes[..bytes.len().min(512)];
    for width in [4, 2] {
        let groups = head.chunks_exact(width);
        let count = groups.len();
        if count < 2 {
            continue;
        }
        let little = groups
            .clone()
            .filter(|group| group[0] != 0 && group[1..].iter().all(|&b| b == 0))
            .count();
        let big = groups
            .filter(|group| group[width - 1] != 0 && group[..width - 1].iter().all(|&b| b == 0))
            .count();
        if little.max(big) * 2 > count {
            return Some((width, little > big, 0));
        }
    }
    None
}

fn transcode_wide<'a>(
    bytes: &'a [u8],
    charset: Option<&[u8]>,
    control: &RunControl,
) -> Result<Option<Cow<'a, [u8]>>, PreparationError> {
    let Some((width, little, bom)) = wide_encoding(bytes, charset) else {
        return Ok((!bytes[..bytes.len().min(512)].contains(&0)).then_some(Cow::Borrowed(bytes)));
    };
    let bytes = &bytes[bom..];
    if !bytes.len().is_multiple_of(width) {
        return Ok(None);
    }

    let mut output = String::new();
    if width == 2 {
        let (pairs, _) = bytes.as_chunks::<2>();
        let units = pairs.iter().copied().map(|unit| {
            if little {
                u16::from_le_bytes(unit)
            } else {
                u16::from_be_bytes(unit)
            }
        });
        for (index, character) in char::decode_utf16(units).enumerate() {
            if index.is_multiple_of(PREPARATION_CHUNK_BYTES / 4) {
                control.checkpoint()?;
            }
            let Ok(character) = character else {
                return Ok(None);
            };
            output.push(character);
        }
    } else {
        let (quads, _) = bytes.as_chunks::<4>();
        for (index, &unit) in quads.iter().enumerate() {
            if index.is_multiple_of(PREPARATION_CHUNK_BYTES / 4) {
                control.checkpoint()?;
            }
            let value = if little {
                u32::from_le_bytes(unit)
            } else {
                u32::from_be_bytes(unit)
            };
            let Some(character) = char::from_u32(value) else {
                return Ok(None);
            };
            output.push(character);
        }
    }
    Ok(Some(Cow::Owned(output.into_bytes())))
}

fn scan_entity(
    input: &[u8],
    entity: &Entity,
    scope: &mut Scope,
    resolve_tails: bool,
    found: &mut Vec<(usize, Reference)>,
    control: &RunControl,
) -> Result<bool, PreparationError> {
    let raw = &input[entity.payload.clone()];
    let bytes = if matches!(entity.transfer.as_str(), "7bit" | "8bit" | "binary") {
        Cow::Borrowed(raw)
    } else {
        let mut decoded = Vec::new();
        if !transfer::decode(raw, &entity.transfer, control, |chunk| {
            decoded.extend_from_slice(chunk)
        })? {
            return Ok(false);
        }
        Cow::Owned(decoded)
    };
    let Some(bytes) = transcode_wide(&bytes, entity.charset.as_deref(), control)? else {
        return Ok(false);
    };
    let bytes = decode_html(&bytes, control)?;
    scope.scan(&bytes, resolve_tails, found, control)
}

fn html_or_css(entity: &Entity) -> bool {
    matches!(entity.media.as_str(), "text/html" | "text/css")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Reference {
    Absent,
    Possible,
    Confirmed,
}

impl Reference {
    pub(crate) fn may_be_used(self) -> bool {
        self != Self::Absent
    }
}

pub(crate) fn resolve(
    input: &[u8],
    tree: &Tree,
    initial: &[bool],
    control: &RunControl,
) -> Result<Vec<Reference>, PreparationError> {
    let size = tree.nodes.len();
    let mut scopes = BTreeMap::<usize, Scope>::new();
    let mut confirmed = VecDeque::new();
    let mut possible = VecDeque::new();
    let mut inherited_base = vec![false; size];
    for (id, entity) in tree.nodes.iter().enumerate() {
        control.checkpoint()?;
        if entity.content_id.is_some() || entity.content_location.is_some() {
            scopes.entry(entity.scope).or_default().insert(id, entity);
        }
        inherited_base[id] = entity.media == "multipart/related"
            && (entity.has_field("content-base") || entity.content_location.is_some())
            || entity.parent.is_some_and(|parent| {
                tree.nodes[parent].scope == entity.scope && inherited_base[parent]
            });
        if initial[id] && html_or_css(entity) {
            confirmed.push_back(id);
        }
    }
    let mut referenced = vec![Reference::Absent; size];
    for scope in scopes.values_mut() {
        if !scope.build_verbatim() {
            for id in scope.targets.drain(..) {
                referenced[id] = Reference::Possible;
            }
        }
    }
    let mut scanned = vec![false; size];
    let mut found = Vec::new();
    // Scan confirmed paths first. A stylesheet reached only through a
    // possible link cannot confirm anything it points to.
    while let Some((id, evidence)) = confirmed
        .pop_front()
        .map(|id| (id, Reference::Confirmed))
        .or_else(|| possible.pop_front().map(|id| (id, Reference::Possible)))
    {
        control.checkpoint()?;
        if std::mem::replace(&mut scanned[id], true) {
            continue;
        }
        let entity = &tree.nodes[id];
        let Some(scope) = scopes.get_mut(&entity.scope) else {
            continue;
        };
        if scope.targets.is_empty() {
            continue;
        }
        let base = inherited_base[id]
            || entity.content_location.is_some()
            || entity.has_field("content-base");
        if !scan_entity(input, entity, scope, base, &mut found, control)? {
            for target in scope.targets.drain(..) {
                if referenced[target] == Reference::Absent {
                    referenced[target] = Reference::Possible;
                }
            }
        }
        for (target, observed) in found.drain(..) {
            let previous = referenced[target];
            let next = previous.max(observed.min(evidence));
            referenced[target] = next;
            if next > previous && tree.nodes[target].media == "text/css" {
                match next {
                    Reference::Confirmed => confirmed.push_back(target),
                    Reference::Possible => possible.push_back(target),
                    Reference::Absent => (),
                }
            }
        }
    }
    Ok(referenced)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{policy, tree};

    #[test]
    fn referenced_named_stylesheet_keeps_its_image_but_forward_scope_is_separate() {
        let message = b"Content-Type: multipart/mixed; boundary=X\r\n\r\n\
            --X\r\nContent-Type: text/html\r\n\r\n<link href=\"cid:Theme&#x40;ex\">\r\n\
            --X\r\nContent-Type: text/css; name=theme.css\r\nContent-ID: <theme@ex>\r\n\r\n.x{background:url(cid:%6cogo@ex)}\r\n\
            --X\r\nContent-Type: image/png; name=logo.png\r\nContent-ID: <Logo@ex>\r\n\r\nlogo\r\n\
            --X\r\nContent-Type: message/rfc822\r\n\r\nSubject: Forwarded\r\nContent-Type: multipart/mixed; boundary=I\r\n\r\n\
            --I\r\nContent-Type: text/plain\r\n\r\ninner\r\n--I\r\nContent-Type: image/png; name=logo.png\r\nContent-ID: <logo@ex>\r\n\r\nattachment\r\n--I--\r\n\
            --X--\r\n";
        let control = RunControl::default();
        let tree = tree::parse(message, &control).unwrap();
        let result = policy::classify(message, &tree, &control).unwrap();
        let kept: Vec<_> = result
            .kept
            .iter()
            .map(|part| part.section.as_str())
            .collect();
        assert_eq!(kept, ["2", "3"]);
        assert_eq!(result.removed.len(), 1);
        assert_eq!(tree.removal_section(result.removed[0].entity), "4.2");
    }

    #[test]
    fn a_stylesheet_mentioned_in_prose_cannot_confirm_its_references() {
        let message = concat!(
            "Content-Type: multipart/related; boundary=X\r\n\r\n",
            "--X\r\nContent-Type: text/html\r\n\r\n<p>/theme.css</p>\r\n",
            "--X\r\nContent-Type: text/css; name=theme.css\r\nContent-Location: /theme.css\r\n\r\n",
            ".item{background:url(cid:file@example.test)}\r\n",
            "--X\r\nContent-Type: application/pdf; name=file.pdf\r\nContent-ID: <file@example.test>\r\n\r\nfile\r\n--X--\r\n",
        );
        let control = RunControl::default();
        for (markup, expected) in [
            ("<p>/theme.css</p>", crate::RemovalReason::UnreferencedFile),
            (
                "<link href='/theme.css'>",
                crate::RemovalReason::ReferencedNotShown,
            ),
        ] {
            let input = message.replace("<p>/theme.css</p>", markup);
            let tree = tree::parse(input.as_bytes(), &control).unwrap();
            let result = policy::classify(input.as_bytes(), &tree, &control).unwrap();
            assert_eq!(result.removed.len(), 1);
            assert_eq!(result.removed[0].reason, expected);
        }
    }

    #[test]
    fn overlapping_verbatim_hits_only_lookup_each_location_once() {
        let mut scope = Scope::default();
        let location = vec![b'/'; 512];
        scope.longest = location.len();
        scope.locations.insert(
            location,
            Targets {
                entities: vec![0],
                ..Targets::default()
            },
        );
        assert!(scope.build_verbatim());
        let body = vec![b'/'; PREPARATION_CHUNK_BYTES];
        let mut found = Vec::new();
        assert!(
            scope
                .scan(&body, false, &mut found, &RunControl::default())
                .unwrap()
        );
        assert_eq!(found, [(0, Reference::Possible)]);
        assert!(scope.work.get() <= 2 * body.len() + 512);
    }

    #[test]
    fn location_and_cid_matching_work_grows_with_input_and_index_bytes() {
        let mut scope = Scope::default();
        let mut index_bytes = 0;
        for id in 0..10_000 {
            let value = format!("/asset/{id:04}.png").into_bytes();
            index_bytes += value.len();
            scope.longest = scope.longest.max(value.len());
            scope.locations.insert(
                value,
                Targets {
                    entities: vec![id],
                    ..Targets::default()
                },
            );
        }
        assert!(scope.build_verbatim());
        let mut html = vec![b'x'; 1024 * 1024];
        let reference = b"<img src=/asset/8032.png>";
        let start = PREPARATION_CHUNK_BYTES - 14;
        html[start..start + reference.len()].copy_from_slice(reference);
        let mut found = Vec::new();
        assert!(
            scope
                .scan(&html, false, &mut found, &RunControl::default())
                .unwrap()
        );
        assert_eq!(
            found,
            [(8032, Reference::Possible), (8032, Reference::Confirmed)]
        );
        assert!(scope.work.get() <= 2 * (html.len() + index_bytes));
    }
}
