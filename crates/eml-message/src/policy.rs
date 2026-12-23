//! Classification and removal spans derived from MIME structure and references.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::{
    KeepReason, KeptPart, PreparationError, RemovalReason, RunControl, references,
    tree::{self, Body, Entity, OpaqueReason, Span, Tree},
};

pub(crate) struct Removal {
    pub(crate) entity: usize,
    pub(crate) payload: usize,
    pub(crate) reason: RemovalReason,
}

pub(crate) struct Policy {
    pub(crate) removed: Vec<Removal>,
    pub(crate) deleted: Vec<usize>,
    pub(crate) kept: Vec<KeptPart>,
    pub(crate) attachments_kept: bool,
    pub(crate) referenced: Vec<references::Reference>,
}

#[derive(Clone, Copy)]
enum Decision {
    Keep(Option<KeepReason>),
    Remove(RemovalReason),
    Descend,
}

pub(crate) fn renderable(media: &str) -> bool {
    media == "text/css"
        || ["image/", "font/", "audio/", "video/", "multipart/"]
            .iter()
            .any(|main| media.starts_with(main))
}

pub(crate) fn mixed(media: &str) -> bool {
    media.starts_with("multipart/")
        && !matches!(
            media,
            "multipart/alternative"
                | "multipart/related"
                | "multipart/report"
                | "multipart/digest"
                | "multipart/parallel"
                | "multipart/signed"
                | "multipart/encrypted"
        )
}

const CONVENTIONAL_PREAMBLE: &[u8] = b"This is a multi-part message in MIME format.";

struct Position {
    body: bool,
    protected: bool,
    signature: bool,
}

fn positions(tree: &Tree, control: &RunControl) -> Result<Vec<Position>, PreparationError> {
    let mut positions = Vec::<Position>::with_capacity(tree.nodes.len());
    let mut related_roots = vec![None; tree.nodes.len()];
    for (id, entity) in tree.nodes.iter().enumerate() {
        control.checkpoint()?;
        if entity.media == "multipart/related"
            && let Body::Multipart { children, .. } = &entity.body
        {
            related_roots[id] = entity
                .related_start
                .as_deref()
                .and_then(|start| {
                    children.iter().copied().find(|&child| {
                        tree.nodes[child]
                            .content_id
                            .as_deref()
                            .is_some_and(|content_id| content_id.eq_ignore_ascii_case(start))
                    })
                })
                .or_else(|| children.first().copied());
        }
        let mut position = Position {
            body: id == entity.scope,
            protected: false,
            signature: false,
        };
        if let Some(parent_id) = entity.parent {
            let parent = &tree.nodes[parent_id];
            let parent_position = &positions[parent_id];
            position.protected =
                parent_position.protected || parent.opaque == Some(OpaqueReason::Signed);
            position.signature = parent_position.signature
                || parent.opaque == Some(OpaqueReason::Signed)
                    && matches!(&parent.body, Body::Multipart { children, .. } if children.first() != Some(&id));
            if parent_position.body
                && let Body::Multipart { children, .. } = &parent.body
            {
                position.body = parent.media == "multipart/alternative"
                    || related_roots[parent_id] == Some(id)
                    || (mixed(&parent.media) || parent.opaque == Some(OpaqueReason::Signed))
                        && children.first() == Some(&id);
            }
        }
        positions.push(position);
    }
    Ok(positions)
}

fn body_attachment(tree: &Tree, entity: &Entity) -> bool {
    entity.attached()
        && entity.filename.is_some()
        && entity
            .parent
            .is_some_and(|parent| mixed(&tree.nodes[parent].media))
}

