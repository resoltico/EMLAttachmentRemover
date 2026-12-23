//! Checked whole-event delivery. A failed sink never starts a replacement stream.
use crate::{
    event::{self, DetailSelection},
    records::{BatchRecord, EventRecord, RunDescriptor},
};
use eml_core::{Event, EventSink, KeptPart, RemovedPart};
use std::io::{self, Write};

/// Maximum encoded protocol line, including its terminating LF byte.
pub const MAX_LINE_BYTES: usize = 64 * 1024 * 1024;
const MAX_JSON_PAYLOAD_BYTES: usize = MAX_LINE_BYTES - b"\n".len();
/// Strict upper bound on encoded events retained/delivered for one run.
pub const MAX_RUN_BYTES: usize = 256 * 1024 * 1024;
const MAX_RUN_PAYLOAD_BYTES: usize = MAX_RUN_BYTES - 1;

use crate::BoundedEventBuffer as LimitedBuffer;

/// Variable detail admitted across a run, shared by removals and kept parts.
/// The counters select source-order prefixes without discarding aggregate facts.
#[derive(Default)]
struct DetailBudget {
    entries: usize,
    bytes: usize,
}

impl DetailBudget {
    const MAX_ENTRIES: usize = 20_000;
    const MAX_BYTES: usize = 6 * 1024 * 1024;

    fn include(&mut self, bytes: usize) -> bool {
        if self.entries == Self::MAX_ENTRIES || self.bytes.saturating_add(bytes) > Self::MAX_BYTES {
            return false;
        }
        self.entries += 1;
        self.bytes += bytes;
        true
    }

    fn select<'a>(
        &mut self,
        removed: &'a [RemovedPart],
        kept: &'a [KeptPart],
    ) -> DetailSelection<'a> {
        let removed_count = removed
            .iter()
            .take_while(|part| {
                self.include(detail_bytes(
                    &part.section,
                    &part.content_type,
                    part.filename.as_ref(),
                ))
            })
            .count();
        let kept_count = kept
            .iter()
            .take_while(|part| {
                self.include(detail_bytes(
                    &part.section,
                    &part.content_type,
                    part.filename.as_ref(),
                ))
            })
            .count();
        DetailSelection {
            removed: &removed[..removed_count],
            kept: &kept[..kept_count],
        }
    }
}

fn detail_bytes(section: &str, media: &str, name: Option<&eml_core::Filename>) -> usize {
    // A replacement character can occupy three UTF-8 bytes per rejected byte.
    section.len() + media.len() + name.map_or(0, |name| name.as_bytes().len() * 3)
}

/// Write the one header preceding all complete runs in a saved batch.
pub fn write_batch_header(writer: &mut impl Write, runs: u32) -> io::Result<()> {
    let mut buffer = LimitedBuffer::new(MAX_JSON_PAYLOAD_BYTES);
    event::write_ascii(
        &mut buffer,
        &EventRecord::Batch(BatchRecord {
            protocol: crate::PROTOCOL_VERSION,
            program: event::PROGRAM.into(),
            version: event::VERSION.into(),
            runs,
        }),
    )
    .map_err(io::Error::other)?;
    buffer.bytes.push(b'\n');
    writer.write_all(&buffer.bytes)
}

/// JSON Lines adapter to borrowed Core events. It makes no filesystem, outcome
/// or count decisions; even an undelivered summary is a checked sink failure.
pub struct JsonSink<W> {
    writer: W,
    attempted_bytes: usize,
    failed: bool,
    full_detail: bool,
    run: Option<RunDescriptor>,
    details: DetailBudget,
}
impl JsonSink<LimitedBuffer> {
    /// Capture one complete run in memory using the protocol's byte bound.
    pub fn capture() -> Self {
        Self::new(LimitedBuffer::new(MAX_RUN_PAYLOAD_BYTES))
    }
}
impl<W: Write> JsonSink<W> {
    /// Start one new protocol stream on an explicitly supplied checked writer.
    pub fn new(writer: W) -> Self {
        Self {
            writer,
            attempted_bytes: 0,
            failed: false,
            full_detail: false,
            run: None,
            details: DetailBudget::default(),
        }
    }
    /// Stream admitted detail as separate bounded records.
    pub fn full_detail(writer: W) -> Self {
        Self {
            full_detail: true,
            ..Self::new(writer)
        }
    }
    /// Bind this sink to a particular run in a saved batch.
    pub fn for_run(mut self, run: RunDescriptor) -> Self {
        self.run = Some(run);
        self
    }

