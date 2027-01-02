use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use ade_platform::{
    BootId, CpuCounters, HostOs, MachineCounters, PlatformError, ProcessSample, ProcessTicks,
    RecordedTree,
    fixture_fs::{deny_reading, link_directory, set_file_mode},
    host_os,
};

use super::*;
use ollama::tests::{Exchange, fake, reply};

const AVAILABLE: u64 = 1024 * 1024 * 1024;
const EMPTY: &str = r#"{"models":[]}"#;
const INSTALLED: &str =
    r#"{"models":[{"name":"smollm2:135m","size":270898672,"digest":"unexpected-digest"}]}"#;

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
        ade_platform::fixture_fs::left_out(
            "the native Ollama fixture needs Linux mount and path semantics",
        );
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

fn fixture_registry(ollama: Ollama) -> Registry {
    let registry = Registry {
        ollama,
        ..Registry::default()
    };
    registry.lock().runtime = RuntimeState::Unchecked;
    registry
}

#[test]
fn catalogue_compares_single_memory_pools_and_keeps_unknown_readings() {
    use crate::wire::local_models::MemoryFit;
    use ade_platform::GpuMemory;

    let registry = Registry::default();
    let fit = || {
        registry
            .view()
            .catalogue
            .into_iter()
            .find(|model| model.tag == "qwen3:4b")
            .unwrap()
            .fit
    };
    const GIB: u64 = 1024 * 1024 * 1024;
    assert_eq!(fit(), MemoryFit::Unknown);
    registry.lock().memory = InferenceMemory {
        ram_available_bytes: Some(3 * GIB),
        gpus: vec![GpuMemory {
            total_bytes: 6 * GIB,
            available_bytes: 3 * GIB,
        }],
    };
    assert_eq!(fit(), MemoryFit::Insufficient);
    registry.lock().memory.gpus[0].available_bytes = 5 * GIB;
    assert_eq!(fit(), MemoryFit::Fits);
}

#[test]
fn reviewed_fit_checks_each_card_and_accepts_an_alternative() {
    use crate::wire::local_models::MemoryFit::{Fits, Insufficient, Tight, Unknown};
    use ade_platform::GpuMemory;

    const GIB: u64 = 1024 * 1024 * 1024;
    const MIB: u64 = 1024 * 1024;
    const RX_TOTAL: u64 = 25_753_026_560;
    const RX_FREE: u64 = 25_556_414_464;
    const RX_DESKTOP_FREE: u64 = 22_979_166_208;
    let registry = Registry::default();
    for (cards, expected) in [
        (vec![], Unknown),
        (vec![(RX_TOTAL, RX_FREE)], Insufficient),
        (vec![(RX_TOTAL, RX_TOTAL); 2], Fits),
        (
            vec![(RX_TOTAL, RX_FREE), (RX_TOTAL, RX_DESKTOP_FREE)],
            Tight,
        ),
        (
            vec![(RX_TOTAL, 18 * GIB), (RX_TOTAL, RX_FREE)],
            Insufficient,
        ),
        (
            vec![(16 * GIB, 16 * GIB), (32 * GIB, 32 * GIB)],
            Insufficient,
        ),
        (vec![(48 * GIB, 43 * GIB)], Tight),
        (vec![(48 * GIB, 48 * GIB)], Fits),
        (vec![(46_068 * MIB, 45_466 * MIB)], Tight),
        (vec![(44 * GIB, 44 * GIB)], Insufficient),
    ] {
        registry.lock().memory = InferenceMemory {
            ram_available_bytes: Some(128 * GIB),
            gpus: cards
                .into_iter()
                .map(|(total_bytes, available_bytes)| GpuMemory {
                    total_bytes,
                    available_bytes,
                })
                .collect(),
        };
        assert_eq!(registry.view().reviewed_fit["Qwen4-35B-A3B"].fit, expected);
    }

    registry.lock().memory.gpus = vec![GpuMemory {
        total_bytes: RX_TOTAL,
        available_bytes: RX_FREE,
    }];
    let snapshot = registry.view();
    assert_eq!(snapshot.reviewed_fit["Qwen3.8-27B"].fit, Fits);
    assert_eq!(
        snapshot.reviewed_fit["Qwen4-35B-A3B"].placements,
        [Insufficient, Insufficient]
    );

    registry.lock().memory.gpus = vec![GpuMemory {
        total_bytes: 32_607 * MIB,
        available_bytes: 32_000 * MIB,
    }];
    assert_eq!(
        registry.view().reviewed_fit["Qwen-AgentWorld-35B-A3B"].fit,
        Fits
    );
}

