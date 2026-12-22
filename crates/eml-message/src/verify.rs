//! Verify independently by walking expected retained bytes, without using edit ranges.
use crate::{
    PreparationError, Refusal, RunControl, error,
    message::{Message, Span},
    plan::{Eligibility, eligibility, stale},
};
use std::collections::BTreeSet;

fn internal() -> PreparationError {
    error(
        Refusal::Internal,
        "Candidate differs from the authorized outer MIME projection",
    )
}

pub(crate) struct Authorization {
    retained: Vec<Span>,
    open_offsets: Vec<usize>,
    closing_offset: usize,
    pub stripped: BTreeSet<String>,
}

pub(crate) fn authorize_deletions(
    source: &Message<'_>,
    claims: &[usize],
    control: &RunControl,
) -> Result<Authorization, PreparationError> {
    let mixed = source.mixed.as_ref().ok_or_else(internal)?;
    let mut retained = Vec::new();
    let mut stripped = BTreeSet::new();
    let mut cursor = 0;
    for field in &source.root.fields {
        control.checkpoint()?;
        if stale(&field.name) {
            retained.push(cursor..field.span.start);
            cursor = field.span.end;
            stripped.insert(field.name.clone());
        }
    }
    retained.push(cursor..mixed.prefix_end);
    let mut offset = retained.iter().map(Span::len).sum::<usize>();
    let mut open_offsets = Vec::new();
    let mut safe = false;
    let mut claims_to_check = claims.iter().copied();
    for (index, child) in mixed.children.iter().enumerate() {
        control.checkpoint()?;
        if matches!(eligibility(&child.node), Eligibility::Attachment) {
            if claims_to_check.next() != Some(index) {
                return Err(internal());
            }
        } else {
            safe |= matches!(child.node.disposition.as_deref(), None | Some("inline"));
            open_offsets.push(offset);
            // Reconstruct from delimiter and entity/framing spans, not the planner's endpoints.
            let span = child.opening.start..child.node.span.end;
            let framing_end = mixed
                .children
                .get(index + 1)
                .map_or(mixed.closing.start, |next| next.opening.start);
            offset += framing_end - span.start;
            retained.extend([span, child.node.span.end..framing_end]);
        }
    }
    if claims.is_empty() || claims_to_check.next().is_some() || !safe {
        return Err(internal());
    }
    for chunk in source.input[mixed.closing.end..].chunks(crate::PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        if !chunk.iter().all(u8::is_ascii_whitespace) {
            return Err(internal());
        }
    }
    retained.push(mixed.closing.start..source.input.len());
    Ok(Authorization {
        retained,
        open_offsets,
        closing_offset: offset,
        stripped,
    })
}

/// Verify the planner's retained offsets against independent authorization
/// while compacting. The write cursor never reaches later unread source bytes.
pub(crate) fn compact_candidate(
    bytes: &mut Vec<u8>,
    edits: &[Span],
    authorization: &Authorization,
    control: &RunControl,
) -> Result<(), PreparationError> {
    crate::plan::check_edit_ranges(bytes.len(), edits)?;
    let mut expected = authorization
        .retained
        .iter()
        .filter(|span| !span.is_empty());
    let mut next = expected.next().cloned();
    let mut scratch = vec![0; crate::PREPARATION_CHUNK_BYTES];
    let mut read = 0;
    let mut written = 0;
    for edit in edits
        .iter()
        .cloned()
        .chain(std::iter::once(bytes.len()..bytes.len()))
    {
        while read < edit.start {
            control.checkpoint()?;
            let authorized = next
                .as_mut()
                .filter(|span| span.start == read)
                .ok_or_else(internal)?;
            let length = scratch.len().min(edit.start - read).min(authorized.len());
            scratch[..length].copy_from_slice(&bytes[authorized.start..authorized.start + length]);
            bytes.copy_within(read..read + length, written);
            #[cfg(test)]
            {
                crate::work_bounds::stage(crate::work_bounds::Stage::CandidateCopy);
                crate::work_bounds::record(crate::work_bounds::Work::Copy, length, control)?;
                crate::work_bounds::stage(crate::work_bounds::Stage::ExactComparison);
                crate::work_bounds::record(crate::work_bounds::Work::Comparison, length, control)?;
            }
            if bytes[written..written + length] != scratch[..length] {
                return Err(internal());
            }
            written += length;
            read += length;
            authorized.start += length;
            if authorized.start == authorized.end {
                next = expected.next().cloned();
            }
        }
        read = edit.end;
    }
    if next.is_some() {
        return Err(internal());
    }
    bytes.truncate(written);
    Ok(())
}

