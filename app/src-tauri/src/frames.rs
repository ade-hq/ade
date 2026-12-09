//! The local endpoint's framing (core-ipc.md 2.2), as far as the bridge needs it: whole frames
//! from the core become channel messages, and request bodies from the webview become frames.
//! Neither side's JSON is parsed here.

use std::io;

use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt};

/// Type byte of a JSON text frame.
pub const TEXT: u8 = 0x00;
/// Type byte of the bridge's last channel message; nothing follows it.
pub const END: u8 = 0xFF;

/// The longest frame (type byte and payload) the bridge takes from the core. The bridge does not
/// read `welcome`, so it bounds a frame by the core's whole outbound budget
/// (`max_outbound_bytes`, 16 MiB, core-ipc.md 2.4) plus the type byte, not by `max_frame_bytes`.
pub const MAX_FRAME: u32 = 16 * 1024 * 1024 + 1;

/// Reads one frame and returns its type byte followed by its payload: exactly one channel
/// message. `Ok(None)` when the stream ends between two frames.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut prefix = [0; 4];
    let mut filled = 0;
    while filled < prefix.len() {
        let count = reader.read(&mut prefix[filled..]).await?;
        if count == 0 {
            return if filled == 0 {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the core closed the connection inside a frame",
                ))
            };
        }
        filled += count;
    }
    let length = u32::from_be_bytes(prefix);
    if length == 0 || length > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("frame length {length} is outside 1..={MAX_FRAME}"),
        ));
    }
    let mut frame = vec![0; length as usize];
    reader.read_exact(&mut frame).await?;
    Ok(Some(frame))
}

/// The socket frame for one request body: the body is type byte 0x00 and one JSON frame, and the
/// bridge puts the length prefix in front of it.
pub fn request_frame(body: &[u8]) -> Result<Vec<u8>, &'static str> {
    if body.first() != Some(&TEXT) {
        return Err("a request body is type byte 0x00 followed by one JSON frame");
    }
    let length = u32::try_from(body.len())
        .ok()
        .filter(|length| *length <= MAX_FRAME)
        .ok_or("the request body is longer than a frame may be")?;
    let mut frame = Vec::with_capacity(body.len() + 4);
    frame.extend_from_slice(&length.to_be_bytes());
    frame.extend_from_slice(body);
    Ok(frame)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// The core closed the connection between frames.
    Eof,
    /// The socket failed, or the core broke the framing.
    Error,
}

/// The last channel message: 0xFF followed by `{"reason", "detail"}` in UTF-8 JSON.
pub fn end_message(reason: EndReason, detail: Option<&str>) -> Vec<u8> {
    #[derive(Serialize)]
    struct End<'a> {
        reason: EndReason,
        detail: Option<&'a str>,
    }
    let mut message = vec![END];
    serde_json::to_writer(&mut message, &End { reason, detail })
        .expect("an end message always serializes");
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
        let mut bytes = u32::try_from(payload.len() + 1)
            .unwrap()
            .to_be_bytes()
            .to_vec();
        bytes.push(kind);
        bytes.extend_from_slice(payload);
        bytes
    }

    #[tokio::test]
    async fn frames_become_type_byte_and_payload_in_order() {
        let mut stream = frame(0x00, br#"{"t":"welcome"}"#);
        stream.extend(frame(0x01, &[1, 0, 0, 0, 9]));
        let mut reader = stream.as_slice();
        assert_eq!(
            read_frame(&mut reader).await.unwrap().unwrap(),
            [&[0x00][..], br#"{"t":"welcome"}"#].concat()
        );
        assert_eq!(
            read_frame(&mut reader).await.unwrap().unwrap(),
            vec![0x01, 1, 0, 0, 0, 9]
        );
        assert_eq!(read_frame(&mut reader).await.unwrap(), None);
    }

    #[tokio::test]
    async fn a_stream_cut_inside_a_frame_is_an_error() {
        let whole = frame(0x00, b"{}");
        for cut in [1, 4, whole.len() - 1] {
            let mut reader = &whole[..cut];
            let error = read_frame(&mut reader).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof, "cut at {cut}");
        }
    }

    #[tokio::test]
    async fn empty_and_oversized_lengths_are_refused() {
        for length in [0, MAX_FRAME + 1, u32::MAX] {
            let prefix = length.to_be_bytes();
            let mut reader = &prefix[..];
            let error = read_frame(&mut reader).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "length {length}");
        }
    }

    #[test]
    fn a_request_body_gets_its_length_prefix() {
        let body = [&[TEXT][..], br#"{"t":"hello"}"#].concat();
        let framed = request_frame(&body).unwrap();
        assert_eq!(
            framed[..4],
            u32::try_from(body.len()).unwrap().to_be_bytes()
        );
        assert_eq!(framed[4..], body[..]);
    }

    #[test]
    fn a_request_body_must_be_a_json_text_frame() {
        assert!(request_frame(&[]).is_err());
        assert!(request_frame(&[0x01, 0, 0]).is_err());
        assert!(request_frame(&[END]).is_err());
    }

    #[test]
    fn the_end_message_is_0xff_and_json() {
        let eof = end_message(EndReason::Eof, None);
        assert_eq!(eof[0], END);
        assert_eq!(&eof[1..], br#"{"reason":"eof","detail":null}"#);
        let error = end_message(EndReason::Error, Some("broken pipe"));
        assert_eq!(&error[1..], br#"{"reason":"error","detail":"broken pipe"}"#);
    }
}
