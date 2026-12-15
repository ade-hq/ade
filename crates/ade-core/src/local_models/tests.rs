use std::{
    fs,
    path::{Path, PathBuf},
};

use ade_platform::{
    BootId, CpuCounters, MachineCounters, PlatformError, ProcessSample, ProcessTicks, RecordedTree,
    fixture_fs::{deny_reading, set_file_mode},
};

use super::*;

const AVAILABLE: u64 = 1024 * 1024 * 1024;

struct Disk {
    blocked: PathBuf,
}

impl MachineLoadSource for Disk {
    fn read(&self, path: &Path) -> Result<MachineCounters, PlatformError> {
        if path.starts_with(&self.blocked) {
            return Err(PlatformError::Io {
                op: "read fixture filesystem",
                source: std::io::ErrorKind::PermissionDenied.into(),
            });
        }
        Ok(MachineCounters {
            cpu: CpuCounters { total: 0, idle: 0 },
            ram_used_bytes: 0,
            ram_total_bytes: 0,
            disk_available_bytes: AVAILABLE,
            disk_total_bytes: AVAILABLE,
            load_1m_hundredths: 0,
        })
    }

    fn read_processes(
        &self,
        _: &BootId,
        _: &[RecordedTree],
        _: Option<&ProcessTicks>,
    ) -> Result<ProcessSample, PlatformError> {
        unreachable!("the disk preflight only reads filesystem counters")
    }
}

#[tokio::test]
async fn unreadable_ollama_store_uses_its_mount_point_for_disk_preflight() {
    if host_os() != HostOs::Linux {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let private = temp.path().join("ollama");
    let store = private.join(".ollama/models");
    fs::create_dir_all(&store).unwrap();
    assert!(deny_reading(&private).unwrap());
    let disk = Arc::new(Disk {
        blocked: private.clone(),
    });
    let work = Work {
        kind: JobKind::Pull,
        tag: CATALOGUE[0].tag.clone(),
        catalogue: Some(&CATALOGUE[0]),
        model_store: Some(store),
        prompt: String::new(),
    };
    let result = work
        .disk_available(&Ollama::new(ENDPOINT.into()), &[], disk)
        .await;
    set_file_mode(&private, 0o700).unwrap();
    assert_eq!(result.map_err(|_| "filesystem unreadable"), Ok(AVAILABLE));
}
