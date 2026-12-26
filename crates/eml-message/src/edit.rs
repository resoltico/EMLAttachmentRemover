//! Source-bound MIME editing and independent consequence checks.
use crate::{
    AdmissionLimit, MimeBound, NoteAnchor, NoteFacts, PREPARATION_CHUNK_BYTES, PreparationError,
    Refusal, RemovedPart, RunControl, error, note,
    policy::{self, Policy},
    tree::{self, Body, Entity, OpaqueReason, Span, Tree},
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

const ENTITY_FIELDS: &[&str] = &[
    "content-type",
    "content-transfer-encoding",
    "content-id",
    "content-description",
    "content-disposition",
    "content-base",
    "content-location",
];
const CONTAINER_STALE: &[&str] = &["content-length", "lines", "content-md5"];
const MESSAGE_STALE: &[&str] = &[
    "dkim-signature",
    "domainkey-signature",
    "arc-seal",
    "arc-message-signature",
    "arc-authentication-results",
    "x-ms-has-attach",
];

pub(crate) struct Edited {
    pub(crate) bytes: Vec<u8>,
    pub(crate) removed: Vec<RemovedPart>,
    pub(crate) stripped_fields: Vec<String>,
    pub(crate) note: NoteFacts,
    pub(crate) anchor: NoteAnchor,
}

fn internal() -> PreparationError {
    error(
        Refusal::Internal,
        "Candidate differs from the authorized MIME projection",
    )
}

fn headroom(bound: MimeBound) -> PreparationError {
    error(
        Refusal::LimitExceeded(AdmissionLimit::CopyGrowth(bound)),
        "The verified copy would exceed a MIME preparation bound",
    )
}

fn merge_line_breaks() -> PreparationError {
    error(
        Refusal::Malformed,
        "Editing would merge retained MIME line endings",
    )
}

fn line_break(input: &[u8], node: &Entity) -> &'static str {
    let Some(field) = node.fields.first() else {
        return "\r\n";
    };
    let bytes = &input[field.span.clone()];
    let Some(position) = memchr::memchr2(b'\r', b'\n', bytes) else {
        return "\r\n";
    };
    match &bytes[position..] {
        [b'\r', b'\n', ..] => "\r\n",
        [b'\r', ..] => "\r",
        _ => "\n",
    }
}

struct Change {
    span: Span,
    generated: Vec<u8>,
}

impl Change {
    fn delete(span: Span) -> Self {
        Self {
            span,
            generated: Vec::new(),
        }
    }

    fn insert(offset: usize, generated: Vec<u8>) -> Self {
        Self {
            span: offset..offset,
            generated,
        }
    }
}

enum Fragment {
    Source(Span),
    Generated(Vec<u8>),
}

#[derive(Default)]
struct Projection {
    fragments: Vec<Fragment>,
    len: usize,
}

impl Projection {
    fn source(&mut self, span: Span) {
        if !span.is_empty() {
            self.len += span.len();
            if let Some(Fragment::Source(previous)) = self.fragments.last_mut()
                && previous.end == span.start
            {
                previous.end = span.end;
            } else {
                self.fragments.push(Fragment::Source(span));
            }
        }
    }

    fn generated(&mut self, bytes: Vec<u8>) -> Span {
        let start = self.len;
        if !bytes.is_empty() {
            self.len += bytes.len();
            self.fragments.push(Fragment::Generated(bytes));
        }
        start..self.len
    }

    fn project(
        &mut self,
        span: Span,
        changes: impl IntoIterator<Item = Change>,
    ) -> Result<(), PreparationError> {
        let mut cursor = span.start;
        for change in changes {
            if change.span.start < cursor || change.span.end > span.end {
                return Err(internal());
            }
            self.source(cursor..change.span.start);
            self.generated(change.generated);
            cursor = change.span.end;
        }
        self.source(cursor..span.end);
        Ok(())
    }

