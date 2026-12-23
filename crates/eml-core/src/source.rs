//! Bounded native reading and the one pure MIME preparation capability.
use crate::fs::{BoundFile, BoundFileError, FileSignature};
use crate::{
    AdmissionLimit, ErrorCode, ErrorPhase, MimeBound, PreparationError, PreparedMessage, Refusal,
    RunControl,
};
use sha2::{Digest, Sha256};
use std::io;

const READ_CHUNK_BYTES: usize = 64 * 1024;

/// Native source preparation failed before producing a verified held-source value.
#[derive(Debug)]
pub enum SourcePreparationError {
    /// Cooperative cancellation while obtaining or validating source bytes.
    InterruptedRead,
    /// Native binding/type facts or inability to inspect them.
    Binding(BoundFileError),
    /// Actual positional data-read failure, distinct from metadata inspection.
    Read(io::Error),
    /// Existing pure preparation refusal/interruption, or a stable raw-size refusal.
    Preparation(PreparationError),
}
impl SourcePreparationError {
    /// Classify through the one core semantic catalog, never error prose.
    pub const fn code(&self) -> ErrorCode {
        match self {
            Self::InterruptedRead => ErrorCode::Interrupted,
            Self::Binding(BoundFileError::NotRegular) => ErrorCode::SourceNotRegular,
            Self::Binding(BoundFileError::Changed) => ErrorCode::SourceChanged,
            Self::Binding(BoundFileError::ObservationFailed(_)) | Self::Read(_) => {
                ErrorCode::ReadFailed
            }
            Self::Preparation(error) => ErrorCode::from_preparation(error),
        }
    }
    /// Phase of this preparation operation. Later publication-time source
    /// revalidation returns native facts separately and chooses its own context.
    pub const fn phase(&self) -> ErrorPhase {
        match self {
            Self::Preparation(_) => ErrorPhase::Prepare,
            Self::InterruptedRead | Self::Binding(_) | Self::Read(_) => ErrorPhase::Read,
        }
    }
}
impl std::fmt::Display for SourcePreparationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InterruptedRead => f.write_str("Source reading interrupted"),
            Self::Binding(error) => std::fmt::Display::fmt(error, f),
            Self::Read(error) => write!(f, "Source data read failed: {error}"),
            Self::Preparation(error) => std::fmt::Display::fmt(error, f),
        }
    }
}
impl std::error::Error for SourcePreparationError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InterruptedRead => None,
            Self::Binding(error) => Some(error),
            Self::Read(error) => Some(error),
            Self::Preparation(error) => Some(error),
        }
    }
}
impl From<BoundFileError> for SourcePreparationError {
    fn from(error: BoundFileError) -> Self {
        Self::Binding(error)
    }
}
impl From<PreparationError> for SourcePreparationError {
    fn from(error: PreparationError) -> Self {
        Self::Preparation(error)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct SourceContentId([u8; 32]);

impl SourceContentId {
    fn from_snapshot(bytes: &[u8], control: &RunControl) -> Result<Self, SourcePreparationError> {
        let mut digest = Sha256::new();
        for chunk in bytes.chunks(READ_CHUNK_BYTES) {
            read_checkpoint(control)?;
            digest.update(chunk);
        }
        Ok(Self(digest.finalize().into()))
    }

    pub(super) fn from_bound(
        file: &BoundFile,
        inventory: FileSignature,
        control: &RunControl,
    ) -> Result<Self, SourcePreparationError> {
        let initial = check_source(file, inventory, control)?;
        let mut digest = Sha256::new();
        let complete = read_chunks(
            |buffer, offset| file.read_at(buffer, offset),
            initial.size,
            control,
            MimeBound::MessageBytes.max(),
            |chunk| digest.update(chunk),
        )?;
        validate_binding(|| file.check_binding(), control)?;
        if !complete {
            return Err(oversize());
        }
        Ok(Self(digest.finalize().into()))
    }
}

/// Content observations captured only when a Check or reviewed Create needs them.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct ContentIds {
    pub(super) source: SourceContentId,
    pub(super) copy: SourceContentId,
}

/// Independently verified MIME output tied to the original read-only held file.
/// Construction is private; source bytes are not retained after preparation.
/// This is not a filesystem snapshot, publication receipt or run outcome.
pub struct PreparedSource {
    source: BoundFile,
    message: PreparedMessage,
    content_ids: Option<ContentIds>,
}
impl PreparedSource {
    pub(super) fn identity(&self) -> crate::fs::Identity {
        self.source.initial_signature().identity
    }
    pub(super) fn bound_file(&self) -> &BoundFile {
        &self.source
    }
    pub(super) fn content_ids(&self) -> Option<ContentIds> {
        self.content_ids
    }
    /// Immutable output bytes and metadata from the existing pure preparer.
    pub fn message(&self) -> &PreparedMessage {
        &self.message
    }
    /// Initial length, qualified against actual EOF/read count during preparation.
    pub fn source_length(&self) -> u64 {
        self.source.initial_signature().size
    }
    /// Reobserve the held source and its binding without assigning a workflow
    /// phase. A later publisher must still call this at its required boundaries.
    /// Success is a current observation, not permanent or atomic stability.
    pub fn revalidate(&self) -> Result<(), BoundFileError> {
        self.source.check_binding()
    }
}

fn read_checkpoint(control: &RunControl) -> Result<(), SourcePreparationError> {
    if control.is_stopped() {
        Err(SourcePreparationError::InterruptedRead)
    } else {
        Ok(())
    }
}
fn validate_binding(
    mut check: impl FnMut() -> Result<(), BoundFileError>,
    control: &RunControl,
) -> Result<(), SourcePreparationError> {
    loop {
        read_checkpoint(control)?;
        match check() {
            Err(BoundFileError::ObservationFailed(error))
                if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error.into()),
            Ok(()) => return read_checkpoint(control),
        }
    }
}
enum ObtainedBytes {
    Complete(Vec<u8>),
    OverLimit,
}

