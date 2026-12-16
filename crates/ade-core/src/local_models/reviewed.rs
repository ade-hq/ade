use std::sync::LazyLock;

use crate::wire::local_models::ReviewedModel;

pub(super) const SOURCE: &str = include_str!("reviewed-catalogue.json");

pub(super) static CATALOGUE: LazyLock<Vec<ReviewedModel>> = LazyLock::new(|| {
    let mut models: Vec<ReviewedModel> =
        serde_json::from_str(SOURCE).expect("bundled reviewed model catalogue");
    models.retain(is_permissive);
    models
});

pub(super) fn is_permissive(model: &ReviewedModel) -> bool {
    fn allowed(licence: &str) -> bool {
        matches!(
            licence,
            "Apache-2.0" | "MIT" | "BSD-2-Clause" | "BSD-3-Clause" | "ISC" | "0BSD"
        )
    }

    allowed(&model.model.licence)
        && !model.packages.is_empty()
        && model
            .packages
            .iter()
            .all(|pack| allowed(&pack.source.licence))
}
