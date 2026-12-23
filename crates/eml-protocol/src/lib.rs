//! Wire representation for the native Rust business library.
//!
//! Request decoding and native path output are independent of stdin reading,
//! signals and execution. Successful transport is not filesystem admission or a run.
#![forbid(unsafe_code)]

/// Canonical program identity, shared by both product adapters.
/// It identifies the wire contract; it does not imply invoking the CLI binary.
pub const PROGRAM_ID: &str = eml_core::product::CLI_NAME;

/// Version of the only accepted wire contract.
pub const PROTOCOL_VERSION: u32 = 3;

mod event;
mod output;
mod output_buffer;
mod path;
#[path = "schema.rs"]
pub mod records;
mod request;
pub use output::{JsonSink, MAX_LINE_BYTES, MAX_RUN_BYTES, write_batch_header};
pub use output_buffer::BoundedEventBuffer;
pub use path::{NativePathValue, PathValue};
pub use records::{RunDescriptor, RunKind};
pub use request::{MAX_REQUEST_BYTES, RequestDecodeError, decode_request};