#[test]
fn the_page_and_a_vllm_start_agree_on_every_vllm_model() {
    use crate::{
        runtime_packages::vllm::memory::{CacheShape, launch_share, required_free},
        wire::local_models::{
            FitProfile,
            MemoryFit::{Insufficient, Unknown},
        },
    };
    use ade_platform::{CardDriver, GpuMemory};

    const GIB: u64 = 1024 * 1024 * 1024;
    const CONFIGS: [(&str, &[u8]); 3] = [
        (
            "Apriel-Agent-26B-A4B-Preview",
            include_bytes!("../../tests/fixtures/vllm/apriel-agent-26b-a4b-preview-config.json"),
        ),
        (
            "gpt-oss-20b",
            include_bytes!("../../tests/fixtures/vllm/gpt-oss-20b-config.json"),
        ),
        (
            "gpt-oss-120b",
            include_bytes!("../../tests/fixtures/vllm/gpt-oss-120b-config.json"),
        ),
    ];
    let card = |id: &str, total_bytes, available_bytes, may_have_screen| CardMemory {
        id: id.into(),
        driver: CardDriver::Amdgpu,
        memory: Some(GpuMemory {
            total_bytes,
            available_bytes,
        }),
        may_have_screen,
    };
    let registry = Registry::default();
    let placement = |name: &str| registry.view().reviewed_fit[name].placements[0];
    let served: Vec<_> = reviewed::CATALOGUE
        .models
        .iter()
        .filter(|model| model.engine.as_deref() == Some("vLLM"))
        .collect();
    assert_eq!(served.len(), CONFIGS.len());
    for (model, (name, config)) in served.iter().zip(CONFIGS) {
        assert_eq!(model.name, name);
        let memory = reviewed::vllm_memory(model).unwrap();
        assert_eq!(memory.cache, CacheShape::from_config(config).unwrap());
        let needed = memory.needed_per_card(1);
        for may_have_screen in [true, false] {
            let empty = card("one", 96 * GIB, 0, may_have_screen);
            let required = required_free(needed, &empty, 96 * GIB);
            for (free, starts) in [(required, true), (required - 1, false)] {
                let cards = vec![card("one", 96 * GIB, free, may_have_screen)];
                assert_eq!(
                    launch_share(&["one".into()], &cards, needed).is_ok(),
                    starts
                );
                registry.lock().cards = cards;
                assert_eq!(placement(name) != Insufficient, starts, "{name} {free}");
            }
        }

        // Both of two cards have to hold their part.
        let needed = memory.needed_per_card(2);
        let required = required_free(needed, &card("two", 96 * GIB, 0, true), 96 * GIB);
        let pair = [FitProfile::Gpu {
            cards: 2,
            vram_gib: 1,
            split_percent: Vec::new(),
        }];
        for (free, starts) in [(required, true), (required - 1, false)] {
            let cards = [
                card("one", 96 * GIB, 96 * GIB, true),
                card("two", 96 * GIB, free, true),
            ];
            let fit = fit::reviewed(&pair, None, &[], Some((memory, &cards))).fit;
            assert_eq!(fit != Insufficient, starts, "{name} {free}");
        }
    }

    // An empty 16 GB card without a screen is too small for the smallest of them.
    registry.lock().cards = vec![card("one", 16 * GIB, 16 * GIB, false)];
    assert_eq!(placement("gpt-oss-20b"), Insufficient);
    registry.lock().cards[0].memory = None;
    assert_eq!(placement("gpt-oss-20b"), Unknown);
    registry.lock().cards.clear();
    assert_eq!(placement("gpt-oss-20b"), Unknown);
}

