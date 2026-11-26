use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::{BufRead, Write};

/// The Debug Adapter Protocol's framing: each message is `Content-Length: N`, a blank line, and N
/// bytes of JSON.
pub struct Codec;

/// Why a message could not be read or written.
#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    /// The stream failed.
    #[error("the stream failed: {0}")]
    Io(#[from] std::io::Error),
    /// A header block names no length.
    #[error("a message has no Content-Length")]
    NoLength,
    /// A message is longer than the codec takes.
    #[error("a message of {length} bytes is past the {max} the protocol takes")]
    TooLong {
        /// Its length.
        length: usize,
        /// The most taken.
        max: usize,
    },
    /// A message's JSON does not read as one of the protocol's.
    #[error("a message does not read: {0}")]
    Json(#[from] serde_json::Error),
}

impl Codec {
    /// The header naming a message's length.
    pub const CODEC_LENGTH_HEADER: &'static str = "Content-Length";
    /// The longest message taken, in bytes.
    pub const CODEC_MAX_BYTES: usize = 64 * 1024 * 1024;

    /// Read one message's bytes.
    ///
    /// # Returns
    ///
    /// The message's JSON bytes, or `None` once the stream has ended.
    ///
    /// # Errors
    ///
    /// [`CodecError`] when the stream fails or the headers do not read.
    pub fn read_frame(reader: &mut dyn BufRead) -> Result<Option<Vec<u8>>, CodecError> {
        let mut length = None;
        let mut is_any_header = false;
        loop {
            let mut header = String::new();
            if reader.read_line(&mut header)? == 0 {
                return if is_any_header {
                    Err(CodecError::NoLength)
                } else {
                    Ok(None)
                };
            }
            let header = header.trim_end_matches(['\r', '\n']);
            if header.is_empty() {
                if is_any_header {
                    break;
                }
                continue;
            }
            is_any_header = true;
            if let Some((name, value)) = header.split_once(':')
                && name.trim().eq_ignore_ascii_case(Codec::CODEC_LENGTH_HEADER)
            {
                length = value.trim().parse::<usize>().ok();
            }
        }
        let length = length.ok_or(CodecError::NoLength)?;
        if length > Codec::CODEC_MAX_BYTES {
            return Err(CodecError::TooLong {
                length,
                max: Codec::CODEC_MAX_BYTES,
            });
        }
        let mut list_bytes = vec![0; length];
        reader.read_exact(&mut list_bytes)?;
        Ok(Some(list_bytes))
    }

    /// Read one message as a type.
    ///
    /// # Returns
    ///
    /// The message, or `None` once the stream has ended.
    ///
    /// # Errors
    ///
    /// [`CodecError`] when the stream fails or the message does not read as the type.
    pub fn read<T: DeserializeOwned>(reader: &mut dyn BufRead) -> Result<Option<T>, CodecError> {
        match Codec::read_frame(reader)? {
            Some(list_bytes) => Ok(Some(serde_json::from_slice(&list_bytes)?)),
            None => Ok(None),
        }
    }

    /// Write one message and flush it.
    ///
    /// # Errors
    ///
    /// [`CodecError`] when the stream fails.
    pub fn write<T: Serialize>(writer: &mut dyn Write, message: &T) -> Result<(), CodecError> {
        let list_bytes = serde_json::to_vec(message)?;
        write!(
            writer,
            "{}: {}\r\n\r\n",
            Codec::CODEC_LENGTH_HEADER,
            list_bytes.len()
        )?;
        writer.write_all(&list_bytes)?;
        writer.flush()?;
        Ok(())
    }
}
