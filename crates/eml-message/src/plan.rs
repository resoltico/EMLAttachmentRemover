//! Source-bound deletion planning; independent permission is in verify.rs.
use crate::{
    PreparationError, Refusal, RemovalReason, RunControl, error, grammar,
    message::{Child, Kind, Message, PROTECTED, Span, UNSUPPORTED_BODY_MEDIA},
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Claim {
    pub id: usize,
    pub reason: RemovalReason,
}
pub(crate) struct Plan {
    pub claims: Vec<Claim>,
    pub edits: Vec<Span>,
    pub stripped: BTreeSet<String>,
}
fn internal() -> PreparationError {
    error(
        Refusal::Internal,
        "Deletion plan is not a valid source-bound edit",
    )
}
fn related_root(
    message: &Message<'_>,
    id: usize,
    children: &[Child],
) -> Result<usize, PreparationError> {
    let Some(grammar::DecodedParameter { bytes: start, .. }) =
        grammar::parameter_value(&message.nodes[id].content_type.parameters, b"start", true)?
    else {
        return children.first().map(|child| child.id).ok_or_else(internal);
    };
    let target = grammar::identifier(&start)?;
    let mut selected = None;
    for child in children {
        let mut ids = message.nodes[child.id]
            .fields
            .iter()
            .filter(|field| field.name == "content-id");
        let first = ids.next();
        if ids.next().is_some() {
            return Err(internal());
        }
        if first
            .map(|field| grammar::identifier(&field.value))
            .transpose()?
            .as_ref()
            == Some(&target)
            && selected.replace(child.id).is_some()
        {
            return Err(internal());
        }
    }
    selected.ok_or_else(internal)
}
fn named_text(node: &crate::message::Node) -> bool {
    !node.root
        && node.filename.is_some()
        && matches!(node.media.as_str(), "text/plain" | "text/html")
}
fn visit(
    message: &Message<'_>,
    id: usize,
    body_position: bool,
    plan: &mut Plan,
    control: &RunControl,
) -> Result<(bool, bool), PreparationError> {
    control.checkpoint()?;
    #[cfg(test)]
    crate::work_bounds::record(crate::work_bounds::Work::Node, 1, control)?;
    let node = &message.nodes[id];
    let text_in_body_position =
        body_position && matches!(node.media.as_str(), "text/plain" | "text/html");
    if (!text_in_body_position && named_text(node))
        || (!node.root
            && node.disposition.as_deref().is_some_and(|token| {
                token == "attachment" || (!text_in_body_position && token != "inline")
            }))
    {
        plan.claims.push(Claim {
            id,
            reason: RemovalReason::Attachment,
        });
        return Ok((false, true));
    }
    if UNSUPPORTED_BODY_MEDIA.contains(&node.media.as_str()) {
        return Err(internal());
    }
    if PROTECTED.contains(&node.media.as_str()) {
        return Err(error(
            Refusal::Protected,
            "Protected MIME reached by planner",
        ));
    }
    if matches!(node.media.as_str(), "text/plain" | "text/html") {
        return Ok((true, false));
    }
    let (keep, changed) = match &node.kind {
        Kind::Multipart {
            children, epilogue, ..
        } => {
            let selected = if node.media == "multipart/related" {
                Some(related_root(message, id, children)?)
            } else {
                None
            };
            let mut keep = false;
            let mut changed = false;
            for (index, child) in children.iter().enumerate() {
                let before = plan.edits.len();
                let (child_keep, child_changed) = if selected
                    .is_some_and(|selected| selected != child.id)
                    && !named_text(&message.nodes[child.id])
                {
                    plan.claims.push(Claim {
                        id: child.id,
                        reason: RemovalReason::RelatedResource,
                    });
                    (false, true)
                } else {
                    let child_position = body_position
                        && match node.media.as_str() {
                            "multipart/alternative" => true,
                            "multipart/related" => selected == Some(child.id),
                            "multipart/digest" | "multipart/parallel" => false,
                            _ => index == 0,
                        };
                    visit(message, child.id, child_position, plan, control)?
                };
                if !child_keep {
                    plan.edits.truncate(before);
                    plan.edits.push(child.deletion.clone());
                }
                keep |= child_keep;
                changed |= child_changed;
            }
            if !epilogue.is_empty() {
                plan.edits.push(epilogue.clone());
                changed = true;
                if has_epilogue_content(&message.input[epilogue.clone()], control)? {
                    plan.claims.push(Claim {
                        id,
                        reason: RemovalReason::AfterMessageEnd,
                    });
                }
            }
            (keep, changed)
        }
        Kind::Message(child) => visit(message, *child, true, plan, control)?,
        _ => {
            if id != 0 {
                plan.claims.push(Claim {
                    id,
                    reason: RemovalReason::NonBodyPart,
                });
            }
            (false, true)
        }
    };
    if keep && changed {
        strip_stale_fields(message.input, node, plan)?;
    }
    Ok((keep, changed))
}

fn strip_stale_fields(
    input: &[u8],
    node: &crate::message::Node,
    plan: &mut Plan,
) -> Result<(), PreparationError> {
    let first_edit = plan.edits.len();
    for field in &node.fields {
        if CONTAINER_STALE.contains(&field.name.as_str())
            || (node.root && ROOT_STALE.contains(&field.name.as_str()))
        {
            plan.edits.push(field.span.clone());
            plan.stripped.insert(field.name.clone());
        }
    }
    // A run of adjacent deletions creates one splice. A bare CR and LF on
    // opposite sides of the splice would reparse as one physical line break.
    for edits in plan.edits[first_edit..].chunk_by(|left, right| left.end == right.start) {
        let start = edits[0].start;
        let end = edits[edits.len() - 1].end;
        if start > 0 && input[start - 1] == b'\r' && input.get(end) == Some(&b'\n') {
            return Err(error(
                Refusal::Malformed,
                "Removing stale fields would merge retained MIME line endings",
            ));
        }
    }
    Ok(())
}

pub(crate) fn build(message: &Message<'_>, control: &RunControl) -> Result<Plan, PreparationError> {
    let mut plan = Plan {
        claims: Vec::new(),
        edits: Vec::new(),
        stripped: BTreeSet::new(),
    };
    if !visit(message, 0, true, &mut plan, control)?.0 {
        return Err(error(
            Refusal::NoBody,
            "No supported text body entity remains",
        ));
    }
    plan.edits.sort_by_key(|span| span.start);
    check_edit_ranges(message.input.len(), &plan.edits)?;
    Ok(plan)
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn edit_guard_rejects_empty_reverse_overlap_and_out_of_bounds() {
        for spans in [
            vec![(2, 2)],
            vec![(4, 3)],
            vec![(8, 11)],
            vec![(1, 5), (4, 6)],
            vec![(5, 6), (1, 2)],
        ] {
            let spans: Vec<_> = spans.into_iter().map(|(start, end)| start..end).collect();
            assert!(check_edit_ranges(10, &spans).is_err(), "{spans:?}");
        }
        assert!(check_edit_ranges(10, &[0..1, 1..2, 9..10]).is_ok());
        assert!(check_edit_ranges(0, &[]).is_ok());
    }
}