#[test]
fn reviewed_catalogue_keeps_shortlist_order_and_complete_weight_pins() {
    use std::collections::HashSet;

    use crate::wire::local_models::FitProfile;

    fn hex(value: &str, length: usize) -> bool {
        value.len() == length
            && value
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    }

    let view = Registry::default().view();
    let models = view.reviewed_catalogue;
    let source_count = serde_json::from_str::<Vec<serde_json::Value>>(reviewed::SOURCE)
        .unwrap()
        .len();
    assert_eq!(
        models.len(),
        source_count,
        "all bundled models pass the licence policy"
    );
    assert_eq!(
        models
            .iter()
            .take(3)
            .map(|model| model.name.as_str())
            .collect::<Vec<_>>(),
        ["Qwen4-35B-A3B", "Qwen3.8-27B", "Inkling-2-Mini"]
    );
    let mut names = HashSet::new();
    for model in &models {
        assert!(names.insert(&model.name), "duplicate model {}", model.name);
        assert!(hex(&model.model.revision, 40));
        assert!(model.context_tokens >= 4096);
        assert!(!model.profiles.is_empty());
        assert!(model.packages.iter().any(|pack| !pack.optional));
        for pack in &model.packages {
            assert!(hex(&pack.source.revision, 40));
            assert!(!pack.files.is_empty());
            let mut paths = HashSet::new();
            for file in &pack.files {
                assert!(!file.path.is_empty() && paths.insert(&file.path));
                assert!(file.bytes > 0 && hex(&file.sha256, 64));
            }
        }
        for fit in &model.profiles {
            if let FitProfile::Gpu {
                cards,
                vram_gib,
                split_percent,
            } = fit
            {
                assert!(*cards > 0 && *vram_gib > 0);
                if !split_percent.is_empty() {
                    assert_eq!(split_percent.len(), usize::from(*cards));
                    assert!(split_percent.iter().all(|share| *share > 0));
                    assert_eq!(
                        split_percent.iter().copied().map(u16::from).sum::<u16>(),
                        100
                    );
                }
            }
        }
    }
    assert_eq!(models[0].packages[0].files.len(), 3);
    assert_eq!(
        models[0].packages[0]
            .files
            .iter()
            .map(|file| file.bytes)
            .sum::<u64>(),
        32_897_838_496
    );
    assert_eq!(models[2].packages[0].files.len(), 2);
    assert!(models[2].packages[1].optional);
    assert_eq!(
        view.licence_exclusions
            .iter()
            .map(|entry| entry.name.as_str())
            .collect::<Vec<_>>(),
        [
            "Tencent Hy4-flash",
            "MiniMax-M3.1-Flash",
            "Qwen3.8-Flash-Next",
            "Qwen3.8-2.4T-A95B",
            "Kimi K3.1 Pro",
            "Mistral Large 4 NVFP4",
        ]
    );
    for entry in &view.licence_exclusions {
        assert!(!names.contains(&entry.name));
        assert!(!entry.sources.is_empty());
        for source in &entry.sources {
            assert!(!source.repository.is_empty());
            assert!(hex(&source.revision, 40));
            assert!(!source.licence.is_empty());
        }
    }
    assert!(
        Work::from_action(&Action::Pull {
            tag: models[0].name.clone(),
            model_store: None,
        })
        .is_err()
    );
}

#[test]
fn permissive_policy_checks_publishers_and_every_pack_including_sidecars() {
    let allowed = &reviewed::CATALOGUE.models[2];
    for licence in ["", "AGPL-3.0-only", "CC-BY-NC-4.0", "other"] {
        let mut publisher = allowed.clone();
        publisher.name = "Restricted publisher".into();
        publisher.model.licence = licence.into();

        let mut sidecar = allowed.clone();
        sidecar.name = "Restricted sidecar".into();
        assert!(sidecar.packages[1].optional);
        sidecar.packages[1].source.licence = licence.into();

        let catalogue = reviewed::Catalogue::from_candidates(
            vec![publisher.clone(), allowed.clone(), sidecar.clone()],
            Vec::new(),
        );
        assert_eq!(catalogue.models.len(), 1);
        assert_eq!(catalogue.models[0].name, allowed.name);
        assert_eq!(catalogue.exclusions.len(), 2);
        for (entry, (name, source)) in catalogue.exclusions.iter().zip([
            (publisher.name, publisher.model),
            (sidecar.name, sidecar.packages[1].source.clone()),
        ]) {
            assert_eq!(entry.name, name);
            assert_eq!(entry.sources.len(), 1);
            assert_eq!(entry.sources[0].repository, source.repository);
            assert_eq!(entry.sources[0].revision, source.revision);
            assert_eq!(entry.sources[0].licence, licence);
        }
    }
}

#[tokio::test]
async fn unreadable_daemon_path_cannot_measure_an_unrelated_host_mount() {
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "the native Ollama fixture needs Linux mount and path semantics",
        );
        return;
    }
    let work = Work {
        kind: JobKind::Pull,
        tag: CATALOGUE[1].tag.clone(),
        catalogue: Some(&CATALOGUE[1]),
        model_store: None,
        prompt: String::new(),
    };
    let (ollama, server) = fake(vec![reply(
        "POST /api/show HTTP/1.1",
        r#"{"modelfile":"FROM /root/.ollama/models/blobs/sha256-123\n"}"#,
    )])
    .await;
    let disk = Arc::new(Disk {
        blocked: PathBuf::from("/root"),
    });
    let models = vec![InstalledModel {
        tag: CATALOGUE[0].tag.clone(),
        digest: "fixture".into(),
        bytes: AVAILABLE,
    }];
    assert!(matches!(
        work.disk_available(&ollama, &models, disk).await,
        Err(Problem::StoreUnknown)
    ));
    server.await.unwrap();
}