    fn deliver(
        &mut self,
        serialize: impl FnOnce(&mut LimitedBuffer) -> serde_json::Result<()>,
    ) -> io::Result<()> {
        let mut buffer = LimitedBuffer::new(MAX_JSON_PAYLOAD_BYTES);
        serialize(&mut buffer).map_err(io::Error::other)?;
        buffer.bytes.push(b'\n');
        self.attempted_bytes = self
            .attempted_bytes
            .checked_add(buffer.bytes.len())
            .filter(|total| *total <= MAX_RUN_PAYLOAD_BYTES)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Protocol run exceeds its encoded byte bound",
                )
            })?;
        self.writer.write_all(&buffer.bytes)?;
        self.writer.flush()
    }

    /// Recover the supplied writer without another write/flush attempt.
    pub fn into_inner(self) -> W {
        self.writer
    }
}
impl<W: Write> EventSink for JsonSink<W> {
    fn emit(&mut self, event: Event<'_>) -> io::Result<()> {
        if self.failed {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Protocol stream already failed",
            ));
        }
        let result = (|| {
            let full_detail = self.full_detail;
            match &event {
                Event::Item(item) => {
                    let removed = item
                        .result
                        .metadata()
                        .map_or(&[][..], |metadata| metadata.full_removal_detail());
                    let details = self.details.select(removed, item.result.full_kept_detail());
                    self.deliver(|buffer| {
                        event::write_json(buffer, &event, details, full_detail, None)
                    })?;
                    if full_detail {
                        for (offset, part) in details.removed.iter().enumerate() {
                            self.deliver(|buffer| {
                                event::write_removed(buffer, item.index, offset, part)
                            })?;
                        }
                        for (offset, part) in details.kept.iter().enumerate() {
                            self.deliver(|buffer| {
                                event::write_kept(buffer, item.index, offset, part)
                            })?;
                        }
                    }
                }
                Event::Start(_) => {
                    let run = self.run.clone();
                    self.deliver(|buffer| {
                        event::write_json(
                            buffer,
                            &event,
                            DetailSelection::default(),
                            full_detail,
                            run.as_ref(),
                        )
                    })?;
                }
                Event::Summary(summary) => {
                    for residue in summary.residue() {
                        self.deliver(|buffer| event::write_residue(buffer, residue))?;
                    }
                    for (index, refusal) in summary.folder_refusals().iter().enumerate() {
                        let ordinal = event::count(index + 1);
                        self.deliver(|buffer| {
                            event::write_folder_refusal(buffer, ordinal, refusal)
                        })?;
                        for source in &refusal.items {
                            self.deliver(|buffer| {
                                event::write_folder_refused_source(buffer, ordinal, source)
                            })?;
                        }
                    }
                    self.deliver(|buffer| {
                        event::write_json(
                            buffer,
                            &event,
                            DetailSelection::default(),
                            full_detail,
                            None,
                        )
                    })?;
                }
            }
            Ok(())
        })();
        self.failed = result.is_err();
        result
    }
}

#[cfg(test)]
#[path = "../../../tests/support/output_writer.rs"]
mod output_writer;