#[cfg(test)]
pub(crate) fn verify_candidate(
    source: &Message<'_>,
    authorization: &Authorization,
    candidate: &[u8],
    control: &RunControl,
) -> Result<(), PreparationError> {
    #[cfg(test)]
    crate::work_bounds::stage(crate::work_bounds::Stage::ExactComparison);
    let mut cursor = 0;
    for span in &authorization.retained {
        control.checkpoint()?;
        for chunk in source.input[span.clone()].chunks(crate::PREPARATION_CHUNK_BYTES) {
            control.checkpoint()?;
            let end = cursor + chunk.len();
            if candidate.get(cursor..end) != Some(chunk) {
                return Err(internal());
            }
            #[cfg(test)]
            crate::work_bounds::record(crate::work_bounds::Work::Comparison, chunk.len(), control)?;
            cursor = end;
        }
    }
    if cursor != candidate.len() {
        return Err(internal());
    }
    verify_framing(authorization, candidate, control)
}

pub(crate) fn verify_framing(
    authorization: &Authorization,
    candidate: &[u8],
    control: &RunControl,
) -> Result<(), PreparationError> {
    #[cfg(test)]
    crate::work_bounds::stage(crate::work_bounds::Stage::CandidateParse);
    let parsed = match crate::message::parse(candidate, control) {
        Ok(value) => value,
        Err(PreparationError::Interrupted) => return Err(PreparationError::Interrupted),
        Err(_) => return Err(internal()),
    };
    let mixed = parsed.mixed.as_ref().ok_or_else(internal)?;
    if mixed.closing.start != authorization.closing_offset
        || !mixed
            .children
            .iter()
            .map(|child| child.opening.start)
            .eq(authorization.open_offsets.iter().copied())
    {
        return Err(internal());
    }
    #[cfg(test)]
    crate::work_bounds::stage(crate::work_bounds::Stage::FixedPoint);
    if crate::plan::build(&parsed, control)?.0.is_some() {
        return Err(internal());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOT: &[u8] =
        b"Subject: Verify\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\npreamble\r\n";
    const BODY: &[u8] = b"--B\r\n\r\nbody\r\n";
    const RESOURCE: &[u8] =
        b"--B\r\nContent-Disposition: attachment\r\nContent-ID:\r\n\r\nresource\r\n";
    const OPAQUE: &[u8] = b"--B\r\nContent-Type: multipart/signed\r\n\r\nopaque\r\n";
    const FILE: &[u8] = b"--B\r\nContent-Disposition: attachment\r\n\r\nfile\r\n";
    const END: &[u8] = b"--B-- \t\r\n \r\n";

    #[test]
    fn forged_claims_cannot_delete_resources_or_reorder_duplicate_or_skip_attachments() {
        let wire = [ROOT, BODY, RESOURCE, OPAQUE, FILE, FILE, END].concat();
        let control = RunControl::default();
        let source = crate::message::parse(&wire, &control).unwrap();
        assert!(authorize_deletions(&source, &[3, 4], &control).is_ok());
        for claims in [
            &[1, 3, 4][..],
            &[2, 3, 4],
            &[4, 3],
            &[3, 3, 4],
            &[3],
            &[4],
            &[],
        ] {
            assert!(
                authorize_deletions(&source, claims, &control).is_err(),
                "{claims:?}"
            );
        }
    }

    #[test]
    fn in_place_writer_refuses_offsets_that_remove_a_surviving_entity() {
        let wire = [ROOT, BODY, FILE, END].concat();
        let control = RunControl::default();
        let source = crate::message::parse(&wire, &control).unwrap();
        let auth = authorize_deletions(&source, &[1], &control).unwrap();
        let expected = [ROOT, BODY, END].concat();
        let actual_edit = ROOT.len() + BODY.len()..wire.len() - END.len();
        let mut candidate = wire.clone();
        compact_candidate(
            &mut candidate,
            std::slice::from_ref(&actual_edit),
            &auth,
            &control,
        )
        .unwrap();
        assert_eq!(candidate, expected);
        assert!(
            compact_candidate(
                &mut wire.clone(),
                std::slice::from_ref(&(ROOT.len()..actual_edit.start)),
                &auth,
                &control
            )
            .is_err()
        );
    }

    #[test]
    fn verifier_rejects_candidate_bytes_outside_permitted_projection() {
        let wire = [ROOT, BODY, RESOURCE, OPAQUE, FILE, END].concat();
        let control = RunControl::default();
        let source = crate::message::parse(&wire, &control).unwrap();
        let authorized = authorize_deletions(&source, &[3], &control).unwrap();
        let exact = [ROOT, BODY, RESOURCE, OPAQUE, END].concat();
        verify_candidate(&source, &authorized, &exact, &control).unwrap();
        let mut altered = exact.clone();
        altered[ROOT.len() + BODY.len() - 3] ^= 1;
        for candidate in [
            altered,
            [ROOT, BODY, OPAQUE, END].concat(),
            [ROOT, BODY, RESOURCE, END].concat(),
            [ROOT, BODY, RESOURCE, RESOURCE, OPAQUE, END].concat(),
            [ROOT, BODY, OPAQUE, RESOURCE, END].concat(),
            [exact.as_slice(), b"x"].concat(),
            [ROOT, BODY, RESOURCE, OPAQUE, &END[1..]].concat(),
            [ROOT, BODY, RESOURCE, OPAQUE, &END[..END.len() - 3]].concat(),
        ] {
            assert!(verify_candidate(&source, &authorized, &candidate, &control).is_err());
        }
    }
}