#[test]
fn unreadable_symlink_target_does_not_fall_back_to_the_links_mount() {
    if host_os() != HostOs::Linux {
        ade_platform::fixture_fs::left_out(
            "the native Ollama fixture needs Linux mount and path semantics",
        );
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let private = temp.path().join("private");
    let target = private.join("models");
    let link = temp.path().join("model-store");
    fs::create_dir_all(target.join("blobs")).unwrap();
    link_directory(&target, &link).unwrap();
    assert_eq!(
        resolved_mount(&link.join("blobs")),
        covering_mount(&target.join("blobs"))
    );
    assert!(deny_reading(&private).unwrap());
    let mount = resolved_mount(&link.join("blobs"));
    set_file_mode(&private, 0o700).unwrap();
    assert_eq!(mount, None);
}

fn version() -> Exchange {
    reply("GET /api/version HTTP/1.1", r#"{"version":"0.18.0"}"#)
}

fn tags(body: &'static str) -> Exchange {
    reply("GET /api/tags HTTP/1.1", body)
}

pub(super) fn action(registry: &Registry, request: Action) -> Result<View, Error<ErrorCode>> {
    let disk: Arc<dyn MachineLoadSource> = Arc::new(Disk {
        blocked: PathBuf::from("/outside-fixture"),
    });
    tokio::task::block_in_place(|| registry.action(&Handle::current(), &disk, &request))
}

fn start_pull(registry: &Registry, store: &Path) -> Job {
    action(
        registry,
        Action::Pull {
            tag: CATALOGUE[0].tag.clone(),
            model_store: Some(store.to_str().unwrap().into()),
        },
    )
    .unwrap()
    .job
    .unwrap()
}

async fn wait_for_job(registry: &Registry, ready: impl Fn(&Job) -> bool) -> Job {
    tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            if let Some(job) = registry.view().job.filter(|job| ready(job)) {
                return job;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("expected local model job state")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_and_disconnect_update_the_registry_inventory() {
    let (ollama, server) = fake(vec![version(), tags(INSTALLED)]).await;
    let registry = fixture_registry(ollama);
    let connected = action(&registry, Action::Connect).unwrap();
    assert!(connected.state == RuntimeState::Connected);
    assert_eq!(connected.version.as_deref(), Some("0.18.0"));
    assert_eq!(connected.models[0].tag, CATALOGUE[0].tag);
    let disconnected = action(&registry, Action::Disconnect).unwrap();
    assert!(disconnected.state == RuntimeState::Available);
    assert!(disconnected.models.is_empty());
    server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pull_refuses_other_commands_until_cancel_updates_the_job() {
    let (ollama, server) = fake(vec![
        version(),
        tags(EMPTY),
        tags(EMPTY),
        Exchange {
            request: "POST /api/pull HTTP/1.1",
            body: "{\"status\":\"pulling layer\",\"digest\":\"sha256:layer\",\"total\":10,\"completed\":4}\n",
            hold_open: true,
        },
        version(),
        tags(EMPTY),
    ])
    .await;
    let registry = fixture_registry(ollama);
    let store = tempfile::tempdir().unwrap();
    action(&registry, Action::Connect).unwrap();
    let started = start_pull(&registry, store.path());
    wait_for_job(&registry, |job| job.completed_bytes == 4).await;
    let refused = action(&registry, Action::Disconnect).err().unwrap();
    assert_eq!(refused.code, ErrorCode::Conflict);
    assert!(refused.retryable);
    action(&registry, Action::Cancel { job_id: started.id }).unwrap();
    wait_for_job(&registry, |job| job.state == JobState::Cancelled).await;
    assert!(registry.view().state == RuntimeState::Connected);
    server.await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_successful_pull_stream_still_requires_the_reviewed_digest() {
    let (ollama, server) = fake(vec![
        version(),
        tags(EMPTY),
        tags(EMPTY),
        reply("POST /api/pull HTTP/1.1", "{\"status\":\"success\"}\n"),
        version(),
        tags(INSTALLED),
    ])
    .await;
    let registry = fixture_registry(ollama);
    let store = tempfile::tempdir().unwrap();
    action(&registry, Action::Connect).unwrap();
    start_pull(&registry, store.path());
    let job = wait_for_job(&registry, |job| {
        matches!(job.state, JobState::Failed | JobState::Succeeded)
    })
    .await;
    assert!(job.state == JobState::Failed);
    assert!(matches!(job.problem, Some(Problem::CatalogueChanged)));
    assert_eq!(registry.view().models[0].digest, "unexpected-digest");
    server.await.unwrap();
}
