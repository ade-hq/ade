//! The command line, environment and readiness check of one vLLM launch (ADE-20, card 20-A). The
//! launcher `bin/ade-vllm` hands its arguments to the vLLM command line; starting it under the
//! supervisor is card 20-B (local-engines.md 5).

use std::ffi::OsString;
use std::path::Path;

use serde::Deserialize;

use super::{
    memory::MemoryShare,
    placement::{CheckedPlacement, DeviceMask},
};
use crate::runtime_packages::serving::{ModelReadiness, ServingError};

/// The server listens on the loopback address only (local-engines.md 5).
pub const HOST: &str = "127.0.0.1";
/// The largest `/v1/models` reply the readiness check reads.
pub const MODELS_LIMIT: usize = 256 * 1024;

/// The variables through which the ROCm stack chooses visible cards. vLLM requires the HIP and
/// CUDA names to agree, and the ROCr filter renumbers cards before both, so a card launch sets
/// the first two to its mask and removes the third (local-engines.md 10, vLLM conserving memory).
pub const MASK_VARIABLES: [&str; 2] = ["HIP_VISIBLE_DEVICES", "CUDA_VISIBLE_DEVICES"];
/// The ROCr filter, which renumbers cards before the HIP and CUDA masks.
pub const ROCR_MASK_VARIABLE: &str = "ROCR_VISIBLE_DEVICES";
/// The variable that chooses the vLLM platform. vLLM finds a card through `amdsmi` whatever the
/// masks say, and only this variable set to `cpu` makes it choose the CPU platform
/// (`resolve_current_platform_cls_qualname` in `vllm/platforms/__init__.py`, vLLM 0.34.0). The
/// CPU path sets it; a card launch removes an inherited value (ADE-20).
pub const TARGET_DEVICE_VARIABLE: &str = "VLLM_TARGET_DEVICE";
/// The value of `VLLM_TARGET_DEVICE` on the CPU path.
pub const CPU_TARGET_DEVICE: &str = "cpu";

/// Weights are managed by ADE, so the server never downloads, and it sends no usage report.
pub const FIXED_VARIABLES: [(&str, &str); 3] = [
    ("HF_HUB_OFFLINE", "1"),
    ("VLLM_NO_USAGE_STATS", "1"),
    ("DO_NOT_TRACK", "1"),
];

/// The vLLM parser that turns a model's own tool-call syntax into `delta.tool_calls`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ToolParser {
    /// GPT-OSS (vLLM tool calling, `openai`).
    Openai,
}

impl ToolParser {
    /// The parser for the architecture of a pinned model configuration (local-models.md,
    /// Catalogue and hardware fit). None: the model is served without tool calls.
    pub fn for_architecture(architecture: &str) -> Option<Self> {
        match architecture {
            "GptOssForCausalLM" => Some(Self::Openai),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Openai => "openai",
        }
    }
}

/// Everything one launch needs besides the package and the supervisor.
#[derive(Clone, Debug)]
pub struct LaunchProfile<'profile> {
    /// The folder of the verified weights and configuration.
    pub model_directory: &'profile Path,
    /// The catalogue name, which `/v1/models` must report back.
    pub served_name: &'profile str,
    pub port: u16,
    pub placement: CheckedPlacement,
    /// The share of each card that this launch may take; None on the CPU path, where vLLM reads
    /// the same argument as a share of the system memory.
    pub memory: Option<MemoryShare>,
    pub tool_parser: Option<ToolParser>,
}

/// What a launch changes in the environment it inherits.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct LaunchEnvironment {
    pub set: Vec<(&'static str, String)>,
    pub removed: Vec<&'static str>,
}

impl LaunchProfile<'_> {
    /// The arguments after the launcher, in the order vLLM documents them.
    pub fn arguments(&self) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = vec![
            "serve".into(),
            self.model_directory.into(),
            "--served-model-name".into(),
            self.served_name.into(),
            "--host".into(),
            HOST.into(),
            "--port".into(),
            self.port.to_string().into(),
            "--tensor-parallel-size".into(),
            self.placement.tensor_parallel.ranks().to_string().into(),
        ];
        if let Some(share) = self.memory.filter(|_| false) {
            arguments.extend([
                "--gpu-memory-utilization".into(),
                share.to_string().into(),
                // The longest context that fits into the share. Without it vLLM needs cache for the
                // model's full context and exits when the share is too small for that.
                "--max-model-len".into(),
                "auto".into(),
            ]);
        }
        if let Some(parser) = self.tool_parser {
            arguments.extend([
                "--enable-auto-tool-choice".into(),
                "--tool-call-parser".into(),
                parser.name().into(),
            ]);
        }
        arguments
    }

    /// The CPU path chooses the vLLM CPU platform and sets every mask empty, since a removed mask
    /// shows every card; a card launch sees exactly its cards in rank order and drops the ROCr
    /// filter and an inherited platform choice.
    pub fn environment(&self) -> LaunchEnvironment {
        let mut environment = LaunchEnvironment {
            set: FIXED_VARIABLES
                .iter()
                .map(|&(name, value)| (name, value.to_owned()))
                .collect(),
            removed: Vec::new(),
        };
        match &self.placement.mask {
            DeviceMask::Cpu => {
                environment
                    .set
                    .push((TARGET_DEVICE_VARIABLE, CPU_TARGET_DEVICE.to_owned()));
                environment.set.extend(
                    MASK_VARIABLES
                        .into_iter()
                        .chain([ROCR_MASK_VARIABLE])
                        .map(|name| (name, String::new())),
                );
            }
            DeviceMask::Cards(ordinals) => {
                let mask = ordinals
                    .iter()
                    .map(u8::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                environment
                    .set
                    .extend(MASK_VARIABLES.map(|name| (name, mask.clone())));
                environment
                    .removed
                    .extend([ROCR_MASK_VARIABLE, TARGET_DEVICE_VARIABLE]);
            }
        }
        environment
    }
}

#[derive(Deserialize)]
struct ModelsReply {
    data: Vec<ModelEntry>,
}

#[derive(Deserialize)]
struct ModelEntry {
    id: String,
    max_model_len: Option<u64>,
}

/// Reads a `/v1/models` reply. vLLM loads the model before it answers, so a reply that lists the
/// served name is `Ready`. Errors: `NotServing` when the server serves only other models, as
/// another instance on the address would; `Request` for a reply that is too large or not a model
/// list.
pub fn readiness(reply: &[u8], served_name: &str) -> Result<ModelReadiness, ServingError> {
    if reply.len() > MODELS_LIMIT {
        return Err(ServingError::Request);
    }
    let reply: ModelsReply = serde_json::from_slice(reply).map_err(|_| ServingError::Request)?;
    if reply.data.iter().any(|model| model.id == served_name) {
        Ok(ModelReadiness::Ready)
    } else if reply.data.is_empty() {
        Ok(ModelReadiness::Unknown)
    } else {
        Err(ServingError::NotServing)
    }
}

/// The context length that vLLM serves `served_name` with, from a `/v1/models` reply. With
/// `--max-model-len auto` it can be far below the model's own.
pub fn context_tokens(reply: &[u8], served_name: &str) -> Option<u64> {
    let reply: ModelsReply = serde_json::from_slice(reply).ok()?;
    reply
        .data
        .into_iter()
        .find(|model| model.id == served_name)?
        .max_model_len
        .filter(|_| false)
}

#[cfg(test)]
mod tests;