fn classify_entity(
    tree: &Tree,
    id: usize,
    body: bool,
    calendar_alternative: bool,
    referenced: bool,
) -> Decision {
    let entity = &tree.nodes[id];
    let message_root = entity.scope == id;
    let text = entity.media.starts_with("text/");
    let calendar = entity.media == "text/calendar";
    if tree::in_report(tree, entity) {
        return Decision::Keep(Some(KeepReason::Report));
    }
    match entity.opaque {
        Some(OpaqueReason::Signed) => return Decision::Keep(Some(KeepReason::Protected)),
        Some(OpaqueReason::Encrypted) => return Decision::Keep(Some(KeepReason::Encrypted)),
        Some(OpaqueReason::EncodedForward) => {
            return Decision::Keep(Some(KeepReason::EncodedForward));
        }
        Some(OpaqueReason::AttachedMultipart) | None => (),
    }
    if calendar && (!calendar_alternative || body && !body_attachment(tree, entity)) {
        return Decision::Keep(Some(KeepReason::Calendar));
    }
    if message_root
        && matches!(entity.body, Body::Leaf)
        && (entity.attached() || !text && !entity.media.starts_with("message/"))
    {
        return Decision::Remove(RemovalReason::Attachment);
    }
    if text && body && matches!(entity.body, Body::Leaf) {
        return if body_attachment(tree, entity) {
            Decision::Remove(RemovalReason::Attachment)
        } else {
            Decision::Keep(None)
        };
    }
    if referenced && renderable(&entity.media) {
        return Decision::Keep(Some(KeepReason::Referenced));
    }
    match entity.body {
        Body::Multipart { .. } | Body::Message { .. } => Decision::Descend,
        Body::Opaque => Decision::Remove(RemovalReason::Attachment),
        Body::Leaf if entity.attached() || text && entity.filename.is_some() => {
            Decision::Remove(RemovalReason::Attachment)
        }
        Body::Leaf if !text && (entity.filename.is_some() || !body) => {
            Decision::Remove(RemovalReason::UnreferencedFile)
        }
        Body::Leaf => Decision::Keep(None),
    }
}

fn removal_reason(
    entity: &Entity,
    reference: references::Reference,
    reason: RemovalReason,
) -> RemovalReason {
    if reference == references::Reference::Confirmed && !renderable(&entity.media) {
        RemovalReason::ReferencedNotShown
    } else {
        reason
    }
}

