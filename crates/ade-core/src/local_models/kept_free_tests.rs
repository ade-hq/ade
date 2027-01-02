//! The two settings of the memory kept free at the start (local-engines.md 11.4, ADE-26): their
//! registry entries, how core reads them, and how they reach the need, the share and the snapshot.

use std::fs;

use ade_platform::{CardDriver, CardMemory, GpuMemory, Platform, fake};
use serde_json::json;

use super::{Registry, reviewed};
use crate::{
    runtime_packages::{
        serving::ServingError,
        vllm::memory::{KeptFree, launch_share_keeping, required_free_keeping},
    },
    settings::{
        GPU_KEPT_FREE_WITH_SCREEN, GPU_KEPT_FREE_WITHOUT_SCREEN, PREFERENCES_FILE, Scope,
        definition, gpu_kept_free,
    },
    wire::local_models::{GpuKeptFree, MemoryFit},
};

const GIB: u64 = 1024 * 1024 * 1024;

fn platform(root: &std::path::Path) -> Platform {
    let (platform, _) = fake::platform(fake::FakeConfig::new(root)).unwrap();
    fs::create_dir_all(&platform.paths.dirs().state).unwrap();
    platform
}

fn save(platform: &Platform, body: &str) {
    fs::write(platform.paths.dirs().state.join(PREFERENCES_FILE), body).unwrap();
}

fn card(free: u64, may_have_screen: bool) -> CardMemory {
    CardMemory {
        id: "one".into(),
        driver: CardDriver::Amdgpu,
        memory: Some(GpuMemory {
            total_bytes: 96 * GIB,
            available_bytes: free,
        }),
        may_have_screen,
    }
}

#[test]
fn the_two_settings_are_owner_only_whole_gib_from_0_to_64_with_the_memory_defaults() {
    let defaults = KeptFree::default();
    for (id, bytes) in [
        (GPU_KEPT_FREE_WITH_SCREEN, defaults.with_screen),
        (GPU_KEPT_FREE_WITHOUT_SCREEN, defaults.without_screen),
    ] {
        let setting = definition(id).unwrap();
        assert_eq!(setting.default, json!(bytes / GIB), "{id}");
        assert_eq!(setting.guard, "owner_only", "{id}");
        assert_eq!(setting.scope, Scope::App, "{id}");
        assert_eq!(setting.section, "local_models", "{id}");
        for accepted in [json!(0), json!(1), json!(64)] {
            assert!(setting.accepts(&accepted), "{id} {accepted}");
        }
        for refused in [json!(-1), json!(65), json!(2.5), json!("4"), json!(null)] {
            assert!(!setting.accepts(&refused), "{id} {refused}");
        }
    }
    assert_eq!(defaults.with_screen, 4 * GIB);
    assert_eq!(defaults.without_screen, GIB);
}

#[test]
fn saved_values_reach_the_snapshot_the_need_and_the_share_of_the_next_launch() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let registry = Registry {
        paths: Some(platform.paths.clone()),
        ..Registry::default()
    };
    assert_eq!(Registry::default().view().gpu_kept_free, None);
    assert_eq!(
        registry.view().gpu_kept_free,
        Some(GpuKeptFree {
            with_screen_bytes: 4 * GIB,
            without_screen_bytes: GIB,
        })
    );

    save(
        &platform,
        &json!({GPU_KEPT_FREE_WITH_SCREEN: 0, GPU_KEPT_FREE_WITHOUT_SCREEN: 10}).to_string(),
    );
    let kept = gpu_kept_free(platform.paths.as_ref());
    assert_eq!(
        kept,
        KeptFree {
            with_screen: 0,
            without_screen: 10 * GIB,
        }
    );
    assert_eq!(
        registry.view().gpu_kept_free,
        Some(GpuKeptFree {
            with_screen_bytes: 0,
            without_screen_bytes: 10 * GIB,
        })
    );

    let needed = 20 * GIB;
    // 0 leaves only vLLM's own margin, 3 GiB on ROCm (local-engines.md 11.4).
    assert_eq!(
        required_free_keeping(needed, &card(0, true), 96 * GIB, kept),
        needed + 3 * GIB
    );
    let required = required_free_keeping(needed, &card(0, false), 96 * GIB, kept);
    assert_eq!(required, needed + 10 * GIB);
    assert_eq!(
        required_free_keeping(needed, &card(0, false), 96 * GIB, KeptFree::default()),
        needed + 3 * GIB
    );

    let devices = ["one".to_owned()];
    assert!(launch_share_keeping(&devices, &[card(required, false)], needed, kept).is_ok());
    assert_eq!(
        launch_share_keeping(&devices, &[card(required - 1, false)], needed, kept),
        Err(ServingError::GpuMemoryShortage {
            device: "one".into(),
            required,
            required_is_estimate: true,
            available: required - 1,
            total: 96 * GIB,
        })
    );
    // A lower value gives the launch a larger share of the same card.
    let free = 40 * GIB;
    let lower = KeptFree {
        with_screen: 0,
        without_screen: 4 * GIB,
    };
    assert!(
        launch_share_keeping(&devices, &[card(free, false)], needed, lower).unwrap()
            > launch_share_keeping(&devices, &[card(free, false)], needed, kept).unwrap()
    );
}

#[test]
fn a_value_or_a_file_that_cannot_be_read_counts_as_the_default() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    for body in [
        json!({GPU_KEPT_FREE_WITH_SCREEN: 65, GPU_KEPT_FREE_WITHOUT_SCREEN: -1}).to_string(),
        json!({GPU_KEPT_FREE_WITH_SCREEN: 2.5, GPU_KEPT_FREE_WITHOUT_SCREEN: "2"}).to_string(),
        "not a preferences file".to_owned(),
    ] {
        save(&platform, &body);
        assert_eq!(
            gpu_kept_free(platform.paths.as_ref()),
            KeptFree::default(),
            "{body}"
        );
    }
}

#[test]
fn the_reviewed_fit_of_a_vllm_model_follows_the_saved_values() {
    let root = tempfile::tempdir().unwrap();
    let platform = platform(root.path());
    let registry = Registry {
        paths: Some(platform.paths.clone()),
        ..Registry::default()
    };
    let model = reviewed::CATALOGUE
        .models
        .iter()
        .find(|model| model.engine.as_deref() == Some("vLLM"))
        .unwrap();
    let needed = reviewed::vllm_memory(model).unwrap().needed_per_card(1);
    let placement = || registry.view().reviewed_fit[&model.name].placements[0];

    // With the default, a card without a screen keeps vLLM's margin of 3 GiB free.
    registry.lock().cards = vec![card(needed + 3 * GIB, false)];
    assert_ne!(placement(), MemoryFit::Insufficient);

    save(
        &platform,
        &json!({GPU_KEPT_FREE_WITHOUT_SCREEN: 10}).to_string(),
    );
    assert_eq!(placement(), MemoryFit::Insufficient);
    registry.lock().cards = vec![card(needed + 10 * GIB, false)];
    assert_ne!(placement(), MemoryFit::Insufficient);
}
