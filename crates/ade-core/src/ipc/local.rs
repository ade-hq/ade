//! The local endpoint uses a length and type prefix over the platform byte stream. The remote
//! endpoint's iroh stream (§4.8) uses the same framing.

use std::io;

use ade_platform::IpcStream;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{Carrier, Fault, Receive};

pub(crate) struct Local<S = Box<dyn IpcStream>> {
    stream: S,
    header: [u8; 5],
    header_read: usize,
    body: Vec<u8>,
    body_read: usize,
}

impl<S: AsyncRead + AsyncWrite + Send + Unpin> Local<S> {
    pub(crate) fn new(stream: S) -> Self {
        Self {
            stream,
            header: [0; 5],
            header_read: 0,
            body: Vec::new(),
            body_read: 0,
        }
    }

    pub(crate) fn get_mut(&mut self) -> &mut S {
        &mut self.stream
    }

    async fn read_frame(&mut self, limit: u64) -> io::Result<Receive> {
        // read() is cancellation safe. Keep progress here so an outbound
        // wakeup can interrupt receive without losing a partial prefix/body.
        while self.header_read < self.header.len() {
            let count = self
                .stream
                .read(&mut self.header[self.header_read..])
                .await?;
            if count == 0 {
                return Ok(Receive::End);
            }
            self.header_read += count;
            if self.header_read == 4
                && let Some(fault) = self.check_length(limit)
            {
                return Ok(Receive::Fault(fault));
            }
        }
        if let Some(fault) = self.check_length(limit) {
            return Ok(Receive::Fault(fault));
        }
        match self.header[4] {
            0 => {}
            1 => return Ok(Receive::Fault(Fault::BadFrame("client_binary"))),
            _ => return Ok(Receive::Fault(Fault::BadFrame("type"))),
        }
        while self.body_read < self.body.len() {
            let count = self.stream.read(&mut self.body[self.body_read..]).await?;
            if count == 0 {
                return Ok(Receive::End);
            }
            self.body_read += count;
        }
        self.header_read = 0;
        self.body_read = 0;
        let body = std::mem::take(&mut self.body);
        Ok(match String::from_utf8(body) {
            Ok(text) => Receive::Text(text),
            Err(_) => Receive::Fault(Fault::BadFrame("utf8")),
        })
    }

    async fn write_frame(&mut self, kind: u8, data: &[u8]) -> io::Result<()> {
        let length = u32::try_from(data.len() + 1).map_err(io::Error::other)?;
        let mut header = [0; 5];
        header[..4].copy_from_slice(&length.to_be_bytes());
        header[4] = kind;
        self.stream.write_all(&header).await?;
        self.stream.write_all(data).await?;
        self.stream.flush().await
    }

    fn check_length(&mut self, limit: u64) -> Option<Fault> {
        let length = u32::from_be_bytes(self.header[..4].try_into().expect("length prefix"));
        let Some(payload) = length.checked_sub(1) else {
            return Some(Fault::BadFrame("type"));
        };
        if u64::from(payload) > limit {
            return Some(Fault::FrameTooLarge(limit));
        }
        self.body.resize(payload as usize, 0);
        None
    }
}

impl<S: AsyncRead + AsyncWrite + Send + Unpin> Carrier for Local<S> {
    async fn receive(&mut self, limit: u64) -> Receive {
        self.read_frame(limit).await.unwrap_or(Receive::End)
    }

    async fn send(&mut self, text: &str) -> io::Result<()> {
        self.write_frame(0, text.as_bytes()).await
    }

    async fn send_binary(&mut self, data: &[u8]) -> io::Result<()> {
        self.write_frame(1, data).await
    }

    async fn close(&mut self, fault: Fault) {
        let _ = self.send(&fault.bye()).await;
        let _ = self.stream.shutdown().await;
    }
}
