//! Bounded decoding for inspected MIME leaf payloads.
use crate::{PREPARATION_CHUNK_BYTES, PreparationError, RunControl};
use base64::{Engine, engine::general_purpose::STANDARD};

/// Returns false when decoding is unavailable. Callers discard any emitted prefix in that case.
pub(crate) fn decode(
    payload: &[u8],
    encoding: &str,
    control: &RunControl,
    mut emit: impl FnMut(&[u8]),
) -> Result<bool, PreparationError> {
    control.checkpoint()?;
    match encoding {
        "" | "7bit" | "8bit" | "binary" => {
            for block in payload.chunks(PREPARATION_CHUNK_BYTES) {
                control.checkpoint()?;
                emit(block);
            }
            Ok(true)
        }
        "base64" => base64(payload, control, emit),
        "quoted-printable" => quoted_printable(payload, control, emit),
        _ => Ok(false),
    }
}

fn base64(
    payload: &[u8],
    control: &RunControl,
    mut emit: impl FnMut(&[u8]),
) -> Result<bool, PreparationError> {
    let mut encoded = Vec::with_capacity(PREPARATION_CHUNK_BYTES);
    let mut decoded = vec![0; PREPARATION_CHUNK_BYTES];
    let mut ended = false;
    for block in payload.chunks(PREPARATION_CHUNK_BYTES) {
        control.checkpoint()?;
        for &byte in block {
            if matches!(byte, b' ' | b'\t' | b'\r' | b'\n') {
                continue;
            }
            if ended {
                return Ok(false);
            }
            encoded.push(byte);
            if encoded.len() == PREPARATION_CHUNK_BYTES {
                let Ok(length) = STANDARD.decode_slice(&encoded, &mut decoded) else {
                    return Ok(false);
                };
                emit(&decoded[..length]);
                ended = byte == b'=';
                encoded.clear();
            }
        }
    }
    if !encoded.is_empty() {
        let Ok(length) = STANDARD.decode_slice(&encoded, &mut decoded) else {
            return Ok(false);
        };
        emit(&decoded[..length]);
    }
    Ok(true)
}

fn quoted_printable(
    payload: &[u8],
    control: &RunControl,
    mut emit: impl FnMut(&[u8]),
) -> Result<bool, PreparationError> {
    let mut decoded = Vec::with_capacity(PREPARATION_CHUNK_BYTES);
    let mut offset = 0;
    let mut next_checkpoint = 0;
    while offset < payload.len() {
        if offset >= next_checkpoint {
            control.checkpoint()?;
            next_checkpoint = offset + PREPARATION_CHUNK_BYTES;
        }
        match &payload[offset..] {
            [b'=', b'\r', b'\n', ..] => offset += 3,
            [b'=', b'\r' | b'\n', ..] => offset += 2,
            [b'=', high, low, ..] => {
                let (Some(high), Some(low)) = (hex(*high), hex(*low)) else {
                    return Ok(false);
                };
                decoded.push(high * 16 + low);
                offset += 3;
            }
            [b'=', ..] => return Ok(false),
            [b' ' | b'\t', ..] => {
                // Literal whitespace at the end of an encoded line is transport padding.
                let start = offset;
                while matches!(payload.get(offset), Some(b' ' | b'\t')) {
                    offset += 1;
                    if offset == next_checkpoint {
                        control.checkpoint()?;
                        next_checkpoint += PREPARATION_CHUNK_BYTES;
                    }
                }
                if payload
                    .get(offset)
                    .is_some_and(|byte| !matches!(byte, b'\r' | b'\n'))
                {
                    emit(&decoded);
                    decoded.clear();
                    for block in payload[start..offset].chunks(PREPARATION_CHUNK_BYTES) {
                        control.checkpoint()?;
                        emit(block);
                    }
                }
            }
            [byte, ..] => {
                decoded.push(*byte);
                offset += 1;
            }
            [] => break,
        }
        if decoded.len() == PREPARATION_CHUNK_BYTES {
            emit(&decoded);
            decoded.clear();
        }
    }
    emit(&decoded);
    Ok(true)
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mime_base64_ignores_line_folding_but_rejects_data_after_padding() {
        let control = RunControl::default();
        let mut bytes = Vec::new();
        assert!(
            decode(b"YQ\r\n== \t", "base64", &control, |chunk| bytes
                .extend_from_slice(chunk))
            .unwrap()
        );
        assert_eq!(bytes, b"a");
        let mut encoded = vec![b'A'; PREPARATION_CHUNK_BYTES];
        encoded[PREPARATION_CHUNK_BYTES - 2..].copy_from_slice(b"==");
        encoded.extend(b"\r\nYQ==");
        assert!(!decode(&encoded, "base64", &control, |_| {}).unwrap());
    }

    #[test]
    fn quoted_printable_distinguishes_soft_breaks_and_transport_padding() {
        let control = RunControl::default();
        let mut bytes = Vec::new();
        assert!(
            decode(
                b"a=00=\r\nb\t \r\nc =20",
                "quoted-printable",
                &control,
                |chunk| {
                    bytes.extend_from_slice(chunk);
                }
            )
            .unwrap()
        );
        assert_eq!(bytes, b"a\0b\r\nc  ");
        assert!(!decode(b"a=b", "quoted-printable", &control, |_| {}).unwrap());
    }
}
