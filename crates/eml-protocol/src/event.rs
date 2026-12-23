//! Projection from core observations to their shared wire schema.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::records::*;
use eml_core::{
    AddressState, AdmissionLimit, CleanupReceipt, CleanupState, Counts, Event, ExistingObservation,
    FailureEffect, FolderRefusal, Identity, ItemEvent, ItemOutcome, KeptPart, KnownSource,
    MessageMetadata, MimeBound, NamespaceObservation, OperationFailure, PlanAction, PublishedCopy,
    RemovedPart, RunOutcome, RunStart, SyncMethod, SyncReceipt, SyncState,
};
use std::fmt::Write as _;
use std::io;

pub(super) const PROGRAM: &str = crate::PROGRAM_ID;
pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(super) fn count(value: usize) -> u32 {
    u32::try_from(value).expect("core observation counts fit protocol counters")
}

fn error(value: &OperationFailure, section: Option<&str>) -> ErrorRecord {
    const DETAIL_BYTES: usize = 256;
    let suffix = value
        .native_diagnostic()
        .map_or_else(String::new, |native| format!(" ({native})"));
    let detail = value.detail();
    let remaining = DETAIL_BYTES.saturating_sub(suffix.len());
    let prefix = &detail[..detail.floor_char_boundary(remaining.min(detail.len()))];
    ErrorRecord {
        code: value.code().as_str().into(),
        phase: value.phase(),
        detail: format!("{prefix}{suffix}"),
        section: section.map(str::to_owned).into(),
        limit: value.mime_limit().map(limit_record).into(),
    }
}

fn limit_record(value: AdmissionLimit) -> LimitRecord {
    let (kind, bound) = match value {
        AdmissionLimit::Source(bound) => {
            let kind = match bound {
                MimeBound::MessageBytes => LimitKind::MessageBytes,
                MimeBound::Parts => LimitKind::Parts,
                MimeBound::Nesting => LimitKind::Nesting,
                MimeBound::HeaderBytes => LimitKind::HeaderBytes,
                MimeBound::TotalHeaderBytes => LimitKind::TotalHeaderBytes,
                MimeBound::HeaderFields => LimitKind::HeaderFields,
                MimeBound::TotalHeaderFields => LimitKind::TotalHeaderFields,
                MimeBound::CommentNesting => LimitKind::CommentNesting,
                MimeBound::MediaTokenBytes => LimitKind::MediaTokenBytes,
                MimeBound::Parameters => LimitKind::Parameters,
                MimeBound::TotalParameters => LimitKind::TotalParameters,
                MimeBound::ContinuationIndex => LimitKind::ContinuationIndex,
            };
            (kind, bound)
        }
        AdmissionLimit::CopyGrowth(bound) => (LimitKind::CopyGrowth, bound),
    };
    LimitRecord {
        kind,
        max: bound.max() as u64,
    }
}

fn identity(value: Identity) -> IdentityRecord {
    let (kind, value) = match value {
        Identity::Posix { device, inode } => ("posix", format!("{device}:{inode}")),
        Identity::Windows { volume, file } => {
            let mut value = format!("{volume:016X}:");
            for byte in file {
                write!(&mut value, "{byte:02X}").expect("writing to String cannot fail");
            }
            ("windows", value)
        }
        Identity::WindowsFat { volume, index } => {
            ("windows-fat", format!("{volume:032X}:{index:016X}"))
        }
    };
    IdentityRecord {
        kind: kind.into(),
        value,
    }
}

