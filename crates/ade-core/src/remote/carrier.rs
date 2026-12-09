//! The iroh carrier (core IPC §2.1, addendum 2 of ADE-43): one bidirectional QUIC stream per
//! connection, opened by the phone, with the local endpoint's framing of §2.2 and its limits.

use std::io;

use iroh::endpoint::{Connection, RecvStream, SendStream, VarInt};
use tokio::io::Join;

use crate::ipc::{Carrier, Fault, Local, Receive};

pub(super) struct Stream {
    frames: Local<Join<RecvStream, SendStream>>,
    connection: Connection,
    /// The QUIC application close code the connection ends with; 0 until the core closes it for
    /// a fault.
    code: u16,
}

impl Stream {
    pub(super) fn new(connection: Connection, send: SendStream, recv: RecvStream) -> Self {
        Self {
            frames: Local::new(tokio::io::join(recv, send)),
            connection,
            code: 0,
        }
    }
}

impl Carrier for Stream {
    async fn receive(&mut self, limit: u64) -> Receive {
        self.frames.receive(limit).await
    }

    async fn send(&mut self, text: &str) -> io::Result<()> {
        self.frames.send(text).await
    }

    async fn send_binary(&mut self, data: &[u8]) -> io::Result<()> {
        self.frames.send_binary(data).await
    }

    /// `bye`, the end of the stream, then the connection's close once the phone has the bye. The
    /// caller bounds the wait; dropping the carrier closes the connection with the same code.
    async fn close(&mut self, fault: Fault) {
        self.code = fault.close_code();
        self.frames.close(fault).await;
        let _ = self.frames.get_mut().writer().stopped().await;
        self.connection.close(VarInt::from(self.code), b"");
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.connection.close(VarInt::from(self.code), b"");
    }
}
