use crate::{ClientMessage, ServerMessage, MAX_CLIENT_MESSAGE_BYTES};

#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("message of {0} bytes exceeds the {MAX_CLIENT_MESSAGE_BYTES}-byte limit")]
    TooLarge(usize),
    #[error("malformed MessagePack frame: {0}")]
    Malformed(#[from] rmp_serde::decode::Error),
}

#[derive(Debug, thiserror::Error)]
#[error("failed to encode message: {0}")]
pub struct EncodeError(#[from] rmp_serde::encode::Error);

/// Decode a client→server frame, enforcing the message size cap first.
pub fn decode_client(bytes: &[u8]) -> Result<ClientMessage, DecodeError> {
    if bytes.len() > MAX_CLIENT_MESSAGE_BYTES {
        return Err(DecodeError::TooLarge(bytes.len()));
    }
    Ok(rmp_serde::from_slice(bytes)?)
}

/// Decode a server→client frame (used by tests and tools).
pub fn decode_server(bytes: &[u8]) -> Result<ServerMessage, DecodeError> {
    Ok(rmp_serde::from_slice(bytes)?)
}

/// Encode as a MessagePack map with string keys.
pub fn encode_server(msg: &ServerMessage) -> Result<Vec<u8>, EncodeError> {
    Ok(rmp_serde::to_vec_named(msg)?)
}

pub fn encode_client(msg: &ClientMessage) -> Result<Vec<u8>, EncodeError> {
    Ok(rmp_serde::to_vec_named(msg)?)
}
