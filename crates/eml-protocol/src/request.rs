//! Strict bounded protocol input; JSON never enters the business library.
use crate::records::NativePathRecord;
use eml_core::{OutputLocation, RequestPath, RequestPathError, RunMode, RunRequest};
use serde::{Deserialize, Deserializer};
use std::path::PathBuf;

/// Maximum complete request bytes, including leading/trailing whitespace.
pub const MAX_REQUEST_BYTES: usize = 8 * 1024 * 1024;

/// Bounded transport failures, containing no user-supplied JSON or native path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RequestDecodeError {
    /// Byte limit failed before parsing.
    TooLarge,
    /// Invalid JSON, shape, fields, duplicate keys, UTF-8 or trailing data.
    InvalidDocument {
        /// One-based parser line, or zero when unavailable.
        line: usize,
        /// One-based parser column, or zero when unavailable.
        column: usize,
        /// Structured, payload-free reason owned by core vocabulary.
        reason: eml_core::catalog::RequestDocumentReason,
    },
    /// Unsupported version for the current protocol.
    UnsupportedProtocol,
    /// Native encoding must match the executing host.
    WrongEncoding {
        /// Explicit input or output expression.
        path: RequestPath,
    },
    /// The native bytes are not canonical padded RFC 4648 Base64.
    InvalidBase64 {
        /// Explicit input or output expression.
        path: RequestPath,
    },
    /// Windows UTF-16LE requires complete two-byte units.
    OddUtf16Bytes {
        /// Explicit input or output expression.
        path: RequestPath,
    },
    /// A core-native resource/representation rule rejected the decoded request.
    InvalidRequest(RequestPathError),
}
impl std::fmt::Display for RequestDecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooLarge => write!(f, "Request exceeds {MAX_REQUEST_BYTES} bytes"),
            Self::InvalidDocument {
                line,
                column,
                reason,
            } => f.write_str(&eml_core::catalog::request_document_error(
                *line, *column, reason,
            )),
            Self::UnsupportedProtocol => {
                write!(f, "Request must use protocol {}", crate::PROTOCOL_VERSION)
            }
            Self::WrongEncoding { path } => {
                write!(f, "{path}: native encoding differs from host")
            }
            Self::InvalidBase64 { path } => write!(f, "{path}: invalid canonical Base64"),
            Self::OddUtf16Bytes { path } => write!(f, "{path}: incomplete UTF-16LE unit"),
            Self::InvalidRequest(error) => std::fmt::Display::fmt(error, f),
        }
    }
}
impl std::error::Error for RequestDecodeError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RequestDocument {
    protocol: u64,
    paths: Vec<Object<NativePathRecord>>,
    // deserialize_with makes omission an error even though explicit null is
    // supported. A plain Option would silently accept a missing required field.
    #[serde(deserialize_with = "required_output")]
    output_directory: Option<Object<NativePathRecord>>,
    check: bool,
}

fn required_output<'de, D: Deserializer<'de>>(
    value: D,
) -> Result<Option<Object<NativePathRecord>>, D::Error> {
    Option::deserialize(value)
}

// Serde's derived structs also accept positional sequences. Protocol objects
// must be maps; retain derived field validation behind this map-only boundary.
struct Object<T>(T);
impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(value: D) -> Result<Self, D::Error> {
        struct MapVisitor<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for MapVisitor<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<M: serde::de::MapAccess<'de>>(
                self,
                map: M,
            ) -> Result<Self::Value, M::Error> {
                T::deserialize(serde::de::value::MapAccessDeserializer::new(map)).map(Object)
            }
        }
        value.deserialize_map(MapVisitor(std::marker::PhantomData))
    }
}

fn unsupported_unicode_encoding(bytes: &[u8]) -> Option<eml_core::catalog::RequestDocumentReason> {
    use eml_core::catalog::RequestDocumentReason::{Utf16, Utf32};

    // UTF-32LE's BOM begins with the entire UTF-16LE BOM.
    if bytes.starts_with(b"\xff\xfe\x00\x00")
        || bytes.starts_with(b"\x00\x00\xfe\xff")
        || encoded_object_prefix::<4>(bytes, true)
        || encoded_object_prefix::<4>(bytes, false)
    {
        Some(Utf32)
    } else if bytes.starts_with(b"\xff\xfe")
        || bytes.starts_with(b"\xfe\xff")
        || encoded_object_prefix::<2>(bytes, true)
        || encoded_object_prefix::<2>(bytes, false)
    {
        Some(Utf16)
    } else {
        None
    }
}

