//! Protocol-4 projection of borrowed typed business observations; no filesystem policy.
use crate::{PathValue, records::ResultValue};
use eml_core::{
    AddressState, CleanupReceipt, CleanupState, Counts, Event, ExistingObservation, FailureEffect,
    Identity, ItemEvent, ItemOutcome, MessageMetadata, NamespaceObservation, OperationFailure,
    PlanAction, PublishedCopy, RemovedPart, RunOutcome, RunStart, SyncMethod, SyncReceipt,
    SyncState,
};
use serde::Serialize;
use std::borrow::Cow;

// Protocol 4's public program identity is independent of this library's crate name.
pub(super) const PROGRAM: &str = crate::PROGRAM_ID;
pub(super) const VERSION: &str = env!("CARGO_PKG_VERSION");
#[derive(Serialize)]
struct Start<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    protocol: u32,
    program: &'a str,
    version: &'a str,
    check: bool,
    full_detail: bool,
    total: usize,
    collection_complete: bool,
    skipped: SkippedFields,
}
#[derive(Serialize)]
struct SkippedFields {
    hidden: usize,
    link: usize,
    reserved_name: usize,
    other_extension: usize,
}
#[derive(Serialize)]
struct Summary<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    counts: CountFields,
    interrupted: bool,
    collection_complete: bool,
    run_error: Option<RunErrorFields<'a>>,
    additional_folder_loss: Option<RunErrorFields<'a>>,
    result: ResultValue,
}
#[derive(Serialize)]
struct CountFields {
    no_change: usize,
    created: usize,
    up_to_date: usize,
    planned: usize,
    failed: usize,
    canceled: usize,
    uncertain: usize,
    not_processed: usize,
}
impl From<Counts> for CountFields {
    fn from(value: Counts) -> Self {
        Self {
            no_change: value.no_change(),
            created: value.created(),
            up_to_date: value.up_to_date(),
            planned: value.planned(),
            failed: value.failed(),
            canceled: value.canceled(),
            uncertain: value.uncertain(),
            not_processed: value.not_processed(),
        }
    }
}
#[derive(Serialize)]
struct ErrorFields<'a> {
    code: &'static str,
    phase: &'static str,
    detail: Cow<'a, str>,
    section: Option<&'a str>,
}
#[derive(Serialize)]
struct RunErrorFields<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<PathValue<'a>>,
    #[serde(flatten)]
    error: ErrorFields<'a>,
    cleanup: Option<CleanupFields>,
}
fn error<'a>(value: &'a OperationFailure, section: Option<&'a str>) -> ErrorFields<'a> {
    let suffix = value
        .native_diagnostic()
        .map_or_else(String::new, |native| format!(" ({native})"));
    let detail = bounded_detail(value.detail(), &suffix);
    ErrorFields {
        code: value.code().as_str(),
        phase: value.phase().as_str(),
        detail,
        section,
    }
}
fn bounded_detail<'a>(detail: &'a str, suffix: &str) -> Cow<'a, str> {
    const DETAIL_BYTES: usize = 256;
    let remaining = DETAIL_BYTES.saturating_sub(suffix.len());
    let prefix = &detail[..detail.floor_char_boundary(remaining.min(detail.len()))];
    if suffix.is_empty() && prefix.len() == detail.len() {
        Cow::Borrowed(detail)
    } else {
        Cow::Owned(format!("{prefix}{suffix}"))
    }
}
#[derive(Serialize)]
struct IdentityFields {
    kind: &'static str,
    value: String,
}
fn identity(value: Identity) -> IdentityFields {
    match value {
        Identity::Posix { device, inode } => IdentityFields {
            kind: "posix",
            value: format!("{device}:{inode}"),
        },
        Identity::Windows { volume, file } => {
            use std::fmt::Write;
            let mut value = format!("{volume:016X}:");
            for byte in file {
                write!(&mut value, "{byte:02X}").expect("Writing an owned String cannot fail");
            }
            IdentityFields {
                kind: "windows",
                value,
            }
        }
        Identity::WindowsFat { volume, index } => IdentityFields {
            kind: "windows-fat",
            value: format!("{volume:032X}:{index:016X}"),
        },
    }
}
#[derive(Serialize)]
struct SyncFields {
    method: &'static str,
    state: &'static str,
    native_code: Option<i64>,
}
fn sync(value: Option<SyncReceipt>) -> SyncFields {
    let Some(value) = value else {
        return SyncFields {
            method: "not_requested",
            state: "not_attempted",
            native_code: None,
        };
    };
    SyncFields {
        method: match value.method {
            SyncMethod::Fsync => "fsync",
            SyncMethod::FsyncFullfsync => "fsync_fullfsync",
            SyncMethod::FsyncFullfsyncUnsupported => "fsync_fullfsync_unsupported",
            SyncMethod::FlushFileBuffers => "flush_file_buffers",
        },
        state: match value.state {
            SyncState::Succeeded => "succeeded",
            SyncState::Unsupported => "unsupported",
            SyncState::Failed => "failed",
        },
        native_code: value.native_code,
    }
}
#[derive(Serialize)]
struct NamespaceFields {
    #[serde(flatten)]
    sync: SyncFields,
    required_edges: u16,
    completed_edges: u16,
    failed_edge_index: Option<u16>,
}
fn namespace(value: NamespaceObservation) -> NamespaceFields {
    NamespaceFields {
        sync: sync(value.receipt),
        required_edges: value.required_edges,
        completed_edges: value.completed_edges,
        failed_edge_index: value.failed_edge_index,
    }
}
#[derive(Serialize)]
struct CleanupFields {
    state: &'static str,
    residual_name: Option<NativeComponent>,
    native_code: Option<i64>,
}
// Reuse the existing lossless native encoder. Components have no display/absolute path copy.
struct NativeComponent(std::path::PathBuf);
impl Serialize for NativeComponent {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        crate::path::NativePath::encode(&self.0).serialize(serializer)
    }
}
fn cleanup(value: &CleanupReceipt) -> CleanupFields {
    CleanupFields {
        state: match value.state {
            CleanupState::NotNeeded => "not_needed",
            CleanupState::Complete => "complete",
            CleanupState::Residual => "residual",
            CleanupState::Unknown => "unknown",
        },
        residual_name: value
            .residual_name
            .as_ref()
            .map(|name| NativeComponent(name.into())),
        native_code: value.native_code,
    }
}
fn address(value: AddressState) -> &'static str {
    match value {
        AddressState::NotChecked => "not_checked",
        AddressState::Verified => "verified",
        AddressState::Changed => "changed",
        AddressState::Unknown => "unknown",
    }
}
#[derive(Serialize)]
struct PublicationFields {
    state: &'static str,
    candidate_identity: Option<IdentityFields>,
    address: &'static str,
    file_sync: SyncFields,
    namespace_sync: NamespaceFields,
    cleanup: CleanupFields,
}
fn unattempted_namespace() -> NamespaceFields {
    NamespaceFields {
        sync: sync(None),
        required_edges: 0,
        completed_edges: 0,
        failed_edge_index: None,
    }
}
fn unattempted_publication() -> PublicationFields {
    PublicationFields {
        state: "not_published",
        candidate_identity: None,
        address: "not_checked",
        file_sync: sync(None),
        namespace_sync: unattempted_namespace(),
        cleanup: CleanupFields {
            state: "not_needed",
            residual_name: None,
            native_code: None,
        },
    }
}
fn published(value: &PublishedCopy) -> PublicationFields {
    PublicationFields {
        state: "published",
        candidate_identity: value.identity().map(identity),
        address: address(value.address()),
        file_sync: sync(value.file_sync()),
        namespace_sync: namespace(value.namespace_sync()),
        cleanup: cleanup(value.cleanup()),
    }
}
fn failed_publication(value: &FailureEffect) -> PublicationFields {
    match value {
        FailureEffect::NotPublished {
            candidate_identity,
            address: value_address,
            file_sync,
            namespace_sync,
            cleanup: value_cleanup,
        } => PublicationFields {
            state: "not_published",
            candidate_identity: candidate_identity.map(identity),
            address: address(*value_address),
            file_sync: sync(*file_sync),
            namespace_sync: namespace(*namespace_sync),
            cleanup: cleanup(value_cleanup),
        },
        FailureEffect::Published(value) => published(value),
        FailureEffect::Unknown(value) => PublicationFields {
            state: "unknown",
            candidate_identity: value.candidate_identity().map(identity),
            address: address(value.address()),
            file_sync: sync(value.file_sync()),
            namespace_sync: namespace(value.namespace_sync()),
            cleanup: cleanup(value.cleanup()),
        },
    }
}
#[derive(Serialize)]
struct ExistingFields {
    identity: Option<IdentityFields>,
    bytes_equal: Option<bool>,
    stable: bool,
    address: &'static str,
    file_sync: SyncFields,
    namespace_sync: NamespaceFields,
}
fn existing(value: &ExistingObservation) -> ExistingFields {
    ExistingFields {
        identity: value.identity.map(identity),
        bytes_equal: value.bytes_equal,
        stable: value.stable,
        address: address(value.address),
        file_sync: sync(value.file_sync),
        namespace_sync: namespace(value.namespace_sync),
    }
}
#[derive(Serialize)]
struct RemovedFields<'a> {
    section: &'a str,
    content_type: &'a str,
    filename: Option<Cow<'a, str>>,
    bytes: u64,
    reason: &'static str,
}
impl<'a> From<&'a RemovedPart> for RemovedFields<'a> {
    fn from(value: &'a RemovedPart) -> Self {
        Self {
            section: &value.section,
            content_type: &value.content_type,
            filename: value
                .filename
                .as_ref()
                .map(eml_core::Filename::to_string_lossy),
            bytes: value.bytes,
            reason: value.reason.as_str(),
        }
    }
}
#[derive(Serialize)]
struct RetentionFields {
    possible_resources: usize,
    unknown_dispositions: usize,
    filename_only: usize,
    opaque_compounds: usize,
    opaque_root: bool,
}
impl From<eml_core::Retention> for RetentionFields {
    fn from(value: eml_core::Retention) -> Self {
        Self {
            possible_resources: value.possible_resources,
            unknown_dispositions: value.unknown_dispositions,
            filename_only: value.filename_only,
            opaque_compounds: value.opaque_compounds,
            opaque_root: value.opaque_root,
        }
    }
}
#[derive(Serialize)]
struct Item<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    index: usize,
    source: PathValue<'a>,
    status: &'static str,
    destination: Option<PathValue<'a>>,
    source_bytes: Option<u64>,
    copy_bytes: Option<u64>,
    retention: Option<RetentionFields>,
    net_reduction_bytes: Option<u64>,
    removal_count: usize,
    removed_bytes: Option<u64>,
    omitted_removals: usize,
    removed: Vec<RemovedFields<'a>>,
    stripped_fields: &'a [String],
    plan: Option<&'static str>,
    publication: PublicationFields,
    existing_observation: Option<ExistingFields>,
    error: Option<ErrorFields<'a>>,
}
fn item<'a>(value: &'a ItemEvent<'a>, full_detail: bool) -> Item<'a> {
    let (status, data, plan, publication, observed, failure): (
        _,
        Option<MessageMetadata<'a>>,
        _,
        _,
        _,
        _,
    ) = match &value.result {
        ItemOutcome::NoChange(_) => (
            "no_change",
            None,
            None,
            unattempted_publication(),
            None,
            None,
        ),
        ItemOutcome::Created(copy, data) => (
            "created",
            Some(*data),
            None,
            published(copy.publication()),
            None,
            None,
        ),
        ItemOutcome::Verified(copy, data) => (
            "up_to_date",
            Some(*data),
            None,
            unattempted_publication(),
            Some(existing(copy.observation())),
            None,
        ),
        ItemOutcome::Planned(copy) => (
            "planned",
            Some(copy.metadata()),
            Some(match copy.action() {
                PlanAction::Create => "create",
                PlanAction::VerifyExisting => "verify_existing",
                PlanAction::DeferredDestination => "deferred_destination",
            }),
            unattempted_publication(),
            copy.existing().map(existing),
            None,
        ),
        ItemOutcome::Failed(failure)
        | ItemOutcome::Refused(failure)
        | ItemOutcome::Stopped(failure)
        | ItemOutcome::Uncertain(failure) => (
            if value.result.stopped() {
                "canceled"
            } else if failure.uncertain() {
                "uncertain"
            } else {
                "failed"
            },
            failure.metadata(),
            None,
            failed_publication(failure.effect()),
            failure.existing().map(existing),
            Some(error(failure.error(), failure.section())),
        ),
    };
    let detail = data.filter(|_| !full_detail).map_or(&[][..], |m| m.removed);
    let removal_count = data.map_or(0, |m| m.removal_count());
    Item {
        kind: "item",
        index: value.index,
        source: PathValue::new(value.source.native, value.source.display),
        status,
        destination: value
            .destination
            .map(|path| PathValue::new(path.native, path.display)),
        source_bytes: value.result.source_bytes(),
        copy_bytes: data.map(|data| data.copy_bytes),
        retention: value.result.retention().map(Into::into),
        net_reduction_bytes: data.and_then(|data| data.copy_size_reduction()),
        removal_count,
        removed_bytes: data.map(|m| m.removed_bytes()),
        omitted_removals: removal_count - detail.len(),
        removed: detail.iter().map(RemovedFields::from).collect(),
        stripped_fields: data.map_or(&[], |data| data.stripped_fields),
        plan,
        publication,
        existing_observation: observed,
        error: failure,
    }
}
fn start(value: &RunStart, full_detail: bool) -> Start<'static> {
    Start {
        kind: "start",
        protocol: crate::PROTOCOL_VERSION,
        program: PROGRAM,
        version: VERSION,
        check: value.check,
        full_detail,
        total: value.total,
        collection_complete: value.collection_complete,
        skipped: SkippedFields {
            hidden: value.skipped.hidden,
            link: value.skipped.link,
            reserved_name: value.skipped.reserved_name,
            other_extension: value.skipped.other_extension,
        },
    }
}
fn run_error(value: &OperationFailure) -> RunErrorFields<'_> {
    RunErrorFields {
        path: value
            .discovery_path()
            .map(|path| PathValue::new(path, path)),
        error: error(value, None),
        cleanup: value.cleanup().map(cleanup),
    }
}
fn summary(value: &RunOutcome) -> Summary<'_> {
    Summary {
        kind: "summary",
        counts: value.counts().into(),
        interrupted: value.interrupted(),
        collection_complete: value.collection_complete(),
        run_error: value.run_error().map(run_error),
        additional_folder_loss: value.additional_folder_loss().map(run_error),
        result: value.result().into(),
    }
}
pub(super) fn write_json(
    writer: &mut impl std::io::Write,
    event: &Event<'_>,
    full_detail: bool,
) -> serde_json::Result<()> {
    match event {
        Event::Start(value) => write_ascii(writer, &start(value, full_detail)),
        Event::Item(value) => write_ascii(writer, &item(value, full_detail)),
        Event::Summary(value) => write_ascii(writer, &summary(value)),
    }
}