fn sync(receipt: Option<SyncReceipt>) -> SyncRecord {
    let Some(receipt) = receipt else {
        return SyncRecord {
            method: SynchronizationMethod::NotRequested,
            state: Synchronization::NotAttempted,
            native_code: Nullable::Null(()),
        };
    };
    SyncRecord {
        method: match receipt.method {
            SyncMethod::Fsync | SyncMethod::FsyncFullfsyncUnsupported => {
                SynchronizationMethod::Fsync
            }
            SyncMethod::FsyncFullfsync => SynchronizationMethod::FullFsync,
            SyncMethod::FlushFileBuffers => SynchronizationMethod::FlushFileBuffers,
        },
        state: match receipt.state {
            SyncState::Succeeded => Synchronization::Succeeded,
            SyncState::Unsupported => Synchronization::Unsupported,
            SyncState::Failed => Synchronization::Failed,
        },
        native_code: receipt.native_code.into(),
    }
}

fn namespace(value: NamespaceObservation) -> NamespaceRecord {
    let sync = sync(value.receipt);
    NamespaceRecord {
        method: sync.method,
        state: sync.state,
        native_code: sync.native_code,
        required_edges: value.required_edges.into(),
        completed_edges: value.completed_edges.into(),
        failed_edge_index: value.failed_edge_index.map(u32::from).into(),
    }
}

fn cleanup(value: &CleanupReceipt) -> CleanupRecord {
    CleanupRecord {
        state: match value.state {
            CleanupState::NotNeeded => Cleanup::NotNeeded,
            CleanupState::Complete => Cleanup::Complete,
            CleanupState::Residual => Cleanup::Residual,
            CleanupState::Unknown => Cleanup::Unknown,
        },
        residual_name: value
            .residual_name
            .as_deref()
            .map(|name| NativePathRecord::encode(name.as_ref()))
            .into(),
        native_code: value.native_code.into(),
    }
}

fn address(value: AddressState) -> Address {
    match value {
        AddressState::NotChecked => Address::NotChecked,
        AddressState::Verified => Address::Verified,
        AddressState::Changed => Address::Changed,
        AddressState::Unknown => Address::Unknown,
    }
}

fn published(value: &PublishedCopy) -> PublicationRecord {
    PublicationRecord {
        state: Publication::Published,
        candidate_identity: value.identity().map(identity).into(),
        address: address(value.address()),
        file_sync: sync(value.file_sync()),
        namespace_sync: namespace(value.namespace_sync()),
        cleanup: cleanup(value.cleanup()),
    }
}

fn failed_publication(value: &FailureEffect) -> PublicationRecord {
    match value {
        FailureEffect::NotPublished {
            candidate_identity,
            address: observed,
            file_sync,
            namespace_sync,
            cleanup: receipt,
        } => PublicationRecord {
            state: Publication::NotPublished,
            candidate_identity: candidate_identity.map(identity).into(),
            address: address(*observed),
            file_sync: sync(*file_sync),
            namespace_sync: namespace(*namespace_sync),
            cleanup: cleanup(receipt),
        },
        FailureEffect::Published(copy) => published(copy),
        FailureEffect::Unknown(value) => PublicationRecord {
            state: Publication::Unknown,
            candidate_identity: value.candidate_identity().map(identity).into(),
            address: address(value.address()),
            file_sync: sync(value.file_sync()),
            namespace_sync: namespace(value.namespace_sync()),
            cleanup: cleanup(value.cleanup()),
        },
    }
}

fn existing(value: &ExistingObservation) -> ExistingRecord {
    ExistingRecord {
        identity: value.identity.map(identity).into(),
        bytes_equal: value.bytes_equal.into(),
        stable: value.stable,
        address: address(value.address),
        file_sync: sync(value.file_sync),
        namespace_sync: namespace(value.namespace_sync),
    }
}

fn removed(part: &RemovedPart) -> RemovedRecord {
    RemovedRecord {
        section: part.section.to_string(),
        content_type: part.content_type.clone(),
        filename: part
            .filename
            .as_ref()
            .map(|name| name.to_string_lossy().into_owned())
            .into(),
        encoded_bytes: part.bytes,
        decoded_bytes: part.decoded_bytes.into(),
        sha256_decoded: part
            .sha256_decoded
            .map(|hash| {
                let mut hex = String::with_capacity(64);
                for byte in hash {
                    write!(hex, "{byte:02x}").expect("writing to String cannot fail");
                }
                hex
            })
            .into(),
        reason: part.reason,
    }
}