    fn materialize(&self, input: &[u8], control: &RunControl) -> Result<Vec<u8>, PreparationError> {
        if self.len > MimeBound::MessageBytes.max() {
            return Err(headroom(MimeBound::MessageBytes));
        }
        let mut candidate = Vec::with_capacity(self.len);
        for fragment in &self.fragments {
            let bytes = match fragment {
                Fragment::Source(span) => input.get(span.clone()).ok_or_else(internal)?,
                Fragment::Generated(bytes) => bytes,
            };
            if candidate.last() == Some(&b'\r') && bytes.first() == Some(&b'\n') {
                return Err(merge_line_breaks());
            }
            for block in bytes.chunks(PREPARATION_CHUNK_BYTES) {
                control.checkpoint()?;
                candidate.extend_from_slice(block);
            }
        }
        Ok(candidate)
    }

    fn verify(
        &self,
        input: &[u8],
        candidate: &[u8],
        control: &RunControl,
    ) -> Result<Vec<(Span, usize)>, PreparationError> {
        let mut offsets = Vec::new();
        let mut position = 0;
        for fragment in &self.fragments {
            let bytes = match fragment {
                Fragment::Source(span) => {
                    offsets.push((span.clone(), position));
                    &input[span.clone()]
                }
                Fragment::Generated(bytes) => bytes,
            };
            for block in bytes.chunks(PREPARATION_CHUNK_BYTES) {
                control.checkpoint()?;
                if candidate.get(position..position + block.len()) != Some(block) {
                    return Err(internal());
                }
                position += block.len();
            }
        }
        if position != candidate.len() {
            return Err(internal());
        }
        offsets.sort_unstable_by_key(|(span, _)| span.start);
        if offsets
            .windows(2)
            .any(|pair| pair[0].0.end > pair[1].0.start)
        {
            return Err(internal());
        }
        Ok(offsets)
    }
}

struct DeletionFacts {
    roots: Vec<bool>,
    covered: Vec<bool>,
    changed: Vec<bool>,
    ends: Vec<Option<usize>>,
}

impl DeletionFacts {
    fn for_policy(source: &Tree, policy: &Policy) -> Result<Self, PreparationError> {
        let len = source.nodes.len();
        let mut roots = vec![false; len];
        for &id in &policy.deleted {
            let root = roots.get_mut(id).ok_or_else(internal)?;
            if std::mem::replace(root, true) {
                return Err(internal());
            }
        }
        let mut covered = vec![false; len];
        let mut protected = vec![false; len];
        let mut changed = roots.clone();
        let mut ends = vec![None; len];
        for (id, node) in source.nodes.iter().enumerate() {
            covered[id] = roots[id] || node.parent.is_some_and(|parent| covered[parent]);
            protected[id] = matches!(
                node.opaque,
                Some(OpaqueReason::Signed | OpaqueReason::Encrypted)
            ) || node.parent.is_some_and(|parent| protected[parent]);
            if protected[id] && covered[id] {
                return Err(internal());
            }
            if let Body::Multipart {
                children, closing, ..
            } = &node.body
            {
                for (i, &child) in children.iter().enumerate() {
                    let end = children.get(i + 1).map_or(Some(closing.start), |&next| {
                        source.nodes[next]
                            .opening
                            .as_ref()
                            .map(|opening| opening.start)
                    });
                    ends[child] = end;
                }
            }
        }
        for (id, node) in source.nodes.iter().enumerate().rev() {
            if changed[id]
                && let Some(parent) = node.parent
            {
                changed[parent] = true;
            }
        }
        if !changed[0] {
            return Err(internal());
        }
        for removal in &policy.removed {
            if !covered.get(removal.entity).copied().unwrap_or(false)
                || !covered.get(removal.payload).copied().unwrap_or(false)
            {
                return Err(internal());
            }
        }
        Ok(Self {
            roots,
            covered,
            changed,
            ends,
        })
    }

    fn span(&self, node: &Entity, id: usize) -> Result<Span, PreparationError> {
        let start = node.opening.as_ref().ok_or_else(internal)?.start;
        let end = node.end_delimiter.ok_or_else(internal)?;
        if start >= node.header.start || node.span.end > end || self.ends[id] != Some(end) {
            return Err(internal());
        }
        Ok(start..end)
    }
}

