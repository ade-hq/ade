use super::*;

fn seed(core: &Core, settings: Value) {
    fs::write(
        core.service()
            .platform
            .paths
            .dirs()
            .state
            .join("ui-settings.json"),
        settings.to_string(),
    )
    .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_names_the_explicit_project_document_language_without_an_inheritance_pointer() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    seed(
        &core,
        json!({
            "document_language": "en",
            (format!("{}/project_document_language", pair.project)): "ru"
        }),
    );
    start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let launch = last_launch(&core);
    let instructions = told(&launch);
    assert!(
        instructions.contains("Use Russian for internal work read by agents"),
        "{instructions}"
    );
    assert!(
        instructions.contains("The saved choice for this project takes priority"),
        "{instructions}"
    );
    assert!(
        !instructions.contains("follow any explicit internal document language"),
        "{instructions}"
    );
    assert!(
        instructions.contains("Speak with the owner in English"),
        "{instructions}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn launch_inherits_the_non_english_app_document_language_as_a_fallback() {
    let core = Core::start_with_claude_managed_settings(SAFE_CLAUDE_MANAGED_SETTINGS);
    let mut owner = core.owner().await;
    let pair = Pair::claude(&core, &mut owner, false).await;
    seed(&core, json!({"document_language":"ru"}));
    start_pm(&mut owner, &pair.project, json!({"client":"claude_code"})).await;
    let launch = last_launch(&core);
    let instructions = told(&launch);
    assert!(
        instructions.contains("Use Russian if that file gives no clear language for this work."),
        "{instructions}"
    );
    assert!(instructions.contains("follow any explicit internal document language in the registered project's root AGENTS.md"), "{instructions}");
    assert!(
        instructions.contains("Speak with the owner in English"),
        "{instructions}"
    );
}
