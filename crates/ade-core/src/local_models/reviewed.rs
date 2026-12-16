use std::sync::LazyLock;

use crate::wire::local_models::{LicenceExclusion, ReviewedModel};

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

fn allowed(licence: &str) -> bool {
    matches!(
        licence,
        "Apache-2.0" | "MIT" | "BSD-2-Clause" | "BSD-3-Clause" | "ISC" | "0BSD"
    )
}