#[derive(Serialize)]
struct RemovalDetail<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    index: usize,
    offset: usize,
    part: RemovedFields<'a>,
}

pub(super) fn write_detail(
    writer: &mut impl std::io::Write,
    index: usize,
    offset: usize,
    part: &RemovedPart,
) -> serde_json::Result<()> {
    write_ascii(
        writer,
        &RemovalDetail {
            kind: "removal_detail",
            index,
            offset,
            part: part.into(),
        },
    )
}

struct AsciiJson;

impl serde_json::ser::Formatter for AsciiJson {
    fn write_string_fragment<W: std::io::Write + ?Sized>(
        &mut self,
        writer: &mut W,
        mut fragment: &str,
    ) -> std::io::Result<()> {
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

fn write_ascii(writer: &mut impl std::io::Write, value: &impl Serialize) -> serde_json::Result<()> {
    value.serialize(&mut serde_json::Serializer::with_formatter(
        writer, AsciiJson,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};
    fn encode(value: &impl Serialize) -> Vec<u8> {
        let mut bytes = Vec::new();
        write_ascii(&mut bytes, value).unwrap();
        bytes
    }

    #[test]
    fn ascii_record_preserves_unicode_values_and_json_escaping() {
        let value = serde_json::json!({"ē": "ē🦀\u{2028}\n\"\\"});
        let bytes = encode(&value);
        assert!(bytes.is_ascii());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap(),
            value
        );
    }
    fn metadata() -> (String, String, String) {
        (
            "9999".into(),
            format!("{}/{}", "t".repeat(127), "s".repeat(127)),
            "\u{1}".repeat(512),
        )
    }
    fn worst_item<'a>(
        paths: (&'a Path, &'a Path),
        section: &'a str,
        media: &'a str,
        filename: &'a str,
        removed: usize,
        detail: &'a str,
        stripped: &'a [String],
    ) -> Item<'a> {
        let (source, destination) = paths;
        let mut publication = unattempted_publication();
        publication.state = "unknown";
        publication.candidate_identity = Some(identity(Identity::Windows {
            volume: u64::MAX,
            file: [255; 16],
        }));
        publication.address = "unknown";
        publication.file_sync = SyncFields {
            method: "fsync_fullfsync_unsupported",
            state: "unsupported",
            native_code: Some(i64::MIN),
        };
        publication.namespace_sync = NamespaceFields {
            sync: SyncFields {
                method: "flush_file_buffers",
                state: "unsupported",
                native_code: Some(i64::MIN),
            },
            required_edges: 513,
            completed_edges: 512,
            failed_edge_index: Some(512),
        };
        publication.cleanup = CleanupFields {
            state: "unknown",
            residual_name: Some(NativeComponent(PathBuf::from("x".repeat(255)))),
            native_code: Some(i64::MIN),
        };
        Item {
            kind: "item",
            index: 32_767,
            source: PathValue::new(source, source),
            status: "failed",
            destination: Some(PathValue::new(destination, destination)),
            source_bytes: Some(268_435_456),
            copy_bytes: Some(268_435_456),
            retention: Some(
                eml_core::Retention {
                    possible_resources: 9999,
                    unknown_dispositions: 9999,
                    filename_only: 9999,
                    opaque_compounds: 9999,
                    opaque_root: false,
                }
                .into(),
            ),
            net_reduction_bytes: Some(268_435_456),
            removal_count: removed,
            removed_bytes: Some(268_435_456),
            omitted_removals: 0,
            removed: (0..removed)
                .map(|_| RemovedFields {
                    section,
                    content_type: media,
                    filename: Some(Cow::Borrowed(filename)),
                    bytes: 268_435_456,
                    reason: "attachment",
                })
                .collect(),
            stripped_fields: stripped,
            plan: None,
            publication,
            existing_observation: Some(ExistingFields {
                identity: Some(identity(Identity::Windows {
                    volume: u64::MAX,
                    file: [255; 16],
                })),
                bytes_equal: None,
                stable: false,
                address: "unknown",
                file_sync: SyncFields {
                    method: "fsync_fullfsync_unsupported",
                    state: "unsupported",
                    native_code: Some(i64::MIN),
                },
                namespace_sync: NamespaceFields {
                    sync: SyncFields {
                        method: "fsync_fullfsync_unsupported",
                        state: "unsupported",
                        native_code: Some(i64::MIN),
                    },
                    required_edges: 513,
                    completed_edges: 512,
                    failed_edge_index: Some(512),
                },
            }),
            error: Some(ErrorFields {
                code: "DESTINATION_UNSUPPORTED",
                phase: "publish",
                detail: Cow::Borrowed(detail),
                section: Some(section),
            }),
        }
    }
    fn stripped() -> Vec<String> {
        [
            "Content-Length",
            "Lines",
            "Content-MD5",
            "DKIM-Signature",
            "DomainKey-Signature",
            "ARC-Seal",
            "ARC-Message-Signature",
            "ARC-Authentication-Results",
            "X-MS-Has-Attach",
        ]
        .map(String::from)
        .into()
    }
    #[test]
    fn escaped_item_metadata_stays_within_the_line_bound() {
        // Independent contract bounds. Dimension maxima form a conservative
        // superset; this is not an ordinary fixture measurement or MIME oracle.
        let source = PathBuf::from("\u{1}".repeat(32_768));
        let destination = source.clone();
        let (section, media, filename) = metadata();
        let detail = "\u{1}".repeat(1000);
        let stripped = stripped();
        let item = worst_item(
            (&source, &destination),
            &section,
            &media,
            &filename,
            10_000,
            &detail,
            &stripped,
        );
        let bytes = encode(&item);
        assert!(
            bytes.len() + 1 < super::super::MAX_LINE_BYTES,
            "{} encoded bytes",
            bytes.len() + 1
        );
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["removed"].as_array().unwrap().len(), 10_000);
        assert!(value["existing_observation"]["bytes_equal"].is_null());
    }
    #[test]
    fn run_envelope_charges_paths_item_count_and_escaped_removal_metadata_separately() {
        use eml_core::{
            MAX_COLLECTED_ITEMS, MAX_COLLECTED_PATH_BYTES, MAX_REMOVAL_ENTRIES,
            MAX_REMOVAL_METADATA_BYTES,
        };
        assert_eq!(MAX_COLLECTED_ITEMS, 32_768);
        assert_eq!(MAX_COLLECTED_PATH_BYTES, 8_388_608);
        assert_eq!(MAX_REMOVAL_ENTRIES, 20_000);
        assert_eq!(MAX_REMOVAL_METADATA_BYTES, 6_291_456);
        let path = Path::new("");
        let detail = "\u{1}".repeat(256);
        let stripped = stripped();
        let base = worst_item((path, path), "9999", "", "", 0, &detail, &stripped);
        let one = worst_item((path, path), "9999", "", "", 1, &detail, &stripped);
        let base_bytes = encode(&base).len() + 1;
        let removal_bytes = encode(&one).len() + 1 - base_bytes;
        // Eight bytes per native byte cover JSON display escaping and base64.
        // Six bytes per retained metadata byte cover JSON string escaping.
        let total = 2 * 512 * 1024
            + MAX_COLLECTED_ITEMS * (base_bytes + 128)
            + MAX_COLLECTED_PATH_BYTES * 8
            + MAX_REMOVAL_ENTRIES * (removal_bytes + 1)
            + MAX_REMOVAL_METADATA_BYTES * 6;
        assert!(total < super::super::MAX_RUN_BYTES, "{total} encoded bytes");
    }
    #[test]
    fn identity_domains_and_bounded_numeric_details_do_not_parse_os_prose() {
        assert_eq!(
            serde_json::to_string(&identity(Identity::Posix {
                device: 1,
                inode: 2
            }))
            .unwrap(),
            r#"{"kind":"posix","value":"1:2"}"#
        );
        let windows = identity(Identity::Windows {
            volume: u64::MAX,
            file: [255; 16],
        });
        assert_eq!(windows.kind, "windows");
        assert_eq!(
            windows.value,
            "FFFFFFFFFFFFFFFF:FFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFF"
        );
        assert!(windows.value.len() <= 128);
        let fat = identity(Identity::WindowsFat {
            volume: 0x04e07369_0000_0000_0000_010000000000,
            index: 23,
        });
        assert_eq!(fat.kind, "windows-fat");
        assert_eq!(
            fat.value,
            "04E07369000000000000010000000000:0000000000000017"
        );
        let long = "🦀".repeat(1000);
        let suffix = " (OS error -2147483648)";
        let detail = bounded_detail(&long, suffix);
        assert!(detail.len() <= 256 && detail.len() >= 253);
        assert!(detail.ends_with(suffix));
        assert!(matches!(bounded_detail("short", ""), Cow::Borrowed(_)));
        assert_eq!(bounded_detail("short", suffix), format!("short{suffix}"));
        assert_eq!(bounded_detail(&(long + "tail"), "").len(), 256);
    }
}