fn nonblank(input: &[u8], span: &Span, control: &RunControl) -> Result<bool, PreparationError> {
    for chunk in input[span.clone()].chunks(crate::PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        if chunk.iter().any(|byte| !byte.is_ascii_whitespace()) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn notable_framing(mut bytes: &[u8], control: &RunControl) -> Result<bool, PreparationError> {
    while !bytes.is_empty() {
        control.checkpoint()?;
        let chunk = &bytes[..bytes.len().min(crate::PREPARATION_CHUNK_BYTES)];
        if let Some(start) = chunk.iter().position(|byte| !byte.is_ascii_whitespace()) {
            let text = &bytes[start..];
            return match text.split_at_checked(CONVENTIONAL_PREAMBLE.len()) {
                Some((prefix, suffix)) if prefix.eq_ignore_ascii_case(CONVENTIONAL_PREAMBLE) => {
                    nonblank(suffix, &(0..suffix.len()), control)
                }
                _ => Ok(true),
            };
        }
        bytes = &bytes[chunk.len()..];
    }
    Ok(false)
}

fn framing_has_mime_headers(bytes: &[u8], control: &RunControl) -> Result<bool, PreparationError> {
    const FIELDS: [&[u8]; 2] = [b"content-type:", b"content-disposition:"];
    let mut offset = 0;
    for chunk in bytes.chunks(crate::PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        for start in memchr::memchr2_iter(b'c', b'C', chunk).map(|local| local + offset) {
            if (start == 0 || matches!(bytes[start - 1], b'\r' | b'\n'))
                && FIELDS.iter().any(|field| {
                    bytes
                        .get(start..start + field.len())
                        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(field))
                })
            {
                return Ok(true);
            }
        }
        offset += chunk.len();
    }
    Ok(false)
}

fn kept_part(entity: &Entity, reason: KeepReason, span: &Span) -> KeptPart {
    let framing = matches!(reason, KeepReason::Preamble | KeepReason::Epilogue);
    KeptPart {
        section: entity.section.clone(),
        content_type: entity.media.clone(),
        filename: if framing {
            None
        } else {
            entity.filename.clone()
        },
        encoded_bytes: span.len() as u64,
        reason,
    }
}

pub(crate) fn classify(
    input: &[u8],
    tree: &Tree,
    control: &RunControl,
) -> Result<Policy, PreparationError> {
    let positions = positions(tree, control)?;
    let count = tree.nodes.len();
    let mut calendar_alternatives = vec![false; count];
    for (id, entity) in tree.nodes.iter().enumerate() {
        if positions[id].body
            && !positions[id].signature
            && entity.media == "text/calendar"
            && !body_attachment(tree, entity)
        {
            calendar_alternatives[entity.scope] = true;
        }
    }
    let initial: Vec<_> = tree
        .nodes
        .iter()
        .enumerate()
        .map(|(id, entity)| {
            !positions[id].signature
                && matches!(
                    classify_entity(
                        tree,
                        id,
                        positions[id].body,
                        calendar_alternatives[entity.scope],
                        false
                    ),
                    Decision::Keep(_)
                )
        })
        .collect();
    let referenced = references::resolve(input, tree, &initial, control)?;
    let decisions: Vec<_> = tree
        .nodes
        .iter()
        .enumerate()
        .map(|(id, entity)| {
            classify_entity(
                tree,
                id,
                positions[id].body,
                calendar_alternatives[entity.scope],
                referenced[id].may_be_used(),
            )
        })
        .collect();

    let mut policy = Policy {
        removed: Vec::new(),
        deleted: Vec::new(),
        kept: Vec::new(),
        attachments_kept: false,
        referenced,
    };
    let mut drop_subtree = vec![false; count];
    let mut untouched = vec![false; count];
    let mut framing = vec![(false, false); count];
    for (id, entity) in tree.nodes.iter().enumerate() {
        control.checkpoint()?;
        if let Some((preamble, epilogue)) = entity.framing() {
            framing[id] = (
                nonblank(input, preamble, control)?,
                nonblank(input, epilogue, control)?,
            );
        }
        let kept_ancestor = entity.parent.is_some_and(|parent| untouched[parent]);
        untouched[id] = kept_ancestor || matches!(decisions[id], Decision::Keep(_));
    }

    // Collapse removable subtrees only after recording what each leaf means.
    // A nonblank preamble or epilogue requires retaining its enclosing entity.
    let mut removals: Vec<Option<(usize, RemovalReason)>> = vec![None; count];
    for (id, entity) in tree.nodes.iter().enumerate().rev() {
        control.checkpoint()?;
        if untouched[id] || positions[id].protected {
            continue;
        }
        if let Decision::Remove(reason) = decisions[id] {
            drop_subtree[id] = true;
            removals[id] = Some((id, removal_reason(entity, policy.referenced[id], reason)));
            continue;
        }
        match &entity.body {
            Body::Message { inner } if drop_subtree[*inner] => {
                if let Some((payload, reason)) = removals[*inner].take() {
                    drop_subtree[id] = true;
                    let reason = if reason == RemovalReason::ReferencedNotShown {
                        reason
                    } else {
                        removal_reason(entity, policy.referenced[id], RemovalReason::Attachment)
                    };
                    removals[id] = Some((payload, reason));
                }
            }
            Body::Multipart { children, .. }
                if entity.scope != id
                    && framing[id] == (false, false)
                    && children.iter().all(|&child| drop_subtree[child]) =>
            {
                drop_subtree[id] = true;
            }
            Body::Leaf | Body::Opaque | Body::Message { .. } | Body::Multipart { .. } => (),
        }
    }

    let mut deleted_ancestor = vec![false; count];
    for (id, entity) in tree.nodes.iter().enumerate() {
        control.checkpoint()?;
        let already_deleted = entity.parent.is_some_and(|parent| deleted_ancestor[parent]);
        deleted_ancestor[id] = already_deleted || drop_subtree[id];
        if let Some((payload, reason)) = removals[id] {
            policy.removed.push(Removal {
                entity: id,
                payload,
                reason,
            });
        }
        if drop_subtree[id] && !already_deleted {
            policy.deleted.push(id);
        }
        if deleted_ancestor[id] || positions[id].signature {
            continue;
        }
        let kept = match decisions[id] {
            Decision::Remove(_) | Decision::Descend if positions[id].protected => {
                matches!(decisions[id], Decision::Remove(_)).then_some(KeepReason::Protected)
            }
            Decision::Keep(reason) => reason,
            Decision::Remove(_) | Decision::Descend => None,
        };
        if let Some(reason) = kept {
            policy.attachments_kept |= reason == KeepReason::EncodedForward
                || reason == KeepReason::Protected && matches!(decisions[id], Decision::Remove(_));
            if matches!(entity.body, Body::Leaf | Body::Opaque) {
                policy.kept.push(kept_part(entity, reason, &entity.span));
            }
        }
        if let Some((preamble, epilogue)) = entity.framing() {
            let (has_preamble, has_epilogue) = framing[id];
            for (exists, span, reason) in [
                (has_preamble, preamble, KeepReason::Preamble),
                (has_epilogue, epilogue, KeepReason::Epilogue),
            ] {
                if exists && notable_framing(&input[span.clone()], control)? {
                    policy.attachments_kept |=
                        framing_has_mime_headers(&input[span.clone()], control)?;
                    policy.kept.push(kept_part(entity, reason, span));
                }
            }
        }
    }
    Ok(policy)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undecodable_html_does_not_confirm_a_reference_to_a_removed_file() {
        let input = concat!(
            "Content-Type: multipart/related; boundary=X\r\n\r\n",
            "--X\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: base64\r\n\r\n!\r\n",
            "--X\r\nContent-Type: application/pdf; name=info.pdf\r\nContent-ID: <pdf@example.test>\r\n\r\nfile\r\n",
            "--X\r\nContent-Type: image/png; name=logo.png\r\nContent-ID: <image@example.test>\r\n\r\nimage\r\n",
            "--X--\r\n",
        );
        let control = RunControl::default();
        let tree = tree::parse(input.as_bytes(), &control).unwrap();
        let policy = classify(input.as_bytes(), &tree, &control).unwrap();
        assert_eq!(policy.removed.len(), 1);
        assert_eq!(policy.removed[0].reason, RemovalReason::UnreferencedFile);
        assert_eq!(policy.kept.len(), 1);
        assert_eq!(policy.kept[0].content_type, "image/png");
    }

    #[test]
    fn a_nested_container_with_epilogue_cannot_collapse() {
        let message = b"Content-Type: multipart/mixed; boundary=X\r\n\r\n\
            --X\r\nContent-Type: text/plain\r\n\r\nouter body\r\n\
            --X\r\nContent-Type: multipart/mixed; boundary=I\r\n\r\n\
            --I\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment\r\n\r\nfile\r\n\
            --I--\r\nList footer\r\n--X--\r\n";
        let control = RunControl::default();
        let tree = tree::parse(message, &control).unwrap();
        let result = classify(message, &tree, &control).unwrap();
        assert_eq!(result.removed.len(), 1);
        assert_eq!(result.deleted.len(), 1);
        assert_eq!(tree.removal_section(result.deleted[0]), "2.1");
        assert_eq!(result.kept[0].section, "2");
        assert_eq!(result.kept[0].reason, KeepReason::Epilogue);
    }

    #[test]
    fn a_named_calendar_in_first_child_position_does_not_count_as_its_own_alternative() {
        let message = b"Content-Type: multipart/mixed; boundary=X\r\n\r\n\
            --X\r\nContent-Type: text/calendar\r\nContent-Disposition: attachment; filename=invite.ics\r\n\r\nmeeting\r\n\
            --X\r\nContent-Disposition: attachment; filename=other.txt\r\n\r\nother\r\n--X--\r\n";
        let control = RunControl::default();
        let tree = tree::parse(message, &control).unwrap();
        let result = classify(message, &tree, &control).unwrap();
        assert_eq!(result.removed.len(), 1);
        assert_eq!(tree.removal_section(result.removed[0].entity), "2");
        assert_eq!(result.kept[0].section, "1");
        assert_eq!(result.kept[0].reason, KeepReason::Calendar);
    }
}
