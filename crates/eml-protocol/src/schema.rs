//! Shared schema for the ASCII JSON Lines encoder and optional decoder.
//! Domain decisions stay in core; this module owns their wire representations.
#[cfg(any(test, feature = "decode"))]
use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use serde::{Deserialize, Deserializer, Serialize};

// Serde structs normally accept positional arrays. Every record in this wire
// contract is a map; keep that representation decision in one decoder boundary.
macro_rules! record {
    ($(#[$doc:meta])* $name:ident { $($(#[$attr:meta])* $field:ident : $ty:ty),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Debug, Serialize)]
        pub struct $name {
            $($(#[$attr])* #[doc=concat!("Protocol `",stringify!($field),"` observation.")] pub $field:$ty),*
        }
        #[cfg(any(test, feature = "decode"))]
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D:Deserializer<'de>>(deserializer:D)->Result<Self,D::Error> {
                #[derive(Deserialize)]
                struct Fields { $($(#[$attr])* $field:$ty),* }
                struct Map;
                impl<'de> Visitor<'de> for Map {
                    type Value=$name;
                    fn expecting(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result {f.write_str("a protocol record object")}
                    fn visit_map<A:MapAccess<'de>>(self,map:A)->Result<$name,A::Error> {
                        let value=Fields::deserialize(MapAccessDeserializer::new(map))?;
                        Ok($name { $($field:value.$field),* })
                    }
                }
                deserializer.deserialize_map(Map)
            }
        }
    };
}
macro_rules! vocabulary {
    ($(#[$doc:meta])* $name:ident { $($variant:ident=>$wire:literal),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
        pub enum $name { $(#[doc=$wire] #[serde(rename=$wire)] $variant),* }
        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                match self { $(Self::$variant => f.write_str($wire),)* }
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D:Deserializer<'de>>(deserializer:D)->Result<Self,D::Error> {
                let value=String::deserialize(deserializer)?;
                match value.as_str() {$($wire=>Ok(Self::$variant),)* _=>Err(serde::de::Error::custom("Unknown protocol vocabulary value"))}
            }
        }
    };
}

/// An explicitly present nullable wire member. This is not Serde's missing-key
/// default for Option: the untagged boundary requires an actual JSON value.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(any(test, feature = "decode"), derive(Deserialize))]
#[serde(untagged)]
pub enum Nullable<T> {
    /// Explicit JSON null.
    Null(()),
    /// A present value with its ordinary strict wire representation.
    Value(T),
}
impl<T> Nullable<T> {
    /// Borrow the present value, retaining explicit-null semantics on the wire.
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Null(()) => None,
            Self::Value(value) => Some(value),
        }
    }
}
impl<T> From<Option<T>> for Nullable<T> {
    fn from(value: Option<T>) -> Self {
        match value {
            Some(value) => Self::Value(value),
            None => Self::Null(()),
        }
    }
}

vocabulary! { /// Native path encoding, independent of the displaying host.
    PathEncoding { UnixBytes=>"unix-bytes", WindowsUtf16Le=>"windows-utf16le" }
}
/// A lossless native path value. Display text never becomes authority.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NativePathRecord {
    /// Original operating-system unit encoding.
    pub encoding: PathEncoding,
    /// Canonical padded Base64 units.
    pub base64: String,
}
record! { /// Human expression and distinct operational native path.
    ReportPathRecord {display:String,native:NativePathRecord}
}
record! { /// Native file identity observed by core.
    IdentityRecord { kind:String, value:String }
}
vocabulary! { /// Requested address knowledge.
    Address {NotChecked=>"not_checked",Verified=>"verified",Changed=>"changed",Unknown=>"unknown"}
}
vocabulary! { /// Synchronization observation.
    Synchronization {NotAttempted=>"not_attempted",Succeeded=>"succeeded",Unsupported=>"unsupported",Failed=>"failed"}
}
vocabulary! { /// Actual requested native synchronization method.
    SynchronizationMethod {NotRequested=>"not_requested",Fsync=>"fsync",FullFsync=>"full_fsync",FlushFileBuffers=>"flush_file_buffers"}
}
record! { /// One file synchronization observation.
    SyncRecord {method:SynchronizationMethod,state:Synchronization,native_code:Nullable<i64>}
}
record! { /// Namespace synchronization tracks independently required edges.
    NamespaceRecord {method:SynchronizationMethod,state:Synchronization,native_code:Nullable<i64>,required_edges:u32,completed_edges:u32,failed_edge_index:Nullable<u32>}
}
vocabulary! { /// Cleanup knowledge; residual/unknown never mean rollback.
    Cleanup {NotNeeded=>"not_needed",Complete=>"complete",Residual=>"residual",Unknown=>"unknown"}
}
record! { /// Private staging cleanup observations.
    CleanupRecord {state:Cleanup,residual_name:Nullable<NativePathRecord>,native_code:Nullable<i64>}
}
vocabulary! { /// Independent publication knowledge.
    Publication {NotPublished=>"not_published",Published=>"published",Unknown=>"unknown"}
}
record! { /// Core's publication evidence, not a frontend success Boolean.
    PublicationRecord {state:Publication,candidate_identity:Nullable<IdentityRecord>,address:Address,file_sync:SyncRecord,namespace_sync:NamespaceRecord,cleanup:CleanupRecord}
}
record! { /// Qualification of a previously existing copy.
    ExistingRecord {identity:Nullable<IdentityRecord>,bytes_equal:Nullable<bool>,stable:bool,address:Address,file_sync:SyncRecord,namespace_sync:NamespaceRecord}
}
vocabulary! { /// Resource that prevented preparation of a message or its copy.
    LimitKind {
        MessageBytes=>"message_bytes",
        Parts=>"parts",
        Nesting=>"nesting",
        HeaderBytes=>"header_bytes",
        TotalHeaderBytes=>"total_header_bytes",
        HeaderFields=>"header_fields",
        TotalHeaderFields=>"total_header_fields",
        CommentNesting=>"comment_nesting",
        MediaTokenBytes=>"media_token_bytes",
        Parameters=>"parameters",
        TotalParameters=>"total_parameters",
        ContinuationIndex=>"continuation_index",
        CopyGrowth=>"copy_growth",
    }
}
record! { /// MIME preparation limit and its inclusive upper bound.
    LimitRecord {kind:LimitKind,max:u64}
}
record! { /// Bounded diagnostic facts without message payloads.
    ErrorRecord {code:String,#[serde(with="phase")] phase:eml_core::ErrorPhase,detail:String,section:Nullable<String>,limit:Nullable<LimitRecord>}
}
record! { /// Run-level diagnostic with a private publication probe receipt when applicable.
    RunErrorRecord {
        path:Nullable<ReportPathRecord>,
        code:String,
        #[serde(with="phase")] phase:eml_core::ErrorPhase,
        detail:String,
        section:Nullable<String>,
        limit:Nullable<LimitRecord>,
        cleanup:Nullable<CleanupRecord>
    }
}
record! { /// Metadata for one removed entity, without its contents.
    RemovedRecord {
        section:String,content_type:String,filename:Nullable<String>,encoded_bytes:u64,
        decoded_bytes:Nullable<u64>,sha256_decoded:Nullable<String>,
        #[serde(with="reason")] reason:eml_core::RemovalReason
    }
}
vocabulary! { /// Read-only action associated with a planned copy.
    Plan {Create=>"create",VerifyExisting=>"verify_existing",DeferredDestination=>"deferred_destination"}
}
vocabulary! { /// Typed reason an attachment-like entity was left in place.
    KeptReason {Referenced=>"referenced",Protected=>"protected",Encrypted=>"encrypted",EncodedForward=>"encoded_forward",Calendar=>"calendar",Report=>"report",Preamble=>"preamble",Epilogue=>"epilogue"}
}
record! { /// Metadata for one retained attachment-like entity.
    KeptRecord {section:String,content_type:String,filename:Nullable<String>,encoded_bytes:u64,reason:KeptReason}
}
record! { /// Retained detail counts, independently of inline or streamed detail.
    KeptDetails {kept_count:u32,omitted_kept:u32,kept:Vec<KeptRecord>,attachments_kept:bool}
}
record! { /// Observed facts about the deterministic removal note.
    NoteRecord {entries:u32,bytes:u64}
}
record! { /// Size, detail and note facts of an independently prepared candidate.
    CopyRecord {
        source_bytes:u64,copy_bytes:u64,size_change_bytes:i64,removal_count:u32,removed_bytes:u64,
        omitted_removals:u32,removed:Vec<RemovedRecord>,#[serde(flatten)] kept:KeptDetails,
        stripped_fields:Vec<String>,note:NoteRecord
    }
}
record! { /// One read-only plan, including optional existing-byte observations.
    PlannedRecord {destination:ReportPathRecord,#[serde(flatten)] copy:CopyRecord,plan:Plan,existing_observation:Nullable<ExistingRecord>}
}
record! { /// A checked, byte-identical existing copy.
    VerifiedRecord {destination:ReportPathRecord,#[serde(flatten)] copy:CopyRecord,existing_observation:ExistingRecord}
}
record! { /// A newly created copy with its observed receipts.
    CreatedRecord {destination:ReportPathRecord,#[serde(flatten)] copy:CopyRecord,publication:PublicationRecord}
}
record! { /// A source with no applicable attachment removal.
    NoChangeRecord {source_bytes:u64,#[serde(flatten)] kept:KeptDetails}
}
record! { /// Independent evidence from a refusal or unsuccessful attempt.
    FailureRecord {destination:Nullable<ReportPathRecord>,edit:Nullable<CopyRecord>,publication:PublicationRecord,existing_observation:Nullable<ExistingRecord>,error:ErrorRecord}
}
/// Terminal outcome and exactly the facts available for this outcome.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(any(test, feature = "decode"), derive(Deserialize))]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ItemOutcomeRecord {
    /// Read-only plan.
    Planned(PlannedRecord),
    /// Qualified existing copy.
    Verified(VerifiedRecord),
    /// Qualified newly created copy.
    Created(CreatedRecord),
    /// Nothing to remove.
    NoChange(NoChangeRecord),
    /// Input, policy, or destination refused the copy.
    Refused(FailureRecord),
    /// An actual operational failure.
    Failed(FailureRecord),
    /// Work started without a settled result.
    Uncertain(FailureRecord),
    /// An attempted item observed Stop.
    Stopped(FailureRecord),
    /// No item attempt was started.
    NotProcessed,
}
record! { /// One terminal item observation; index may have gaps.
    ItemRecord {index:u32,source:ReportPathRecord,#[serde(flatten)] outcome:ItemOutcomeRecord}
}
vocabulary! { /// Command which started a constituent run.
    RunKind {Check=>"check",Create=>"create",Continue=>"continue"}
}
record! { /// Identity of a run within its report. A CLI run has ordinal one.
    RunDescriptor {kind:RunKind,ordinal:u32}
}
record! { /// Header of a saved desktop batch containing complete run streams.
    BatchRecord {#[serde(deserialize_with = "protocol_version")] protocol:u32,program:String,version:String,runs:u32}
}
record! { /// Directory entries excluded from work.
    SkippedRecord {hidden:u32,link:u32,reserved_name:u32,other_extension:u32}
}
record! { /// Start facts emitted after core collection/admission.
    StartRecord {#[serde(deserialize_with = "protocol_version")] protocol:u32,program:String,version:String,run:RunDescriptor,check:bool,full_detail:bool,total:u32,collection_complete:bool,skipped:SkippedRecord}
}
record! { /// Summary counts checked against accepted item observations.
    #[derive(Default, PartialEq, Eq)]
    CountRecord {no_change:u32,created:u32,verified:u32,planned:u32,refused:u32,failed:u32,stopped:u32,uncertain:u32,not_processed:u32}
}
vocabulary! { /// Semantic run result at the time of summary emission.
    ResultValue {Success=>"success",Failure=>"failure",Interrupted=>"interrupted"}
}
impl From<eml_core::RunResult> for ResultValue {
    fn from(value: eml_core::RunResult) -> Self {
        match value {
            eml_core::RunResult::Success => Self::Success,
            eml_core::RunResult::Failure => Self::Failure,
            eml_core::RunResult::Interrupted => Self::Interrupted,
        }
    }
}
record! { /// One final summary, reflecting the run state at emission.
    SummaryRecord {counts:CountRecord,interrupted:bool,collection_complete:bool,run_error:Nullable<RunErrorRecord>,additional_folder_loss:Nullable<RunErrorRecord>,result:ResultValue}
}
record! { /// One source-order removed entity in a full-detail stream.
    RemovalDetailRecord {index:u32,offset:u32,part:RemovedRecord}
}
record! { /// One source-order retained entity in a full-detail stream.
    KeptDetailRecord {index:u32,offset:u32,part:KeptRecord}
}
record! { /// One leftover staging file observed in a planned output directory.
    ResidualFileRecord {path:ReportPathRecord,bytes:u64}
}
record! { /// Observed residual staging files in one directory.
    ResidueRecord {directory:ReportPathRecord,count:u32,paths:Vec<ResidualFileRecord>}
}
record! { /// One save directory whose filesystem cannot safely publish copies.
    FolderRefusalRecord {ordinal:u32,directory:ReportPathRecord,error:RunErrorRecord,count:u32}
}
record! { /// An unattempted discovery position affected by a folder refusal.
    FolderRefusedSourceRecord {ordinal:u32,index:u32,source:ReportPathRecord}
}
/// Current event records. Unknown event kinds and versions are refused.
#[derive(Clone, Debug, Serialize)]
#[cfg_attr(any(test, feature = "decode"), derive(Deserialize))]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventRecord {
    /// Header for a sequence of complete run streams.
    Batch(BatchRecord),
    /// Opening event.
    Start(StartRecord),
    /// One terminal item.
    Item(Box<ItemRecord>),
    /// One removed entity following its terminal item.
    RemovalDetail(RemovalDetailRecord),
    /// One retained entity following its terminal item.
    KeptDetail(KeptDetailRecord),
    /// Leftover temporary files observed in one directory.
    Residue(ResidueRecord),
    /// One reason all the following source positions could not start.
    FolderRefusal(Box<FolderRefusalRecord>),
    /// One position associated with the preceding folder refusal.
    FolderRefusedSource(FolderRefusedSourceRecord),
    /// Closing summary.
    Summary(Box<SummaryRecord>),
}

impl ItemOutcomeRecord {
    /// Prepared candidate data, when this outcome reached preparation.
    pub fn copy(&self) -> Option<&CopyRecord> {
        match self {
            Self::Planned(value) => Some(&value.copy),
            Self::Verified(value) => Some(&value.copy),
            Self::Created(value) => Some(&value.copy),
            Self::Refused(value)
            | Self::Failed(value)
            | Self::Uncertain(value)
            | Self::Stopped(value) => value.edit.value(),
            Self::NoChange(_) | Self::NotProcessed => None,
        }
    }

    /// Observed retained part details, if this outcome got that far.
    pub fn kept(&self) -> Option<&KeptDetails> {
        match self {
            Self::NoChange(value) => Some(&value.kept),
            _ => self.copy().map(|value| &value.kept),
        }
    }
}

/// Decode one complete LF-free protocol record using the same schema as output.
#[cfg(any(test, feature = "decode"))]
pub fn decode_record(bytes: &[u8]) -> Result<EventRecord, serde_json::Error> {
    if bytes.len() >= crate::MAX_LINE_BYTES {
        return Err(wire_error("Event exceeds the framed line limit"));
    }
    let record = serde_json::from_slice(bytes)?;
    match &record {
        EventRecord::Item(item) => {
            let outcome = &item.outcome;
            if let Some(copy) = outcome.copy()
                && (count_exceeds(
                    copy.removed.len(),
                    copy.omitted_removals,
                    copy.removal_count,
                ) || i128::from(copy.size_change_bytes)
                    != i128::from(copy.copy_bytes) - i128::from(copy.source_bytes))
            {
                return Err(wire_error("Inconsistent removal detail or copy size"));
            }
            if let Some(kept) = outcome.kept()
                && count_exceeds(kept.kept.len(), kept.omitted_kept, kept.kept_count)
            {
                return Err(wire_error("Inconsistent kept detail counts"));
            }
            if let ItemOutcomeRecord::Refused(failure)
            | ItemOutcomeRecord::Failed(failure)
            | ItemOutcomeRecord::Uncertain(failure)
            | ItemOutcomeRecord::Stopped(failure) = outcome
            {
                if matches!(outcome, ItemOutcomeRecord::Stopped(_))
                    != (failure.error.code == eml_core::ErrorCode::Interrupted.as_str())
                {
                    return Err(wire_error("Inconsistent item stop"));
                }
                validate_mime_limit(&failure.error.code, &failure.error.limit)?;
            }
        }
        EventRecord::Summary(summary) => {
            for error in [
                summary.run_error.value(),
                summary.additional_folder_loss.value(),
            ]
            .into_iter()
            .flatten()
            {
                validate_mime_limit(&error.code, &error.limit)?;
            }
        }
        EventRecord::Residue(residue)
            if residue.paths.len() > 64 || residue.paths.len() > residue.count as usize =>
        {
            return Err(wire_error("Inconsistent residual file counts"));
        }
        EventRecord::FolderRefusal(folder) => {
            if folder.ordinal == 0
                || folder.count == 0
                || folder.count as usize > eml_core::MAX_COLLECTED_ITEMS
                || folder.error.code != eml_core::ErrorCode::DestinationUnsupported.as_str()
                || folder.error.phase != eml_core::ErrorPhase::Admission
                || folder.error.section.value().is_some()
            {
                return Err(wire_error("Invalid save-folder refusal"));
            }
            validate_mime_limit(&folder.error.code, &folder.error.limit)?;
        }
        EventRecord::FolderRefusedSource(source)
            if source.ordinal == 0 || source.index as usize >= eml_core::MAX_COLLECTED_ITEMS =>
        {
            return Err(wire_error("Invalid folder-refused source position"));
        }
        EventRecord::Start(start)
            if start.run.ordinal == 0
                || start.check != (start.run.kind == RunKind::Check)
                || start.total as usize > eml_core::MAX_COLLECTED_ITEMS =>
        {
            return Err(wire_error("Inconsistent run description"));
        }
        _ => {}
    }
    Ok(record)
}

#[cfg(any(test, feature = "decode"))]
fn validate_mime_limit(code: &str, limit: &Nullable<LimitRecord>) -> Result<(), serde_json::Error> {
    let limit = limit.value();
    if limit.is_some() != (code == eml_core::ErrorCode::LimitExceeded.as_str())
        || limit.is_some_and(|limit| limit.max == 0)
    {
        return Err(wire_error("Inconsistent MIME preparation limit"));
    }
    Ok(())
}

#[cfg(any(test, feature = "decode"))]
fn count_exceeds(inline: usize, omitted: u32, total: u32) -> bool {
    inline + omitted as usize > total as usize
}

#[cfg(any(test, feature = "decode"))]
fn wire_error(message: &'static str) -> serde_json::Error {
    serde::de::Error::custom(message)
}

#[cfg(any(test, feature = "decode"))]
fn protocol_version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u32, D::Error> {
    let version = u32::deserialize(deserializer)?;
    if version == crate::PROTOCOL_VERSION {
        Ok(version)
    } else {
        Err(serde::de::Error::custom(
            "Unsupported event protocol version",
        ))
    }
}

// Core owns these closed domain vocabularies; JSON adaptation stays here.
mod phase {
    use serde::Serializer;
    #[cfg(any(test, feature = "decode"))]
    use serde::{Deserialize, Deserializer};
    pub(super) fn serialize<S: Serializer>(
        value: &eml_core::ErrorPhase,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(value.as_str())
    }
    #[cfg(any(test, feature = "decode"))]
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<eml_core::ErrorPhase, D::Error> {
        let value = String::deserialize(deserializer)?;
        eml_core::ErrorPhase::ALL
            .iter()
            .copied()
            .find(|phase| phase.as_str() == value)
            .ok_or_else(|| serde::de::Error::custom("Unknown operation phase"))
    }
}
mod reason {
    use serde::Serializer;
    #[cfg(any(test, feature = "decode"))]
    use serde::{Deserialize, Deserializer};
    pub(super) fn serialize<S: Serializer>(
        value: &eml_core::RemovalReason,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(value.as_str())
    }
    #[cfg(any(test, feature = "decode"))]
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<eml_core::RemovalReason, D::Error> {
        let value = String::deserialize(deserializer)?;
        eml_core::RemovalReason::ALL
            .iter()
            .copied()
            .find(|reason| reason.as_str() == value)
            .ok_or_else(|| serde::de::Error::custom("Unknown removal reason"))
    }
}

#[cfg(any(test, feature = "decode"))]
#[derive(Default)]
struct RunValidation {
    current: Option<StartRecord>,
    details: Option<PendingDetails>,
    last_index: Option<u32>,
    claimed_positions: Vec<bool>,
    folder_ordinal: u32,
    folder_sources_left: u32,
    counts: CountRecord,
    runs: u32,
}

#[cfg(any(test, feature = "decode"))]
struct PendingDetails {
    index: u32,
    removed: std::ops::Range<u32>,
    kept: std::ops::Range<u32>,
    removal_bytes_left: Option<u64>,
}

#[cfg(any(test, feature = "decode"))]
impl RunValidation {
    fn complete_details(&self) -> bool {
        self.details.as_ref().is_none_or(|pending| {
            pending.removed.is_empty()
                && pending.kept.is_empty()
                && pending.removal_bytes_left.unwrap_or(0) == 0
        })
    }

    fn record(&mut self, record: EventRecord) -> Result<(), serde_json::Error> {
        match record {
            EventRecord::Start(start)
                if self.current.is_none() && start.run.ordinal == self.runs + 1 =>
            {
                self.counts = CountRecord {
                    not_processed: start.total,
                    ..CountRecord::default()
                };
                self.claimed_positions = vec![false; start.total as usize];
                self.current = Some(start);
                self.last_index = None;
                self.folder_ordinal = 0;
                self.folder_sources_left = 0;
            }
            EventRecord::Item(item) if self.folder_ordinal == 0 && self.complete_details() => {
                let start = self
                    .current
                    .as_ref()
                    .ok_or_else(|| wire_error("Item before start"))?;
                if item.index >= start.total
                    || self.last_index.is_some_and(|last| item.index <= last)
                {
                    return Err(wire_error("Item outside the discovered inventory order"));
                }
                self.last_index = Some(item.index);
                self.claimed_positions[item.index as usize] = true;
                let count = match item.outcome {
                    ItemOutcomeRecord::NoChange(_) => Some(&mut self.counts.no_change),
                    ItemOutcomeRecord::Created(_) => Some(&mut self.counts.created),
                    ItemOutcomeRecord::Verified(_) => Some(&mut self.counts.verified),
                    ItemOutcomeRecord::Planned(_) => Some(&mut self.counts.planned),
                    ItemOutcomeRecord::Refused(_) => Some(&mut self.counts.refused),
                    ItemOutcomeRecord::Failed(_) => Some(&mut self.counts.failed),
                    ItemOutcomeRecord::Stopped(_) => Some(&mut self.counts.stopped),
                    ItemOutcomeRecord::Uncertain(_) => Some(&mut self.counts.uncertain),
                    ItemOutcomeRecord::NotProcessed => None,
                };
                if let Some(count) = count {
                    *count += 1;
                    self.counts.not_processed -= 1;
                }
                let removed = item.outcome.copy().map_or(Ok(0..0), |copy| {
                    detail_range(
                        start.full_detail,
                        copy.removed.len(),
                        copy.omitted_removals,
                        copy.removal_count,
                    )
                })?;
                let kept = item.outcome.kept().map_or(Ok(0..0), |kept| {
                    detail_range(
                        start.full_detail,
                        kept.kept.len(),
                        kept.omitted_kept,
                        kept.kept_count,
                    )
                })?;
                let removal_bytes_left = item
                    .outcome
                    .copy()
                    .filter(|copy| start.full_detail && copy.omitted_removals == 0)
                    .map(|copy| copy.removed_bytes);
                self.details = Some(PendingDetails {
                    index: item.index,
                    removed,
                    kept,
                    removal_bytes_left,
                });
            }
            EventRecord::RemovalDetail(detail) => {
                let pending = self
                    .details
                    .as_mut()
                    .ok_or_else(|| wire_error("Removal detail without item"))?;
                if detail.index != pending.index || pending.removed.next() != Some(detail.offset) {
                    return Err(wire_error("Removal detail outside item order"));
                }
                if let Some(bytes) = &mut pending.removal_bytes_left {
                    *bytes = bytes
                        .checked_sub(detail.part.encoded_bytes)
                        .ok_or_else(|| wire_error("Removal details exceed removed bytes"))?;
                }
            }
            EventRecord::KeptDetail(detail) => {
                let pending = self
                    .details
                    .as_mut()
                    .ok_or_else(|| wire_error("Kept detail without item"))?;
                if detail.index != pending.index
                    || !pending.removed.is_empty()
                    || pending.kept.next() != Some(detail.offset)
                {
                    return Err(wire_error("Kept detail outside item order"));
                }
            }
            EventRecord::Residue(_)
                if self.current.is_some()
                    && self.folder_ordinal == 0
                    && self.complete_details() =>
            {
                self.details = None;
            }
            EventRecord::FolderRefusal(folder)
                if self.current.is_some()
                    && self.complete_details()
                    && self.folder_sources_left == 0
                    && folder.ordinal == self.folder_ordinal + 1 =>
            {
                if folder.count > self.counts.not_processed {
                    return Err(wire_error("Folder refusal exceeds unprocessed work"));
                }
                self.details = None;
                self.folder_ordinal = folder.ordinal;
                self.folder_sources_left = folder.count;
            }
            EventRecord::FolderRefusedSource(source)
                if self.folder_sources_left > 0 && source.ordinal == self.folder_ordinal =>
            {
                let position = self
                    .claimed_positions
                    .get_mut(source.index as usize)
                    .ok_or_else(|| wire_error("Folder-refused source outside the inventory"))?;
                if std::mem::replace(position, true) {
                    return Err(wire_error("Folder-refused source already has a claim"));
                }
                self.folder_sources_left -= 1;
            }
            EventRecord::Summary(summary)
                if self.current.is_some()
                    && self.folder_sources_left == 0
                    && self.complete_details() =>
            {
                let start = self.current.take().expect("start checked above");
                if self.counts != summary.counts
                    || start.collection_complete != summary.collection_complete
                {
                    return Err(wire_error(
                        "Summary disagrees with discovered and emitted work",
                    ));
                }
                let folder_result = if summary.interrupted {
                    ResultValue::Interrupted
                } else {
                    ResultValue::Failure
                };
                if self.folder_ordinal != 0 && summary.result != folder_result {
                    return Err(wire_error("Summary result disagrees with folder refusals"));
                }
                self.details = None;
                self.runs += 1;
            }
            _ => return Err(wire_error("Invalid event order in report")),
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "decode"))]
fn detail_range(
    full_detail: bool,
    inline: usize,
    omitted: u32,
    total: u32,
) -> Result<std::ops::Range<u32>, serde_json::Error> {
    if omitted > total
        || (full_detail && inline != 0)
        || (!full_detail && inline != (total - omitted) as usize)
    {
        return Err(wire_error("Item details contradict the run's detail mode"));
    }
    Ok(0..if full_detail { total - omitted } else { 0 })
}

#[cfg(any(test, feature = "decode"))]
fn lines(bytes: &[u8]) -> Result<impl Iterator<Item = &[u8]>, serde_json::Error> {
    if bytes.len() >= crate::MAX_RUN_BYTES || !bytes.ends_with(b"\n") || bytes.contains(&b'\r') {
        return Err(wire_error("Invalid or oversized report framing"));
    }
    Ok(bytes[..bytes.len() - 1].split(|&byte| byte == b'\n'))
}

/// Validate a complete LF-framed standalone run stream.
#[cfg(any(test, feature = "decode"))]
pub fn validate_run(bytes: &[u8]) -> Result<(), serde_json::Error> {
    let mut validation = RunValidation::default();
    for line in lines(bytes)? {
        validation.record(decode_record(line)?)?;
    }
    if validation.current.is_some() || validation.runs != 1 {
        return Err(wire_error(
            "Standalone report does not contain one complete run",
        ));
    }
    Ok(())
}

/// Validate a complete LF-framed desktop batch including each constituent run.
/// The caller can decode individual events using [`decode_record`].
#[cfg(any(test, feature = "decode"))]
pub fn validate_batch(bytes: &[u8]) -> Result<(), serde_json::Error> {
    let mut lines = lines(bytes)?;
    let Some(header) = lines.next() else {
        return Err(wire_error("Batch header missing"));
    };
    let EventRecord::Batch(batch) = decode_record(header)? else {
        return Err(wire_error("Batch header missing"));
    };
    let mut validation = RunValidation::default();
    for line in lines {
        validation.record(decode_record(line)?)?;
    }
    if validation.current.is_some() || validation.runs != batch.runs {
        return Err(wire_error(
            "Batch run count does not match complete streams",
        ));
    }
    Ok(())
}

#[cfg(test)]
#[path = "schema_tests.rs"]
mod tests;
