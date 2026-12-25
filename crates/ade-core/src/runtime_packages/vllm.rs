//! Packaging contract for the vLLM ROCm candidate. GPU qualification belongs to V2.

use ade_platform::{HostOs, host_os};
use serde::{Deserialize, Serialize};

use super::Failure;

pub mod files;
pub mod install;
pub mod launch;
pub mod memory;
pub mod output;
pub mod placement;
pub mod serving;
#[cfg(test)]
mod tests;

pub const PROFILE: &str = "vllm-rocm100-linux-x86_64";
pub const VERSION: &str = "0.34.0+rocm100";
pub const ENTRYPOINT: &str = "bin/ade-vllm";
pub const MIN_GLIBC: (u16, u16) = (2, 35);
const BUILD_MANIFEST_SCHEMA: u32 = 2;
const STAGING_MARGIN_BYTES: u64 = 128 * 1024 * 1024;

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

/// The only V1 wheel lock profile.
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
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct BundleSizes {
    pub compressed_bytes: u64,
    pub expanded_bytes: u64,
    pub tar_stream_bytes: u64,
    pub unpack_limit_bytes: u64,
    pub archive_entry_count: u64,
    pub allocation_block_bytes: u64,
    pub allocated_limit_bytes: u64,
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
    /// Validate the manifest for the archive assembled on the qualification runner.
    pub fn qualification_digest(&self) -> Result<[u8; 32], Failure> {
        let sizes = self.sizes;
        let allocation_limit = sizes
            .archive_entry_count
            .checked_mul(sizes.allocation_block_bytes)
            .and_then(|rounding| sizes.unpack_limit_bytes.checked_add(rounding));
        if self.schema_version != BUILD_MANIFEST_SCHEMA
            || self.profile != PROFILE
            || self.version != VERSION
            || self.entrypoint != ENTRYPOINT
            || sizes.compressed_bytes == 0
            || sizes.expanded_bytes == 0
            || sizes.tar_stream_bytes < sizes.expanded_bytes
            || sizes.tar_stream_bytes.checked_add(STAGING_MARGIN_BYTES)
                != Some(sizes.unpack_limit_bytes)
            || sizes.archive_entry_count == 0
            || sizes.allocation_block_bytes == 0
            || allocation_limit != Some(sizes.allocated_limit_bytes)
            || sizes
                .compressed_bytes
                .checked_add(sizes.allocated_limit_bytes)
                != Some(sizes.peak_staging_bytes)
        {
            return Err(Failure::InvalidPin);
        }
        let mut digest = [0; 32];
        hex::decode_to_slice(&self.sha256, &mut digest).map_err(|_| Failure::InvalidPin)?;
        Ok(digest)
    }
}