fn kept(part: &KeptPart) -> KeptRecord {
    KeptRecord {
        section: part.section.to_string(),
        content_type: part.content_type.clone(),
        filename: part
            .filename
            .as_ref()
            .map(|name| name.to_string_lossy().into_owned())
            .into(),
        encoded_bytes: part.encoded_bytes,
        reason: match part.reason {
            eml_core::KeepReason::Referenced => KeptReason::Referenced,
            eml_core::KeepReason::Protected => KeptReason::Protected,
            eml_core::KeepReason::Encrypted => KeptReason::Encrypted,
            eml_core::KeepReason::EncodedForward => KeptReason::EncodedForward,
            eml_core::KeepReason::Calendar => KeptReason::Calendar,
            eml_core::KeepReason::Report => KeptReason::Report,
            eml_core::KeepReason::Preamble => KeptReason::Preamble,
            eml_core::KeepReason::Epilogue => KeptReason::Epilogue,
        },
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct DetailSelection<'a> {
    pub(super) removed: &'a [RemovedPart],
    pub(super) kept: &'a [KeptPart],
}

fn kept_details(
    result: &ItemOutcome<'_>,
    details: DetailSelection<'_>,
    full_detail: bool,
) -> KeptDetails {
    let total = result.kept_count();
    KeptDetails {
        kept_count: count(total),
        omitted_kept: count(total - details.kept.len()),
        kept: if full_detail {
            Vec::new()
        } else {
            details.kept.iter().map(kept).collect()
        },
        attachments_kept: result.attachments_kept(),
    }
}

fn copy(
    data: MessageMetadata<'_>,
    kept: KeptDetails,
    details: DetailSelection<'_>,
    full_detail: bool,
) -> CopyRecord {
    let total = data.removal_count();
    CopyRecord {
        source_bytes: data.source_bytes,
        copy_bytes: data.copy_bytes,
        size_change_bytes: i64::try_from(data.copy_bytes).expect("admitted copy length")
            - i64::try_from(data.source_bytes).expect("admitted source length"),
        removal_count: count(total),
        removed_bytes: data.removed_bytes(),
        omitted_removals: count(total - details.removed.len()),
        removed: if full_detail {
            Vec::new()
        } else {
            details.removed.iter().map(removed).collect()
        },
        kept,
        stripped_fields: data.stripped_fields.to_vec(),
        note: NoteRecord {
            entries: count(data.note.entries),
            bytes: data.note.bytes as u64,
        },
    }
}

fn path(value: eml_core::ReportPath<'_>) -> ReportPathRecord {
    ReportPathRecord::encode(value.native, value.display)
}

fn item(value: &ItemEvent<'_>, details: DetailSelection<'_>, full_detail: bool) -> ItemRecord {
    let destination = value.destination.map(path);
    let kept = kept_details(&value.result, details, full_detail);
    let outcome = match &value.result {
        ItemOutcome::NoChange(facts) => ItemOutcomeRecord::NoChange(NoChangeRecord {
            source_bytes: facts.source_bytes,
            kept,
        }),
        ItemOutcome::Created(value, data) => ItemOutcomeRecord::Created(CreatedRecord {
            destination: destination.expect("created copy has destination"),
            copy: copy(*data, kept, details, full_detail),
            publication: published(value.publication()),
        }),
        ItemOutcome::Verified(value, data) => ItemOutcomeRecord::Verified(VerifiedRecord {
            destination: destination.expect("verified copy has destination"),
            copy: copy(*data, kept, details, full_detail),
            existing_observation: existing(value.observation()),
        }),
        ItemOutcome::Planned(value) => ItemOutcomeRecord::Planned(PlannedRecord {
            destination: destination.expect("planned copy has destination"),
            copy: copy(value.metadata(), kept, details, full_detail),
            plan: match value.action() {
                PlanAction::Create => Plan::Create,
                PlanAction::VerifyExisting => Plan::VerifyExisting,
                PlanAction::DeferredDestination => Plan::DeferredDestination,
            },
            existing_observation: value.existing().map(existing).into(),
        }),
        ItemOutcome::Failed(failure)
        | ItemOutcome::Refused(failure)
        | ItemOutcome::Uncertain(failure)
        | ItemOutcome::Stopped(failure) => {
            let facts = FailureRecord {
                destination: destination.into(),
                edit: failure
                    .metadata()
                    .map(|data| copy(data, kept, details, full_detail))
                    .into(),
                publication: failed_publication(failure.effect()),
                existing_observation: failure.existing().map(existing).into(),
                error: error(failure.error(), failure.section()),
            };
            match &value.result {
                ItemOutcome::Stopped(_) => ItemOutcomeRecord::Stopped(facts),
                ItemOutcome::Uncertain(_) => ItemOutcomeRecord::Uncertain(facts),
                ItemOutcome::Refused(_) => ItemOutcomeRecord::Refused(facts),
                ItemOutcome::Failed(_) => ItemOutcomeRecord::Failed(facts),
                ItemOutcome::NoChange(_)
                | ItemOutcome::Created(..)
                | ItemOutcome::Planned(_)
                | ItemOutcome::Verified(..) => {
                    unreachable!("failure subset checked by outer match")
                }
            }
        }
    };
    ItemRecord {
        index: count(value.index),
        source: path(value.source),
        outcome,
    }
}

fn start(value: &RunStart, full_detail: bool, run: Option<&RunDescriptor>) -> StartRecord {
    StartRecord {
        protocol: crate::PROTOCOL_VERSION,
        program: PROGRAM.into(),
        version: VERSION.into(),
        run: run.cloned().unwrap_or(RunDescriptor {
            kind: if value.check {
                RunKind::Check
            } else {
                RunKind::Create
            },
            ordinal: 1,
        }),
        check: value.check,
        full_detail,
        total: count(value.total),
        collection_complete: value.collection_complete,
        skipped: SkippedRecord {
            hidden: count(value.skipped.hidden),
            link: count(value.skipped.link),
            reserved_name: count(value.skipped.reserved_name),
            other_extension: count(value.skipped.other_extension),
        },
    }
}

fn counts(value: Counts) -> CountRecord {
    CountRecord {
        no_change: count(value.no_change()),
        created: count(value.created()),
        verified: count(value.up_to_date()),
        planned: count(value.planned()),
        refused: count(value.refused()),
        failed: count(value.failed()),
        stopped: count(value.canceled()),
        uncertain: count(value.uncertain()),
        not_processed: count(value.not_processed()),
    }
}

fn run_error(value: &OperationFailure) -> RunErrorRecord {
    let fields = error(value, None);
    RunErrorRecord {
        path: value
            .discovery_path()
            .or_else(|| value.review_source())
            .map(|path| ReportPathRecord::encode(path, path))
            .into(),
        code: fields.code,
        phase: fields.phase,
        detail: fields.detail,
        section: fields.section,
        limit: fields.limit,
        cleanup: value.cleanup().map(cleanup).into(),
    }
}

fn summary(value: &RunOutcome) -> SummaryRecord {
    SummaryRecord {
        counts: counts(value.counts()),
        interrupted: value.interrupted(),
        collection_complete: value.collection_complete(),
        run_error: value.run_error().map(run_error).into(),
        additional_folder_loss: value.additional_folder_loss().map(run_error).into(),
        result: value.result().into(),
    }
}

pub(super) fn write_json(
    writer: &mut impl io::Write,
    event: &Event<'_>,
    details: DetailSelection<'_>,
    full_detail: bool,
    run: Option<&RunDescriptor>,
) -> serde_json::Result<()> {
    let value = match event {
        Event::Start(value) => EventRecord::Start(start(value, full_detail, run)),
        Event::Item(value) => EventRecord::Item(Box::new(item(value, details, full_detail))),
        Event::Summary(value) => EventRecord::Summary(Box::new(summary(value))),
    };
    write_ascii(writer, &value)
}

pub(super) fn write_removed(
    writer: &mut impl io::Write,
    index: usize,
    offset: usize,
    part: &RemovedPart,
) -> serde_json::Result<()> {
    write_ascii(
        writer,
        &EventRecord::RemovalDetail(RemovalDetailRecord {
            index: count(index),
            offset: count(offset),
            part: removed(part),
        }),
    )
}

pub(super) fn write_kept(
    writer: &mut impl io::Write,
    index: usize,
    offset: usize,
    part: &KeptPart,
) -> serde_json::Result<()> {
    write_ascii(
        writer,
        &EventRecord::KeptDetail(KeptDetailRecord {
            index: count(index),
            offset: count(offset),
            part: kept(part),
        }),
    )
}

pub(super) fn write_residue(
    writer: &mut impl io::Write,
    value: &eml_core::Residue,
) -> serde_json::Result<()> {
    write_ascii(
        writer,
        &EventRecord::Residue(ResidueRecord {
            directory: ReportPathRecord::encode(&value.directory, &value.directory),
            count: count(value.count),
            paths: value
                .paths
                .iter()
                .take(64)
                .map(|file| ResidualFileRecord {
                    path: ReportPathRecord::encode(&file.path, &file.path),
                    bytes: file.bytes,
                })
                .collect(),
        }),
    )
}

pub(super) fn write_folder_refusal(
    writer: &mut impl io::Write,
    ordinal: u32,
    refusal: &FolderRefusal,
) -> serde_json::Result<()> {
    write_ascii(
        writer,
        &EventRecord::FolderRefusal(Box::new(FolderRefusalRecord {
            ordinal,
            directory: ReportPathRecord::encode(&refusal.directory, &refusal.directory),
            error: run_error(&refusal.error),
            count: count(refusal.items.len()),
        })),
    )
}

pub(super) fn write_folder_refused_source(
    writer: &mut impl io::Write,
    ordinal: u32,
    source: &KnownSource,
) -> serde_json::Result<()> {
    write_ascii(
        writer,
        &EventRecord::FolderRefusedSource(FolderRefusedSourceRecord {
            ordinal,
            index: count(source.index),
            source: ReportPathRecord::encode(&source.native, &source.display),
        }),
    )
}

pub(super) fn write_ascii(
    writer: &mut impl io::Write,
    record: &impl serde::Serialize,
) -> serde_json::Result<()> {
    record.serialize(&mut serde_json::Serializer::with_formatter(
        writer, AsciiJson,
    ))
}

struct AsciiJson;

impl serde_json::ser::Formatter for AsciiJson {
    fn write_string_fragment<W: io::Write + ?Sized>(
        &mut self,
        writer: &mut W,
        mut fragment: &str,
    ) -> io::Result<()> {
        while let Some(index) = fragment.bytes().position(|byte| !byte.is_ascii()) {
            writer.write_all(&fragment.as_bytes()[..index])?;
            let character = fragment[index..].chars().next().unwrap();
            for unit in character.encode_utf16(&mut [0; 2]) {
                write!(writer, "\\u{unit:04x}")?;
            }
            fragment = &fragment[index + character.len_utf8()..];
        }
        writer.write_all(fragment.as_bytes())
    }
}

#[test]
fn ascii_record_preserves_unicode_values_and_json_escaping() {
    let value = serde_json::json!({"ē": "ē🦀\u{2028}\n\"\\/"});
    let mut bytes = Vec::new();
    write_ascii(&mut bytes, &value).unwrap();
    assert_eq!(
        std::str::from_utf8(&bytes).unwrap(),
        r#"{"\u0113":"\u0113\ud83e\udd80\u2028\n\"\\/"}"#
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
        value
    );
}