#[cfg(test)]
mod tests {
    use super::output_writer::{Writer, start};
    use super::*;
    fn expected_json_start() -> String {
        format!(
            "{{\"type\":\"start\",\"protocol\":{},\"program\":\"emlattachmentremover\",\"version\":\"{}\",\"run\":{{\"kind\":\"check\",\"ordinal\":1}},\"check\":true,\"full_detail\":false,\"total\":1,\"collection_complete\":true,\"skipped\":{{\"hidden\":0,\"link\":0,\"reserved_name\":0,\"other_extension\":0}}}}\n",
            crate::PROTOCOL_VERSION,
            env!("CARGO_PKG_VERSION")
        )
    }
    #[test]
    fn hand_authored_start_has_one_compact_lf_and_checked_flush() {
        let mut sink = JsonSink::new(Writer::default());
        sink.emit(Event::Start(&start())).unwrap();
        let writer = sink.into_inner();
        let expected = format!(
            "{{\"type\":\"start\",\"protocol\":{},\"program\":\"emlattachmentremover\",\"version\":\"{}\",\"run\":{{\"kind\":\"check\",\"ordinal\":1}},\"check\":true,\"full_detail\":false,\"total\":1,\"collection_complete\":true,\"skipped\":{{\"hidden\":0,\"link\":0,\"reserved_name\":0,\"other_extension\":0}}}}\n",
            crate::PROTOCOL_VERSION,
            env!("CARGO_PKG_VERSION")
        );
        assert_eq!(writer.bytes, expected.as_bytes());
        assert_eq!(writer.flush_calls, 1);
    }
    #[test]
    fn partial_write_and_flush_failures_permanently_stop_json_output() {
        for flush in [false, true] {
            let mut sink = JsonSink::new(Writer {
                remaining: (!flush).then_some(7),
                fail_flush: flush,
                ..Writer::default()
            });
            assert!(sink.emit(Event::Start(&start())).is_err());
            let expected = expected_json_start();
            assert_eq!(
                sink.writer.bytes,
                if flush {
                    expected.as_bytes()
                } else {
                    &expected.as_bytes()[..7]
                }
            );
            assert_eq!(sink.writer.flush_calls, usize::from(flush));

            let calls = (
                sink.writer.write_calls,
                sink.writer.flush_calls,
                sink.writer.bytes.len(),
            );
            assert!(sink.emit(Event::Start(&start())).is_err());
            assert_eq!(
                (
                    sink.writer.write_calls,
                    sink.writer.flush_calls,
                    sink.writer.bytes.len()
                ),
                calls
            );
        }
    }
    #[test]
    fn exact_line_bound_reserves_lf_and_one_more_byte_is_rejected() {
        assert_eq!(MAX_LINE_BYTES, 67_108_864);
        assert_eq!(MAX_JSON_PAYLOAD_BYTES, 67_108_863);
        let mut buffer = LimitedBuffer::new(MAX_JSON_PAYLOAD_BYTES);
        let chunk = vec![b'x'; 65_536];
        while buffer.bytes.len() + chunk.len() < MAX_LINE_BYTES {
            buffer.write_all(&chunk).unwrap();
        }
        let remainder = MAX_LINE_BYTES - 1 - buffer.bytes.len();
        buffer.write_all(&chunk[..remainder]).unwrap();
        assert_eq!(buffer.bytes.len() + 1, MAX_LINE_BYTES);
        assert_eq!(
            buffer.write(b"x").unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(buffer.bytes.len(), MAX_LINE_BYTES - 1);
    }
    #[test]
    fn run_bound_failure_happens_before_output_and_does_not_restart() {
        assert_eq!(MAX_RUN_BYTES, 268_435_456);
        let mut sink = JsonSink::new(Writer::default());
        let line = expected_json_start();
        sink.attempted_bytes = MAX_RUN_BYTES - line.len() - 1;
        sink.emit(Event::Start(&start())).unwrap();
        assert_eq!(sink.writer.bytes, line.as_bytes());
        assert_eq!(sink.attempted_bytes, MAX_RUN_BYTES - 1);
        // The entire next record would reach the exclusive ceiling.
        let mut sink = JsonSink::new(Writer::default());
        sink.attempted_bytes = MAX_RUN_BYTES - line.len();
        assert!(sink.emit(Event::Start(&start())).is_err());
        assert!(sink.writer.bytes.is_empty());
        assert_eq!(sink.writer.flush_calls, 0);
        assert!(sink.failed);
        assert!(sink.emit(Event::Start(&start())).is_err());
        assert!(sink.writer.bytes.is_empty());
        assert_eq!((sink.writer.write_calls, sink.writer.flush_calls), (0, 0));
    }
}

#[test]
fn shared_detail_budget_bounds_twenty_thousand_possible_parts() {
    use eml_core::{Filename, KeepReason, RemovalReason};

    let longest_media = format!("{}/{}", "t".repeat(127), "s".repeat(127));
    let deepest_section = ["9999"; 64].join(".");
    let removed = vec![
        RemovedPart {
            section: deepest_section.clone(),
            content_type: longest_media.clone(),
            filename: Some(Filename::from("\x01".repeat(512).into_bytes())),
            bytes: 42,
            decoded_bytes: Some(0),
            sha256_decoded: Some([0; 32]),
            reason: RemovalReason::Attachment,
        };
        10_000
    ];
    let kept = vec![
        KeptPart {
            section: deepest_section,
            content_type: longest_media,
            filename: Some(Filename::from("🦀".repeat(128).into_bytes())),
            encoded_bytes: 42,
            reason: KeepReason::Referenced,
        };
        10_000
    ];
    let mut budget = DetailBudget::default();
    let first = budget.select(&removed[..1_000], &kept);
    assert_eq!(first.removed.len(), 1_000);
    assert!(first.kept.len() < kept.len());
    assert!(!first.kept.is_empty());
    let remaining = budget.select(&removed[1_000..], &kept[first.kept.len()..]);
    assert!(remaining.removed.is_empty() && remaining.kept.is_empty());
    assert!(budget.bytes <= DetailBudget::MAX_BYTES);
    let mut total = 0;
    for (offset, part) in first.removed.iter().enumerate() {
        let mut buffer = LimitedBuffer::new(MAX_JSON_PAYLOAD_BYTES);
        event::write_removed(&mut buffer, 0, offset, part).unwrap();
        assert!(buffer.bytes.len() < MAX_LINE_BYTES);
        total += buffer.bytes.len() + 1;
    }
    for (offset, part) in first.kept.iter().enumerate() {
        let mut buffer = LimitedBuffer::new(MAX_JSON_PAYLOAD_BYTES);
        event::write_kept(&mut buffer, 0, offset, part).unwrap();
        assert!(buffer.bytes.len() < MAX_LINE_BYTES);
        total += buffer.bytes.len() + 1;
    }
    assert!(total < MAX_RUN_BYTES);
}
