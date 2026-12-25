//! ADE-808: the pinned vLLM files installed once through core's own path, from their real origins,
//! on a runner without a card, and imported there. It downloads 8 GB, so only
//! `.github/workflows/vllm-install.yml` runs it, which names the folder to install into.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime},
};

use ade_core::runtime_packages::{
    InstallPhase, Store,
    vllm::{ENTRYPOINT, files::FileList, install::install, serving::RUNTIME},
};
use ade_platform::PlatformConfig;

/// Every file below `root` with its length and the time of its last write.
fn files(root: &Path) -> BTreeMap<PathBuf, (u64, SystemTime)> {
    let mut found = BTreeMap::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            let metadata = entry.path().symlink_metadata().unwrap();
            if metadata.is_dir() {
                folders.push(entry.path());
            } else {
                found.insert(entry.path(), (metadata.len(), metadata.modified().unwrap()));
            }
        }
    }
    found
}

#[test]
#[ignore = "downloads 8 GB; vllm-install.yml runs it"]
fn the_pinned_list_installs_and_imports_without_a_card() {
    panic!("probe: the case fails before any download");
    let root = PathBuf::from(
        std::env::var_os("ADE_VLLM_INSTALL_ROOT").expect("the workflow names a folder"),
    );
    let platform = ade_platform::native(PlatformConfig {
        root_override: Some(root.clone()),
        instance_suffix: Some("vllm".into()),
        ..Default::default()
    })
    .unwrap();
    let store = Store::new(&platform);
    let list = FileList::pinned().unwrap();
    // A runner has no card, so no chip is read and every card's files are taken.
    let chips = ade_platform::gfx_targets();
    let selection = list.for_chips(&chips).expect("the list covers the chips");
    println!(
        "chips {chips:?}: {} files, {} bytes to download, {} bytes on disk",
        selection.files().count(),
        selection.download_bytes(),
        selection.installed_bytes()
    );

    let empty = store.inventory(RUNTIME).unwrap();
    assert_eq!(
        (empty.staged, empty.active),
        (None, None),
        "the folder already holds a build"
    );
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let started = Instant::now();
    let job = install(&store, runtime.handle(), &list, &chips).unwrap();
    let mut phase = InstallPhase::Downloading;
    let progress = loop {
        let progress = job.progress();
        if progress.phase != phase {
            phase = progress.phase;
            println!("{phase:?} after {} s", started.elapsed().as_secs());
        }
        if matches!(
            phase,
            InstallPhase::Installed | InstallPhase::Cancelled | InstallPhase::Failed
        ) {
            break progress;
        }
        std::thread::sleep(Duration::from_secs(1));
    };
    assert_eq!(progress.phase, InstallPhase::Installed, "{progress:?}");
    let staged = store.inventory(RUNTIME).unwrap().staged;
    let staged = staged.expect("the install stages a build");
    // The build that the inventory names, by the folder name that it keeps.
    let folder = serde_json::to_value(&staged).unwrap()["directory"]
        .as_str()
        .expect("a package names its folder")
        .to_owned();
    let build = platform
        .paths
        .dirs()
        .data
        .join("runtimes")
        .join(RUNTIME)
        .join("packages")
        .join(folder);
    println!("build: {}", build.display());
    let before = files(&build);
    let smoke = Command::new(build.join(ENTRYPOINT))
        .arg("--ade-import-smoke")
        .env("HOME", root.join("home"))
        .output()
        .unwrap();
    println!("{}", String::from_utf8_lossy(&smoke.stdout));
    println!("{}", String::from_utf8_lossy(&smoke.stderr));
    assert!(smoke.status.success(), "{}", smoke.status);

    // What running the build writes into it (the report's question about the tree).
    let after = files(&build);
    let written: Vec<_> = after
        .iter()
        .filter(|(path, state)| before.get(*path) != Some(state))
        .map(|(path, _)| path.strip_prefix(&build).unwrap())
        .collect();
    println!(
        "{} files in the build, {} new or changed by the import: {:?}",
        after.len(),
        written.len(),
        &written[..written.len().min(20)]
    );
}
