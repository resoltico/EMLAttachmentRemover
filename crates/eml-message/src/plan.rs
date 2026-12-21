//! Classify direct entities, then construct the deletions for an admitted edit.
use crate::{
    PreparationError, Refusal, Retention, RunControl, error,
    message::{Message, Node, Span},
};
use std::collections::BTreeSet;
pub(crate) const CONTAINER_STALE: &[&str] = &["content-length", "lines", "content-md5"];
pub(crate) const ROOT_STALE: &[&str] = &[
    "dkim-signature",
    "domainkey-signature",
    "arc-seal",
    "arc-message-signature",
    "arc-authentication-results",
    "x-ms-has-attach",
];

pub(crate) struct Plan {
    pub claims: Vec<usize>,
    pub edits: Vec<Span>,
    pub stripped: BTreeSet<String>,
}
pub(crate) enum Eligibility {
    Attachment,
    Resource,
    UnknownDisposition,
    Content,
    NamedContent,
}
pub(crate) fn eligibility(node: &Node) -> Eligibility {
    match node.disposition.as_deref() {
        Some("attachment")
            if node
                .fields
                .iter()
                .any(|field| matches!(field.name.as_str(), "content-id" | "content-location")) =>
        {
            Eligibility::Resource
        }
        Some("attachment") => Eligibility::Attachment,
        Some("inline") => Eligibility::Content,
        Some(_) => Eligibility::UnknownDisposition,
        None if node.filename.is_some() => Eligibility::NamedContent,
        None => Eligibility::Content,
    }
}
pub(crate) fn stale(name: &str) -> bool {
    CONTAINER_STALE.contains(&name) || ROOT_STALE.contains(&name)
}
fn internal() -> PreparationError {
    error(
        Refusal::Internal,
        "Deletion plan is not a valid source-bound edit",
    )
}
pub(crate) fn build(
    message: &Message<'_>,
    control: &RunControl,
) -> Result<(Option<Plan>, Retention), PreparationError> {
    let Some(mixed) = &message.mixed else {
        return Ok((
            None,
            Retention {
                opaque_root: true,
                ..Retention::default()
            },
        ));
    };
    let mut retention = Retention::default();
    let mut plan = Plan {
        claims: Vec::new(),
        edits: Vec::new(),
        stripped: BTreeSet::new(),
    };
    let mut safe = false;
    for (index, child) in mixed.children.iter().enumerate() {
        control.checkpoint()?;
        match eligibility(&child.node) {
            Eligibility::Attachment => {
                plan.claims.push(index);
                continue;
            }
            Eligibility::Resource => retention.possible_resources += 1,
            Eligibility::UnknownDisposition => retention.unknown_dispositions += 1,
            Eligibility::NamedContent => {
                retention.filename_only += 1;
                safe = true;
            }
            Eligibility::Content => safe = true,
        }
        let media = &child.node.media;
        if media.starts_with("multipart/") || media.starts_with("message/") {
            retention.opaque_compounds += 1;
        }
    }
    if plan.claims.is_empty() {
        return Ok((None, retention));
    }
    if !safe {
        return Err(error(
            Refusal::NoSafeCopy,
            "No direct child with absent or inline disposition would survive",
        ));
    }
    if has_epilogue_content(&message.input[mixed.closing.end..], control)? {
        return Err(error(
            Refusal::TrailingContent,
            "Non-whitespace content follows the outer closing delimiter",
        ));
    }
    for field in &message.root.fields {
        if stale(&field.name) {
            plan.edits.push(field.span.clone());
            plan.stripped.insert(field.name.clone());
        }
    }
    for &claim in &plan.claims {
        let child = &mixed.children[claim];
        plan.edits.push(child.opening.start..child.next_delimiter);
    }
    check_edit_ranges(message.input.len(), &plan.edits)?;
    for edits in plan.edits.chunk_by(|left, right| left.end == right.start) {
        let start = edits[0].start;
        let end = edits[edits.len() - 1].end;
        if start > 0 && message.input[start - 1] == b'\r' && message.input.get(end) == Some(&b'\n')
        {
            return Err(error(
                Refusal::Malformed,
                "Removing authorized spans would merge retained MIME line endings",
            ));
        }
    }
    Ok((Some(plan), retention))
}

/// Guard actual edit arithmetic; permission and ownership are independently reconstructed.
pub(crate) fn check_edit_ranges(input_len: usize, edits: &[Span]) -> Result<(), PreparationError> {
    let mut previous_end = 0;
    for span in edits {
        if span.start < previous_end || span.start >= span.end || span.end > input_len {
            return Err(internal());
        }
        previous_end = span.end;
    }
    Ok(())
}
pub(crate) fn apply(
    input: &[u8],
    edits: &[Span],
    control: &RunControl,
) -> Result<Vec<u8>, PreparationError> {
    check_edit_ranges(input.len(), edits)?;
    let removed = edits.iter().try_fold(0usize, |sum, span| {
        sum.checked_add(span.len()).ok_or_else(internal)
    })?;
    let mut output = Vec::with_capacity(input.len().checked_sub(removed).ok_or_else(internal)?);
    let mut cursor = 0;
    for span in edits
        .iter()
        .cloned()
        .chain(std::iter::once(input.len()..input.len()))
    {
        for chunk in input[cursor..span.start].chunks(crate::PREPARATION_CHUNK_BYTES) {
            control.checkpoint()?;
            output.extend_from_slice(chunk);
            #[cfg(test)]
            crate::work_bounds::record(crate::work_bounds::Work::Copy, chunk.len(), control)?;
        }
        cursor = span.end;
    }
    Ok(output)
}
fn has_epilogue_content(bytes: &[u8], control: &RunControl) -> Result<bool, PreparationError> {
    for chunk in bytes.chunks(crate::PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        #[cfg(test)]
        crate::work_bounds::record(
            crate::work_bounds::Work::Classification,
            chunk.len(),
            control,
        )?;
        if chunk.iter().any(|b| !b.is_ascii_whitespace()) {
            return Ok(true);
        }
    }
    Ok(false)
}