// The private limit parameter permits small independent boundary/cancellation
// tests. Production always supplies the MIME preparation bound.
fn obtain_bytes(
    read: impl FnMut(&mut [u8], u64) -> io::Result<usize>,
    initial_size: u64,
    control: &RunControl,
    limit: usize,
) -> Result<ObtainedBytes, SourcePreparationError> {
    let mut bytes = Vec::with_capacity(initial_size.min(limit as u64 + 1) as usize);
    if read_chunks(read, initial_size, control, limit, |chunk| {
        bytes.extend_from_slice(chunk)
    })? {
        Ok(ObtainedBytes::Complete(bytes))
    } else {
        Ok(ObtainedBytes::OverLimit)
    }
}

/// Read through actual EOF or the byte beyond the limit. The consumer may retain
/// a snapshot for preparation or only a digest for read-only cohort validation.
fn read_chunks(
    mut read: impl FnMut(&mut [u8], u64) -> io::Result<usize>,
    initial_size: u64,
    control: &RunControl,
    limit: usize,
    mut receive: impl FnMut(&[u8]),
) -> Result<bool, SourcePreparationError> {
    let cap = limit
        .checked_add(1)
        .expect("Raw limit must fit its EOF probe");
    let mut buffer = [0; READ_CHUNK_BYTES];
    let mut offset = 0;
    loop {
        read_checkpoint(control)?;
        if offset == cap {
            return Ok(false);
        }
        let length = READ_CHUNK_BYTES.min(cap - offset);
        let amount = match read(&mut buffer[..length], offset as u64) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(SourcePreparationError::Read(error)),
            Ok(amount) => amount,
        };
        read_checkpoint(control)?;
        if amount == 0 {
            return if offset as u64 == initial_size {
                Ok(true)
            } else {
                Err(BoundFileError::Changed.into())
            };
        }
        offset += amount;
        if offset as u64 > initial_size {
            return Err(BoundFileError::Changed.into());
        }
        receive(&buffer[..amount]);
    }
}

