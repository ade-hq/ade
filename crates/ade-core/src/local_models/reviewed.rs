use std::sync::LazyLock;

use crate::{
    runtime_packages::vllm::memory::{CacheShape, ModelMemory},
    wire::local_models::{LicenceExclusion, ReviewedModel},
};

pub(super) const SOURCE: &str = include_str!("reviewed-catalogue.json");

pub(super) static CATALOGUE: LazyLock<Catalogue> = LazyLock::new(|| {
    let candidates = serde_json::from_str(SOURCE).expect("bundled reviewed model catalogue");
    let exclusions = serde_json::from_str(include_str!("licence-exclusions.json"))
        .expect("bundled model licence exclusions");
    Catalogue::from_candidates(candidates, exclusions)
});

pub(super) struct Catalogue {
    pub models: Vec<ReviewedModel>,
    pub exclusions: Vec<LicenceExclusion>,
}

impl Catalogue {
    pub(super) fn from_candidates(
        candidates: Vec<ReviewedModel>,
        mut exclusions: Vec<LicenceExclusion>,
    ) -> Self {
        let mut models = Vec::with_capacity(candidates.len());
        for candidate in candidates {
            assert!(
                !candidate.packages.is_empty(),
                "candidate has no weight package"
            );
            let sources: Vec<_> = std::iter::once(&candidate.model)
                .chain(candidate.packages.iter().map(|pack| &pack.source))
                .filter(|source| !allowed(&source.licence))
                .cloned()
                .collect();
            if sources.is_empty() {
                models.push(candidate);
            } else {
                exclusions.push(LicenceExclusion {
                    name: candidate.name,
                    sources,
                });
            }
        }
        Self { models, exclusions }
    }
}

/// What a model that vLLM serves needs on its cards; None for the other engines. The cache shapes
/// are those of the pinned model configurations.
pub(super) fn vllm_memory(model: &ReviewedModel) -> Option<ModelMemory> {
    let (layers, key_value_heads, head_dimension) = match model.name.as_str() {
        "Apriel-Agent-26B-A4B-Preview" => (30, 8, 256),
        "gpt-oss-20b" => (24, 8, 64),
        "gpt-oss-120b" => (36, 8, 64),
        _ => return None,
    };
    let weights = model
        .packages
        .iter()
        .filter(|pack| !pack.optional)
        .flat_map(|pack| &pack.files)
        .filter(|file| file.path.ends_with(".safetensors"));
    Some(ModelMemory {
        weights_bytes: weights.map(|file| file.bytes).sum(),
        cache: CacheShape {
            layers,
            key_value_heads,
            head_dimension,
        },
    })
}

fn allowed(licence: &str) -> bool {
    matches!(
        licence,
        "Apache-2.0" | "MIT" | "BSD-2-Clause" | "BSD-3-Clause" | "ISC" | "0BSD"
    )
}