fn stale_changes(
    source: &Tree,
    facts: &DeletionFacts,
    changes: &mut Vec<Change>,
    control: &RunControl,
) -> Result<Vec<String>, PreparationError> {
    let mut stripped = BTreeSet::new();
    for (id, node) in source.nodes.iter().enumerate() {
        control.checkpoint()?;
        if !facts.changed[id] || (id != 0 && facts.covered[id]) {
            continue;
        }
        for field in &node.fields {
            let name = field.name.as_str();
            if CONTAINER_STALE.contains(&name) || node.scope == id && MESSAGE_STALE.contains(&name)
            {
                if id == 0 {
                    stripped.insert(name.to_owned());
                } else {
                    stripped.insert(format!("{}:{name}", node.section));
                }
                changes.push(Change::delete(field.span.clone()));
            }
        }
    }
    Ok(stripped.into_iter().collect())
}

fn nonblank(input: &[u8], span: &Span, control: &RunControl) -> Result<bool, PreparationError> {
    for bytes in input[span.clone()].chunks(PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        if bytes.iter().any(|byte| !byte.is_ascii_whitespace()) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn body_changes(
    input: &[u8],
    source: &Tree,
    facts: &DeletionFacts,
    changes: &mut Vec<Change>,
    control: &RunControl,
) -> Result<(), PreparationError> {
    for (id, node) in source.nodes.iter().enumerate().skip(1) {
        control.checkpoint()?;
        if node.parent.is_some_and(|parent| facts.covered[parent]) {
            continue;
        }
        if facts.roots[id] {
            if let Body::Multipart {
                preamble, epilogue, ..
            } = &node.body
                && (nonblank(input, preamble, control)? || nonblank(input, epilogue, control)?)
            {
                return Err(internal());
            }
            changes.push(Change::delete(facts.span(node, id)?));
        } else if let Body::Multipart {
            boundary,
            children,
            closing,
            ..
        } = &node.body
            && !children.is_empty()
            && children.iter().all(|&child| facts.covered[child])
        {
            // Preserve a nested preamble/epilogue without leaving invalid empty multipart framing.
            let line_break = line_break(input, node);
            let mut placeholder = delimiter(boundary, false, line_break);
            placeholder.extend_from_slice(
                format!("Content-Type: text/plain{line_break}{line_break}{line_break}").as_bytes(),
            );
            changes.push(Change::insert(closing.start, placeholder));
        }
    }
    Ok(())
}

fn delimiter(boundary: &[u8], closing: bool, line_break: &str) -> Vec<u8> {
    let mut line = b"--".to_vec();
    line.extend_from_slice(boundary);
    if closing {
        line.extend_from_slice(b"--");
    }
    line.extend_from_slice(line_break.as_bytes());
    line
}

fn wrap_boundary(input: &[u8], control: &RunControl) -> Result<String, PreparationError> {
    let mut hash = Sha256::new();
    for block in input.chunks(PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        hash.update(block);
    }
    Ok(format!("eml-ar-{}", note::hex(&hash.finalize()[..16])))
}

fn root_mixed(root: &Entity) -> Option<&[u8]> {
    match &root.body {
        Body::Multipart { boundary, .. } if policy::mixed(&root.media) => Some(boundary),
        _ => None,
    }
}

fn decoded_part(
    node: &Entity,
    input: &[u8],
    control: &RunControl,
) -> Result<Option<(u64, [u8; 32])>, PreparationError> {
    match node.body {
        Body::Leaf => note::decoded(&input[node.payload.clone()], &node.transfer, control),
        Body::Multipart { .. } | Body::Message { .. } | Body::Opaque => Ok(None),
    }
}

fn removed_parts(
    source: &Tree,
    policy: &Policy,
    input: &[u8],
    control: &RunControl,
) -> Result<Vec<RemovedPart>, PreparationError> {
    policy
        .removed
        .iter()
        .map(|removal| {
            control.checkpoint()?;
            let node = &source.nodes[removal.payload];
            let decoded = decoded_part(node, input, control)?;
            Ok(RemovedPart {
                section: source.removal_section(removal.entity).to_owned(),
                content_type: node.media.clone(),
                filename: node.filename.clone(),
                bytes: source.nodes[removal.entity].span.len() as u64,
                decoded_bytes: decoded.map(|(bytes, _)| bytes),
                sha256_decoded: decoded.map(|(_, hash)| hash),
                reason: removal.reason,
            })
        })
        .collect()
}

fn contains_high_bytes(
    input: &[u8],
    changes: &[Change],
    control: &RunControl,
) -> Result<bool, PreparationError> {
    let mut start = 0;
    for end in changes
        .iter()
        .map(|change| change.span.clone())
        .chain(std::iter::once(input.len()..input.len()))
    {
        for bytes in input
            .get(start..end.start)
            .ok_or_else(internal)?
            .chunks(PREPARATION_CHUNK_BYTES)
        {
            control.checkpoint()?;
            if !bytes.is_ascii() {
                return Ok(true);
            }
        }
        start = end.end;
    }
    Ok(false)
}

fn sort(changes: &mut [Change]) {
    // An insertion at a deleted span's start must precede that deletion.
    changes.sort_by_key(|change| (change.span.start, change.span.end));
}

struct CandidatePlan {
    projection: Projection,
    note_span: Span,
    wrapped: Option<(String, Span)>,
    anchor: NoteAnchor,
}

fn plan(
    input: &[u8],
    root: &Entity,
    replace: bool,
    mut changes: Vec<Change>,
    note: Vec<u8>,
    line_break: &str,
    control: &RunControl,
) -> Result<CandidatePlan, PreparationError> {
    let mut projection = Projection::default();
    if replace {
        for field in &root.fields {
            if ENTITY_FIELDS.contains(&field.name.as_str()) {
                changes.push(Change::delete(field.span.clone()));
            }
        }
        sort(&mut changes);
        let header_end = root.fields.last().ok_or_else(internal)?.span.end;
        projection.project(0..header_end, changes)?;
        let note_span = projection.generated(note);
        return Ok(CandidatePlan {
            projection,
            note_span,
            wrapped: None,
            anchor: NoteAnchor::ReplaceRoot,
        });
    }
    if let Some(boundary) = root_mixed(root) {
        let Body::Multipart { closing, .. } = &root.body else {
            return Err(internal());
        };
        sort(&mut changes);
        projection.project(0..closing.start, changes)?;
        projection.generated(delimiter(boundary, false, line_break));
        let note_span = projection.generated(note);
        projection.source(closing.start..input.len());
        return Ok(CandidatePlan {
            projection,
            note_span,
            wrapped: None,
            anchor: NoteAnchor::Append,
        });
    }
    sort(&mut changes);
    let boundary = wrap_boundary(input, control)?;
    let eight_bit = !note.is_ascii() || contains_high_bytes(input, &changes, control)?;
    let payload = root.payload.start;
    let body_changes =
        changes.split_off(changes.partition_point(|change| change.span.start < payload));
    let mut moved_fields = Vec::new();
    for field in &root.fields {
        if ENTITY_FIELDS.contains(&field.name.as_str()) {
            changes.push(Change::delete(field.span.clone()));
            moved_fields.push(field.span.clone());
        }
    }
    let header_end = root.fields.last().ok_or_else(internal)?.span.end;
    let insertion = root
        .fields
        .iter()
        .find(|field| field.name == "content-type")
        .map_or(header_end, |field| field.span.start);
    let mut headers = Vec::new();
    if !root.has_field("mime-version") {
        headers.extend_from_slice(format!("MIME-Version: 1.0{line_break}").as_bytes());
    }
    headers.extend_from_slice(
        format!("Content-Type: multipart/mixed; boundary=\"{boundary}\"{line_break}").as_bytes(),
    );
    if eight_bit {
        headers
            .extend_from_slice(format!("Content-Transfer-Encoding: 8bit{line_break}").as_bytes());
    }
    changes.push(Change::insert(insertion, headers));
    sort(&mut changes);
    projection.project(0..payload, changes)?;
    projection.generated(delimiter(boundary.as_bytes(), false, line_break));
    let inner_start = projection.len;
    for span in moved_fields {
        projection.source(span);
    }
    projection.generated(line_break.as_bytes().to_vec());
    projection.project(payload..input.len(), body_changes)?;
    let inner = inner_start..projection.len;
    // The boundary's preceding line break is separate from the retained inner bytes.
    projection.generated(line_break.as_bytes().to_vec());
    projection.generated(delimiter(boundary.as_bytes(), false, line_break));
    let note_span = projection.generated(note);
    projection.generated(delimiter(boundary.as_bytes(), true, line_break));
    Ok(CandidatePlan {
        projection,
        note_span,
        wrapped: Some((boundary, inner)),
        anchor: NoteAnchor::Wrap,
    })
}

fn check_boundary(
    input: &[u8],
    boundary: &str,
    control: &RunControl,
) -> Result<(), PreparationError> {
    let prefix = format!("--{boundary}");
    let finder = memchr::memmem::Finder::new(prefix.as_bytes());
    for start in (0..input.len()).step_by(PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        let end = (start + PREPARATION_CHUNK_BYTES + prefix.len() - 1).min(input.len());
        if finder.find_iter(&input[start..end]).any(|relative| {
            let offset = start + relative;
            offset == 0 || matches!(input[offset - 1], b'\r' | b'\n')
        }) {
            return Err(error(
                Refusal::Malformed,
                "Generated wrapper boundary collides with retained MIME content",
            ));
        }
    }
    Ok(())
}

fn verified_references(
    source: &Tree,
    source_policy: &Policy,
    candidate: &Tree,
    candidate_policy: &Policy,
    offsets: &[(Span, usize)],
) -> Result<(), PreparationError> {
    let by_field: BTreeMap<_, _> = candidate
        .nodes
        .iter()
        .enumerate()
        .flat_map(|(id, entity)| {
            entity
                .fields
                .iter()
                .filter(|field| matches!(field.name.as_str(), "content-id" | "content-location"))
                .map(move |field| (field.span.start, id))
        })
        .collect();
    for (id, node) in source.nodes.iter().enumerate() {
        if !source_policy.referenced[id].may_be_used() || !policy::renderable(&node.media) {
            continue;
        }
        let Some(field) = node
            .fields
            .iter()
            .find(|field| matches!(field.name.as_str(), "content-id" | "content-location"))
        else {
            continue;
        };
        let piece = offsets.partition_point(|(span, _)| span.start <= field.span.start);
        let (source_span, offset) = offsets
            .get(piece.checked_sub(1).ok_or_else(internal)?)
            .ok_or_else(internal)?;
        if field.span.end > source_span.end {
            return Err(internal());
        }
        let target = by_field
            .get(&(offset + field.span.start - source_span.start))
            .ok_or_else(internal)?;
        if !candidate_policy.referenced[*target].may_be_used() {
            return Err(internal());
        }
    }
    Ok(())
}

pub(crate) fn prepare(
    input: &[u8],
    source: &Tree,
    policy: &Policy,
    control: &RunControl,
) -> Result<Edited, PreparationError> {
    let facts = DeletionFacts::for_policy(source, policy)?;
    let root = &source.nodes[0];
    let line_break = line_break(input, root);
    let mut changes = Vec::new();
    let stripped_fields = stale_changes(source, &facts, &mut changes, control)?;
    if !facts.roots[0] {
        body_changes(input, source, &facts, &mut changes, control)?;
    }
    let removed = removed_parts(source, policy, input, control)?;
    let rendered = note::render(&removed, line_break);
    let plan = plan(
        input,
        root,
        facts.roots[0],
        changes,
        rendered.bytes,
        line_break,
        control,
    )?;
    let bytes = plan.projection.materialize(input, control)?;
    let offsets = plan.projection.verify(input, &bytes, control)?;
    if let Some((boundary, inner)) = plan.wrapped {
        check_boundary(&bytes[inner], &boundary, control)?;
    }
    let candidate = tree::parse(&bytes, control).map_err(|error| match error {
        PreparationError::Interrupted => error,
        PreparationError::Refused {
            kind: Refusal::LimitExceeded(AdmissionLimit::Source(bound)),
            ..
        } => headroom(bound),
        PreparationError::Refused { .. } => internal(),
    })?;
    let remaining = policy::classify(&bytes, &candidate, control)?;
    if !remaining.removed.is_empty() {
        return Err(internal());
    }
    verified_references(source, policy, &candidate, &remaining, &offsets)?;
    for (claim, detail) in policy.removed.iter().zip(&removed) {
        if decoded_part(&source.nodes[claim.payload], input, control)?
            != detail.decoded_bytes.zip(detail.sha256_decoded)
        {
            return Err(internal());
        }
    }
    if !note::verify(&bytes[plan.note_span], &removed, rendered.facts, line_break) {
        return Err(internal());
    }
    Ok(Edited {
        bytes,
        removed,
        stripped_fields,
        note: rendered.facts,
        anchor: plan.anchor,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Preparation, prepare_message};
    use std::fmt::Write;

    #[test]
    fn retains_the_framing_of_an_emptied_nested_multipart() {
        let source = concat!(
            "Subject: nested\r\nContent-Type: multipart/mixed; boundary=outer\r\n\r\n",
            "--outer\r\nContent-Type: multipart/mixed; boundary=inner\r\nContent-Length: 42\r\n\r\n",
            "Private preamble\r\n--inner\r\nContent-Type: application/pdf\r\n",
            "Content-Disposition: attachment; filename=document.pdf\r\n\r\nfile\r\n",
            "--inner--\r\nPrivate epilogue\r\n--outer--\r\n"
        );
        let control = RunControl::default();
        let Preparation::Edited(copy) = prepare_message(source.as_bytes(), &control).unwrap()
        else {
            panic!("expected a copy")
        };
        let text = std::str::from_utf8(copy.as_bytes()).unwrap();
        assert!(text.contains("Private preamble\r\n--inner\r\nContent-Type: text/plain\r\n\r\n\r\n--inner--\r\nPrivate epilogue\r\n--outer\r\n"));
        assert_eq!(copy.stripped_fields(), ["1:content-length"]);
        assert_eq!(copy.removed()[0].section, "1.1");
        assert!(matches!(
            prepare_message(copy.as_bytes(), &control),
            Ok(Preparation::NoChange(_))
        ));
    }

    #[test]
    fn wrapping_at_the_source_depth_limit_refuses_a_copy_that_cannot_be_reopened() {
        let mut source =
            "Subject: limit\r\nContent-Type: multipart/related; boundary=root\r\n\r\n--root\r\n"
                .to_owned();
        for depth in 1..63 {
            write!(
                source,
                "Content-Type: multipart/mixed; boundary=b{depth}\r\n\r\n--b{depth}\r\n"
            )
            .unwrap();
        }
        source.push_str("Content-Type: text/plain\r\n\r\nBody\r\n");
        for depth in (1..63).rev() {
            write!(source, "--b{depth}--\r\n").unwrap();
        }
        source.push_str("--root\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment\r\n\r\nfile\r\n--root--\r\n");
        let control = RunControl::default();
        let tree = tree::parse(source.as_bytes(), &control).unwrap();
        let policy = policy::classify(source.as_bytes(), &tree, &control).unwrap();
        assert_eq!(policy.removed.len(), 1);
        assert!(matches!(
            prepare_message(source.as_bytes(), &control),
            Err(PreparationError::Refused {
                kind: Refusal::LimitExceeded(AdmissionLimit::CopyGrowth(MimeBound::Nesting)),
                ..
            }),
        ));
    }
}
