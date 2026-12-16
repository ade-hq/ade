//! Packaging contract for the vLLM ROCm candidate. GPU qualification belongs to V2.

use ade_platform::{HostOs, host_os};
use serde::{Deserialize, Serialize};

use super::{Failure, PackagePin};

#[cfg(test)]
mod tests;

pub const PROFILE: &str = "vllm-rocm100-linux-x86_64";
pub const VERSION: &str = "0.34.0+rocm100";
pub const ENTRYPOINT: &str = "bin/ade-vllm";
pub const MIN_GLIBC: (u16, u16) = (2, 35);

/// Facts gathered by the caller for the selected device. V1 does not probe a GPU.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct HostPrerequisites {
    pub glibc: Option<(u16, u16)>,
    pub amdgpu: bool,
    pub kfd_access: bool,
    pub render_node_access: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum PrerequisiteFailure {
    UnsupportedSystem,
    IncompatibleGlibc,
    AmdgpuUnavailable,
    KfdAccess,
    RenderNodeAccess,
}

/// The only V1 bundle profile. Its artifact is for qualification on hosted CI and V2.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RocmProfile(());

impl RocmProfile {
    pub fn current() -> Result<Self, PrerequisiteFailure> {
        Self::select(host_os(), std::env::consts::ARCH)
    }

    pub fn select(os: HostOs, arch: &str) -> Result<Self, PrerequisiteFailure> {
        if os == HostOs::Linux && arch == "x86_64" {
            Ok(Self(()))
        } else {
            Err(PrerequisiteFailure::UnsupportedSystem)
        }
    }

    pub fn check_prerequisites(self, host: HostPrerequisites) -> Result<(), PrerequisiteFailure> {
        if host.glibc.is_none_or(|version| version < MIN_GLIBC) {
            return Err(PrerequisiteFailure::IncompatibleGlibc);
        }
        if !host.amdgpu {
            return Err(PrerequisiteFailure::AmdgpuUnavailable);
        }
        if !host.kfd_access {
            return Err(PrerequisiteFailure::KfdAccess);
        }
        if !host.render_node_access {
            return Err(PrerequisiteFailure::RenderNodeAccess);
        }
        Ok(())
    }

    /// Translate reviewed CI evidence into the existing ADE store format.
    /// Accept this manifest only from a trusted release pin, never from a download URL.
    pub fn package_pin(
        self,
        manifest: &BuildManifest,
        url: url::Url,
    ) -> Result<PackagePin, Failure> {
        manifest.validate()?;
        if url.scheme() != "https" || !url.path().ends_with(".tar.zst") {
            return Err(Failure::InvalidPin);
        }
        let sha256 = manifest.digest()?;
        Ok(PackagePin {
            runtime: "vllm".into(),
            version: VERSION.into(),
            os: HostOs::Linux,
            arch: "x86_64".into(),
            url,
            sha256,
            download_bytes: manifest.sizes.compressed_bytes,
            unpacked_limit: manifest.sizes.unpack_limit_bytes,
            executable: ENTRYPOINT.into(),
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleSizes {
    pub compressed_bytes: u64,
    pub expanded_bytes: u64,
    pub tar_stream_bytes: u64,
    pub unpack_limit_bytes: u64,
    pub peak_staging_bytes: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildManifest {
    pub schema_version: u32,
    pub profile: String,
    pub version: String,
    pub entrypoint: String,
    pub sha256: String,
    pub sizes: BundleSizes,
}

impl BuildManifest {
    fn digest(&self) -> Result<[u8; 32], Failure> {
        let mut digest = [0; 32];
        hex::decode_to_slice(&self.sha256, &mut digest).map_err(|_| Failure::InvalidPin)?;
        Ok(digest)
    }

    fn validate(&self) -> Result<(), Failure> {
        let sizes = self.sizes;
        if self.schema_version != 1
            || self.profile != PROFILE
            || self.version != VERSION
            || self.entrypoint != ENTRYPOINT
            || sizes.compressed_bytes == 0
            || sizes.expanded_bytes == 0
            || sizes.tar_stream_bytes < sizes.expanded_bytes
            || sizes.unpack_limit_bytes < sizes.tar_stream_bytes
            || sizes.compressed_bytes.checked_add(sizes.unpack_limit_bytes)
                != Some(sizes.peak_staging_bytes)
        {
            return Err(Failure::InvalidPin);
        }
        Ok(())
    }
}
