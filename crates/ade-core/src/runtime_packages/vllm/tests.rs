use super::*;

fn manifest() -> BuildManifest {
    BuildManifest {
        schema_version: 1,
        profile: PROFILE.into(),
        version: VERSION.into(),
        entrypoint: ENTRYPOINT.into(),
        sha256: "9f".repeat(32),
        sizes: BundleSizes {
            compressed_bytes: 100,
            expanded_bytes: 400,
            tar_stream_bytes: 512,
            unpack_limit_bytes: 800,
            peak_staging_bytes: 900,
        },
    }
}

#[test]
fn only_linux_x86_64_selects_the_rocm_bundle() {
    assert!(RocmProfile::select(HostOs::Linux, "x86_64").is_ok());
    for (os, arch) in [
        (HostOs::Linux, "aarch64"),
        (HostOs::Macos, "aarch64"),
        (HostOs::Macos, "x86_64"),
        (HostOs::Windows, "x86_64"),
        (HostOs::Windows, "aarch64"),
    ] {
        assert_eq!(
            RocmProfile::select(os, arch),
            Err(PrerequisiteFailure::UnsupportedSystem)
        );
    }

    let supported = std::env::consts::OS == "linux" && std::env::consts::ARCH == "x86_64";
    assert_eq!(RocmProfile::current().is_ok(), supported);
}

#[test]
fn prerequisites_identify_which_host_input_failed() {
    let profile = RocmProfile::select(HostOs::Linux, "x86_64").unwrap();
    let mut host = HostPrerequisites::default();
    for glibc in [None, Some((2, 34))] {
        host.glibc = glibc;
        assert_eq!(
            profile.check_prerequisites(host),
            Err(PrerequisiteFailure::IncompatibleGlibc)
        );
    }
    host.glibc = Some(MIN_GLIBC);
    assert_eq!(
        profile.check_prerequisites(host),
        Err(PrerequisiteFailure::AmdgpuUnavailable)
    );
    host.amdgpu = true;
    assert_eq!(
        profile.check_prerequisites(host),
        Err(PrerequisiteFailure::KfdAccess)
    );
    host.kfd_access = true;
    assert_eq!(
        profile.check_prerequisites(host),
        Err(PrerequisiteFailure::RenderNodeAccess)
    );
    host.render_node_access = true;
    assert_eq!(profile.check_prerequisites(host), Ok(()));
}

#[test]
fn qualification_manifest_validates_staging_budget_and_digest() {
    let mut manifest = manifest();
    assert_eq!(
        manifest.sizes.compressed_bytes + manifest.sizes.unpack_limit_bytes,
        manifest.sizes.peak_staging_bytes
    );
    assert_eq!(manifest.qualification_digest().unwrap(), [0x9f; 32]);
    assert_eq!(manifest.entrypoint, ENTRYPOINT);
    assert_eq!(manifest.version, VERSION);

    manifest.sizes.peak_staging_bytes = 899;
    assert!(matches!(
        manifest.qualification_digest(),
        Err(Failure::InvalidPin)
    ));
    manifest.sizes.peak_staging_bytes = 900;
    manifest.sha256 = "not-a-digest".into();
    assert!(matches!(
        manifest.qualification_digest(),
        Err(Failure::InvalidPin)
    ));
}

#[test]
#[ignore = "the hosted vLLM package job supplies the real archive"]
fn hosted_archive_uses_the_store_extractor() {
    use std::{env, fs::File, path::PathBuf};

    let manifest: BuildManifest = serde_json::from_reader(
        File::open(env::var_os("ADE_VLLM_MANIFEST").expect("hosted build manifest path")).unwrap(),
    )
    .unwrap();
    let bundle = File::open(env::var_os("ADE_VLLM_ARCHIVE").expect("hosted archive path")).unwrap();
    let dest = PathBuf::from(env::var_os("ADE_VLLM_PREFIX").expect("hosted extraction prefix"));
    let pin = super::super::PackagePin {
        runtime: "vllm".into(),
        version: manifest.version.clone(),
        os: HostOs::Linux,
        arch: "x86_64".into(),
        url: "https://example.invalid/vllm.tar.zst".parse().unwrap(),
        sha256: manifest.qualification_digest().unwrap(),
        download_bytes: manifest.sizes.compressed_bytes,
        unpacked_limit: manifest.sizes.unpack_limit_bytes,
        executable: manifest.entrypoint.into(),
    };
    super::super::install::extract_bundle(bundle, &dest, &pin).unwrap();
    assert!(dest.join(pin.executable).is_file());
}
