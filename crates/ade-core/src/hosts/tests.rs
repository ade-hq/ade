use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crate::{
    tasks::ci_receipts::tests::{FakeGh, REPOSITORY},
    wire::telemetry::CiStatus,
};

use super::*;

const INSTANCE: &str = "https://forge.example.com";
const REPO: &str = "team/repo";
const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

struct SecondHost(Arc<AtomicUsize>);

impl HostAdapter for SecondHost {
    fn kind(&self) -> HostKind {
        HostKind("test-forge")
    }

    fn bind(&self, remote: &str, url: &str) -> Option<ProjectBinding> {
        let repository_id = url.strip_prefix(INSTANCE)?.strip_prefix('/')?;
        Some(ProjectBinding {
            kind: self.kind(),
            instance_base: INSTANCE.into(),
            remote: remote.into(),
            repository_id: repository_id.into(),
            account_ref: Some("test-account".into()),
            web_url: url.into(),
        })
    }

    fn capability(&self, _binding: &ProjectBinding, operation: Operation) -> Capability {
        match operation {
            Operation::ListRuns => Capability::Supported,
            _ => Capability::Unsupported,
        }
    }

    fn connect<'a>(
        &self,
        _platform: &'a Platform,
        binding: &ProjectBinding,
    ) -> Result<Box<dyn HostSession + 'a>, HostError> {
        assert_eq!(binding.instance_base, INSTANCE);
        assert_eq!(binding.repository_id, REPO);
        assert_eq!(binding.remote, "upstream");
        assert_eq!(binding.account_ref.as_deref(), Some("test-account"));
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(SecondSession))
    }
}

struct SecondSession;

impl HostSession for SecondSession {
    fn list_runs(&self, binding: &ProjectBinding, branch: &str) -> Result<Vec<HostRun>, HostError> {
        Ok(vec![HostRun {
            id: Some("opaque-run".into()),
            summary: CiRun {
                number: 1,
                workflow: binding.repository_id.clone(),
                branch: branch.into(),
                head_sha: HEAD.into(),
                status: CiStatus::Passed,
                started_at: "2026-03-02T09:51:23Z".into(),
                duration_seconds: None,
                jobs: None,
            },
        }])
    }

    fn list_jobs(&self, _binding: &ProjectBinding, _run_id: &str) -> Result<Vec<CiJob>, HostError> {
        panic!("the registry dispatched an unsupported read")
    }
}

#[test]
fn registry_routes_each_binding_and_rejects_an_unsupported_operation_before_connecting() {
    let fixture = FakeGh::new([(
        format!("repos/{REPOSITORY}/actions/runs"),
        include_str!("../../tests/fixtures/ci_receipts/overview.json").into(),
    )]);
    let connections = Arc::new(AtomicUsize::new(0));
    let mut hosts = Registry::default();
    hosts
        .adapters
        .push(Box::new(SecondHost(connections.clone())));
    let github_url = format!("https://github.com/{REPOSITORY}.git");
    let github = hosts.bind("origin", Some(&github_url)).unwrap();
    let second_url = format!("{INSTANCE}/{REPO}");
    let binding = hosts.bind("upstream", Some(&second_url)).unwrap();

    let runs = hosts
        .overview(&fixture.platform, &github, vec!["main"])
        .unwrap();
    assert_eq!(runs[0].number, 9);
    assert_eq!(connections.load(Ordering::SeqCst), 0);

    let runs = hosts
        .overview(&fixture.platform, &binding, vec!["trunk"])
        .unwrap();
    assert_eq!(runs[0].workflow, REPO);
    assert_eq!(runs[0].branch, "trunk");
    assert!(runs[0].jobs.is_none());
    assert_eq!(connections.load(Ordering::SeqCst), 1);

    let result = hosts.read_commit_checks(
        &fixture.platform,
        Some(&binding),
        CommitChecks {
            project_id: "test-project",
            head: HEAD,
            policy: &TaskCiChecks::All,
            at: 0,
            cached: &[],
        },
    );
    assert!(matches!(
        result,
        Err(HostError::Unsupported(Operation::ReadCommitChecks))
    ));
    assert_eq!(connections.load(Ordering::SeqCst), 1);
}