fn oversize() -> SourcePreparationError {
    crate::error(
        Refusal::LimitExceeded(AdmissionLimit::Source(MimeBound::MessageBytes)),
        "Raw source exceeds the admitted byte limit",
    )
    .into()
}

fn check_source(
    file: &BoundFile,
    inventory: FileSignature,
    control: &RunControl,
) -> Result<FileSignature, SourcePreparationError> {
    read_checkpoint(control)?;
    let initial = file.initial_signature();
    if initial != inventory {
        return Err(BoundFileError::Changed.into());
    }
    validate_binding(|| file.check_binding(), control)?;
    if initial.size > MimeBound::MessageBytes.max() as u64 {
        return Err(oversize());
    }
    Ok(initial)
}

/// Source classification after checked read and reobservation.
pub enum SourcePreparation {
    /// An admitted source with no supported removals.
    NoChange(crate::NoChange),
    /// A verified edit tied to the held source.
    Edited(Box<PreparedSource>),
}

/// Read one ordinary held source and independently classify it.
///
/// Inventory equality, bounded reads through EOF (or one byte over the raw limit),
/// native signature/binding checks and cooperative checkpoints precede a result.
/// Source reads are read-only. No destinations, staging, synchronization, run
/// metadata budget, event delivery or global signal state are involved.
/// The original file remains held by a successful value until that value drops.
pub fn prepare_source(
    source: BoundFile,
    inventory: FileSignature,
    control: &RunControl,
) -> Result<SourcePreparation, SourcePreparationError> {
    prepare_source_observed(
        source,
        inventory,
        control,
        false,
        || {},
        #[cfg(test)]
        |_| {},
    )
}