fn encoded_object_prefix<const WIDTH: usize>(bytes: &[u8], little_endian: bool) -> bool {
    let low = if little_endian { 0 } else { WIDTH - 1 };
    for unit in bytes.as_chunks::<WIDTH>().0 {
        if unit[..low]
            .iter()
            .chain(&unit[low + 1..])
            .any(|&byte| byte != 0)
        {
            return false;
        }
        match unit[low] {
            b' ' | b'\t' | b'\r' | b'\n' => {}
            b'{' => return true,
            _ => return false,
        }
    }
    false
}

/// Decode one complete protocol-4 request and apply pure core path limits.
///
/// This consumes a bounded buffer whose EOF has already been established by the
/// caller. It does not read stdin, install signals, resolve paths, bind output or
/// emit events. The eventual reader must separately implement interruptible EOF
/// waiting; a successful decode cannot establish that lifecycle property.
pub fn decode_request(
    bytes: &[u8],
    working_directory: PathBuf,
) -> Result<RunRequest, RequestDecodeError> {
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err(RequestDecodeError::TooLarge);
    }
    if let Some(reason) = unsupported_unicode_encoding(bytes) {
        return Err(RequestDecodeError::InvalidDocument {
            line: 1,
            column: 1,
            reason,
        });
    }
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    let mut deserializer = serde_json::Deserializer::from_slice(bytes);
    let Object(document): Object<RequestDocument> =
        serde_path_to_error::deserialize(&mut deserializer).map_err(|error| {
            let path = error.path().clone();
            invalid_document(error.into_inner(), Some(&path))
        })?;
    deserializer
        .end()
        .map_err(|error| invalid_document(error, None))?;
    if document.protocol != u64::from(crate::PROTOCOL_VERSION) {
        return Err(RequestDecodeError::UnsupportedProtocol);
    }
    let request = RunRequest {
        paths: document
            .paths
            .into_iter()
            .enumerate()
            .map(|(index, Object(path))| path.decode(RequestPath::Input(index)))
            .collect::<Result<_, _>>()?,
        working_directory,
        output: match document.output_directory {
            None => OutputLocation::BesideSource,
            Some(Object(path)) => {
                OutputLocation::Directory(path.decode(RequestPath::OutputDirectory)?)
            }
        },
        mode: if document.check {
            RunMode::Check
        } else {
            RunMode::Create
        },
    };
    request
        .validate_path_limits()
        .map_err(RequestDecodeError::InvalidRequest)?;
    Ok(request)
}

fn invalid_document(
    error: serde_json::Error,
    path: Option<&serde_path_to_error::Path>,
) -> RequestDecodeError {
    RequestDecodeError::InvalidDocument {
        line: error.line(),
        column: error.column(),
        reason: document_reason(&error, path),
    }
}

fn schema_field(path: &str) -> Option<&'static str> {
    let field = path.split(['.', '[']).rfind(|part| !part.is_empty())?;
    [
        "check",
        "protocol",
        "paths",
        "output_directory",
        "base64",
        "encoding",
    ]
    .into_iter()
    .find(|declared| *declared == field)
}

fn document_reason(
    error: &serde_json::Error,
    path: Option<&serde_path_to_error::Path>,
) -> eml_core::catalog::RequestDocumentReason {
    use eml_core::catalog::RequestDocumentReason as Reason;
    let text = error.to_string();
    let message = text
        .rsplit_once(" at line ")
        .map_or(text.as_str(), |(message, _)| message);
    if let Some(field) = message
        .strip_prefix("unknown field `")
        .and_then(|s| s.rsplit_once("`, expected").map(|(field, _)| field))
    {
        return Reason::unknown_field(field);
    }
    if let Some(field) = message
        .strip_prefix("duplicate field `")
        .and_then(|s| s.strip_suffix('`'))
    {
        return Reason::duplicate_field(field);
    }
    if let Some(field) = message
        .strip_prefix("missing field `")
        .and_then(|name| name.strip_suffix('`'))
        && let Some(field) = schema_field(field)
    {
        return Reason::MissingField(field);
    }
    if message.starts_with("trailing characters") {
        return Reason::TrailingCharacters;
    }
    match error.classify() {
        serde_json::error::Category::Eof => Reason::EndOfDocument,
        serde_json::error::Category::Data => {
            use serde_path_to_error::Segment;
            let Some(path) = path else {
                return Reason::Type;
            };
            let mut segments = path.iter();
            if let (Some(Segment::Map { key }), Some(Segment::Seq { index }), None) =
                (segments.next(), segments.next(), segments.next())
                && key == "paths"
            {
                return Reason::InputPathType(*index);
            }
            schema_field(&path.to_string()).map_or(Reason::Type, Reason::FieldType)
        }
        _ => Reason::Syntax,
    }
}
