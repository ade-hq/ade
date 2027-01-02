use super::*;

#[test]
fn role_lookup_prefers_key_then_saved_title_and_names_ambiguous_matches() {
    let roles = json!({"roles": [
        {"id":"01a254bc-f780-7003-8003-5eed00000001","key":"old-dev","title":"Разработка","legacy_title":"Development"},
        {"id":"01a254bc-f780-7003-8003-5eed00000002","key":"old-worker","title":"Исполнитель","legacy_title":"Worker"},
        {"id":"01a254bc-f780-7003-8003-5eed00000003","key":"other-worker","title":"Воркер","legacy_title":"Worker"},
        {"id":"01a254bc-f780-7003-8003-5eed00000004","key":"reviewer","title":"Client review"},
    ]});
    for name in [
        "old-dev",
        "Разработка",
        "Development",
        "01a254bc-f780-7003-8003-5eed00000001",
    ] {
        assert_eq!(
            lookup_role(&roles, name)
                .map(|role| &role["key"])
                .map_err(|failure| failure.error.message),
            Ok(&json!("old-dev")),
            "{name}"
        );
    }
    let failure = lookup_role(&roles, "Worker").expect_err("ambiguous displayed name");
    assert_eq!(failure.exit, 1);
    assert_eq!(failure.error.code, "ambiguous_role");
    assert!(failure.error.message.contains("Исполнитель (old-worker)"));
    assert!(failure.error.message.contains("Воркер (other-worker)"));
    assert!(failure.error.message.contains("ade role show old-worker"));

    let mut exact = roles.clone();
    exact["roles"][3]["title"] = json!("Worker");
    assert_eq!(
        lookup_role(&exact, "Worker").ok().unwrap()["key"],
        "reviewer"
    );
    exact["roles"][3]["title"] = json!("old-dev");
    assert_eq!(
        lookup_role(&exact, "old-dev").ok().unwrap()["key"],
        "old-dev"
    );
}

#[test]
fn role_lookup_accepts_every_old_title_and_its_shared_display() {
    let aliases: std::collections::HashMap<String, String> =
        serde_json::from_str(include_str!("../../../../ui/src/team/role-titles.json")).unwrap();
    assert_eq!(
        aliases.get("Разработка").map(String::as_str),
        Some("Development")
    );
    for (old, shown) in aliases {
        let roles =
            json!({"roles": [{"key": "original-key", "title": old, "legacy_title": shown}]});
        for name in [&old, &shown] {
            assert_eq!(
                lookup_role(&roles, name).ok().map(|role| &role["key"]),
                Some(&json!("original-key")),
                "{old} -> {shown}",
            );
        }
    }
}

#[test]
fn the_numbered_legacy_label_and_the_english_title_route_to_distinct_roles() {
    let roles = json!({"roles": [
        {"key": "original", "title": "Лид", "legacy_title": "Lead 2"},
        {"key": "english", "title": "Lead"},
        {"key": "authored", "title": "Ревьюер"},
    ]});
    for (name, expected) in [
        ("Лид", "original"),
        ("Lead 2", "original"),
        ("Lead", "english"),
        ("Ревьюер", "authored"),
    ] {
        for found in [
            lookup_role(&roles, name).ok(),
            match_role(&roles, name, str::to_owned).ok().flatten(),
        ] {
            assert_eq!(
                found.map(|role| &role["key"]),
                Some(&json!(expected)),
                "{name}"
            );
        }
    }
    assert!(matches!(
        match_role(&roles, "Reviewer", str::to_owned),
        Ok(None)
    ));
}