pub(super) fn prepare_source_observed(
    source: BoundFile,
    inventory: FileSignature,
    control: &RunControl,
    identify_content: bool,
    started: impl FnOnce(),
    #[cfg(test)] progress: impl Fn(ErrorPhase),
) -> Result<SourcePreparation, SourcePreparationError> {
    let initial = check_source(&source, inventory, control)?;
    let mut started = Some(started);
    let obtained = obtain_bytes(
        |buffer, offset| {
            if let Some(started) = started.take() {
                started();
                #[cfg(test)]
                crate::run::approval_work::read();
            }
            let read = source.read_at(buffer, offset);
            #[cfg(test)]
            if offset == 0 && read.as_ref().is_ok_and(|amount| *amount > 0) {
                progress(ErrorPhase::Read);
            }
            read
        },
        initial.size,
        control,
        MimeBound::MessageBytes.max(),
    )?;
    // A capped prefix is not a stable oversize refusal until these checks pass.
    validate_binding(|| source.check_binding(), control)?;
    let bytes = match obtained {
        ObtainedBytes::OverLimit => return Err(oversize()),
        ObtainedBytes::Complete(bytes) => bytes,
    };
    #[cfg(test)]
    {
        progress(ErrorPhase::Prepare);
        crate::run::approval_work::prepare();
    }
    // Preparation can compact the same buffer in place. Bind review to the
    // complete original snapshot before handing the buffer over.
    let source_id = identify_content
        .then(|| SourceContentId::from_snapshot(&bytes, control))
        .transpose()?;
    let message = eml_message::prepare_snapshot(bytes, control);
    if matches!(message, Err(PreparationError::Interrupted)) {
        return Err(PreparationError::Interrupted.into());
    }
    let content_ids = match (&message, source_id) {
        (Ok(crate::Preparation::Edited(message)), Some(source)) => Some(ContentIds {
            source,
            copy: SourceContentId::from_snapshot(message.as_bytes(), control)?,
        }),
        _ => None,
    };
    validate_binding(|| source.check_binding(), control)?;
    Ok(match message? {
        crate::Preparation::NoChange(facts) => SourcePreparation::NoChange(crate::NoChange {
            source_bytes: initial.size,
            retention: facts.retention,
            kept_count: facts.kept.len(),
            kept: facts.kept,
            attachments_kept: facts.attachments_kept,
        }),
        crate::Preparation::Edited(message) => {
            SourcePreparation::Edited(Box::new(PreparedSource {
                source,
                message,
                content_ids,
            }))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binding_observation_retries_only_native_interruptions() {
        let fault = |kind| Err(BoundFileError::ObservationFailed(io::Error::from(kind)));
        let control = RunControl::default();
        let mut attempts = [fault(io::ErrorKind::Interrupted), Ok(())].into_iter();
        validate_binding(|| attempts.next().unwrap(), &control).unwrap();
        assert!(attempts.next().is_none());
        let mut attempts = [fault(io::ErrorKind::PermissionDenied)].into_iter();
        let error = validate_binding(|| attempts.next().unwrap(), &control).unwrap_err();
        let SourcePreparationError::Binding(BoundFileError::ObservationFailed(native)) = error
        else {
            panic!("Unexpected binding failure: {error:?}");
        };
        assert_eq!(native.kind(), io::ErrorKind::PermissionDenied);
        let mut attempts = [fault(io::ErrorKind::Interrupted)].into_iter();
        let stopped = validate_binding(
            || {
                control.request_stop();
                attempts.next().unwrap()
            },
            &control,
        );
        assert!(matches!(
            stopped,
            Err(SourcePreparationError::InterruptedRead)
        ));
    }
    use std::error::Error;
    fn changed(result: Result<ObtainedBytes, SourcePreparationError>) {
        assert!(matches!(
            result,
            Err(SourcePreparationError::Binding(BoundFileError::Changed))
        ));
    }
    #[test]
    fn short_reads_preserve_all_bytes_with_bounded_buffers_and_offsets() {
        let expected = vec![b'x'; 128 * 1024 + 17];
        let mut next = 0;
        let mut calls = 0;
        let result = obtain_bytes(
            |buffer, offset| {
                assert_eq!(offset as usize, next);
                assert!(buffer.len() <= 64 * 1024);
                calls += 1;
                let amount = buffer.len().min(10007).min(expected.len() - next);
                buffer[..amount].copy_from_slice(&expected[next..next + amount]);
                next += amount;
                assert!(amount > 0 || offset as usize == expected.len());
                Ok(amount)
            },
            expected.len() as u64,
            &RunControl::default(),
            expected.len() + 10,
        )
        .unwrap();
        let ObtainedBytes::Complete(actual) = result else {
            panic!("Expected actual EOF");
        };
        assert_eq!(actual, expected);
        // The size bound also permits efficient reads with this short-read schedule.
        assert!(calls <= 16, "128 KiB took {calls} positional reads");
    }
    #[test]
    fn exact_limit_requires_a_one_byte_eof_probe_after_a_short_read() {
        let mut calls = Vec::new();
        let result = obtain_bytes(
            |buffer, offset| {
                assert!(calls.len() < 2, "An EOF probe must terminate the read");
                calls.push((buffer.len(), offset));
                let count = if offset == 0 { 7 } else { 0 };
                buffer[..count].fill(b'x');
                Ok(count)
            },
            7,
            &RunControl::default(),
            7,
        )
        .unwrap();
        assert!(matches!(result, ObtainedBytes::Complete(bytes) if bytes == b"xxxxxxx"));
        assert_eq!(calls, [(8, 0), (1, 7)]);
    }
    #[test]
    fn an_oversized_prefix_stops_at_limit_plus_one_without_inventing_eof() {
        let mut calls = 0;
        let result = obtain_bytes(
            |buffer, offset| {
                calls += 1;
                assert_eq!(offset, 0);
                assert_eq!(buffer.len(), 8);
                buffer.fill(b'x');
                Ok(8)
            },
            1000,
            &RunControl::default(),
            7,
        )
        .unwrap();
        assert!(matches!(result, ObtainedBytes::OverLimit));
        assert_eq!(calls, 1);
    }
    #[test]
    fn observed_growth_or_early_eof_is_changed_not_a_stable_size_refusal() {
        changed(obtain_bytes(
            |buffer, _| {
                buffer.fill(b'x');
                Ok(8)
            },
            7,
            &RunControl::default(),
            7,
        ));
        let mut observations = [0].into_iter();
        changed(obtain_bytes(
            |_, _| Ok(observations.next().expect("EOF must terminate the read")),
            1000,
            &RunControl::default(),
            7,
        ));
    }
    #[test]
    fn interrupted_reads_retry_only_after_a_cooperative_checkpoint() {
        let control = RunControl::default();
        let mut calls = 0;
        let result = obtain_bytes(
            |_, _| {
                calls += 1;
                assert_eq!(calls, 1, "A stopped reader cannot start a second call");
                control.request_stop();
                Err(io::Error::from(io::ErrorKind::Interrupted))
            },
            1,
            &control,
            1,
        );
        assert!(matches!(
            result,
            Err(SourcePreparationError::InterruptedRead)
        ));
        assert_eq!(calls, 1);
        let mut calls = 0;
        let result = obtain_bytes(
            |buffer, offset| {
                calls += 1;
                assert!(calls <= 3, "Interrupted read and EOF must not spin");
                if calls == 1 {
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                if offset == 0 {
                    buffer[0] = b'x';
                    Ok(1)
                } else {
                    Ok(0)
                }
            },
            1,
            &RunControl::default(),
            1,
        )
        .unwrap();
        assert!(matches!(result, ObtainedBytes::Complete(bytes) if bytes == b"x"));
        assert_eq!(calls, 3);
    }
    #[test]
    fn stop_at_eof_or_size_boundary_precedes_acceptance_or_refusal() {
        for (initial, amount) in [(0, 0), (1000, 8)] {
            let control = RunControl::default();
            let result = obtain_bytes(
                |buffer, _| {
                    buffer[..amount].fill(b'x');
                    control.request_stop();
                    Ok(amount)
                },
                initial,
                &control,
                7,
            );
            assert!(matches!(
                result,
                Err(SourcePreparationError::InterruptedRead)
            ));
        }
    }
    #[test]
    fn data_io_metadata_and_preparation_causes_keep_their_operation_context() {
        let mut faults = [5].into_iter();
        let error = match obtain_bytes(
            |_, _| {
                Err(io::Error::from_raw_os_error(
                    faults.next().expect("Native error must terminate the read"),
                ))
            },
            1,
            &RunControl::default(),
            1,
        ) {
            Err(error) => error,
            Ok(_) => panic!("A real read error cannot produce bytes"),
        };
        assert!(matches!(&error, SourcePreparationError::Read(_)));
        assert_eq!(
            error
                .source()
                .unwrap()
                .downcast_ref::<io::Error>()
                .unwrap()
                .raw_os_error(),
            Some(5)
        );
        assert_eq!(error.code(), ErrorCode::ReadFailed);
        assert_eq!(error.phase(), ErrorPhase::Read);
        let metadata = SourcePreparationError::Binding(BoundFileError::ObservationFailed(
            io::Error::new(io::ErrorKind::InvalidData, "Unusable metadata"),
        ));
        assert_eq!(metadata.code(), ErrorCode::ReadFailed);
        assert_eq!(metadata.phase(), ErrorPhase::Read);
        assert_eq!(
            SourcePreparationError::InterruptedRead.phase(),
            ErrorPhase::Read
        );
        let preparation = SourcePreparationError::Preparation(PreparationError::Interrupted);
        assert_eq!(preparation.code(), ErrorCode::Interrupted);
        assert_eq!(preparation.phase(), ErrorPhase::Prepare);
    }
}
