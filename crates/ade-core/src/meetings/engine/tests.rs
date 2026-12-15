use std::{
    io::{self, Cursor, Read},
    thread::{self, ThreadId},
    time::Duration,
};

use flate2::{Compression, write::GzEncoder};
use tokio::{sync::watch, time::Instant};

use super::{Job, unpack};

struct WorkerOnlyArchive {
    bytes: Cursor<Vec<u8>>,
    runtime: ThreadId,
}

impl Read for WorkerOnlyArchive {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        assert_ne!(thread::current().id(), self.runtime);
        self.bytes.read(buffer)
    }
}

#[tokio::test]
async fn engine_archive_is_unpacked_off_the_runtime_thread() {
    let output = tempfile::tempdir().unwrap();
    let payload = b"Whisper fixture";
    let mut header = tar::Header::new_gnu();
    header.set_size(payload.len() as u64);
    header.set_mode(0o600);
    header.set_cksum();
    let mut archive = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    archive
        .append_data(&mut header, "whisper-cli", payload.as_slice())
        .unwrap();
    let archive = archive.into_inner().unwrap().finish().unwrap();
    let input = WorkerOnlyArchive {
        bytes: Cursor::new(archive),
        runtime: thread::current().id(),
    };
    let (_cancel, signal) = watch::channel(false);
    let job = Job::new(signal, Instant::now() + Duration::from_secs(45));

    unpack(input, output.path().to_owned(), job).await.unwrap();

    assert_eq!(
        std::fs::read(output.path().join("whisper-cli")).unwrap(),
        payload
    );
}
