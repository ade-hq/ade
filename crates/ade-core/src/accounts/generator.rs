//! Account-side choices for homes that have an existing writer.

use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
};

use ade_platform::Environment;

use super::Home;
use crate::{
    homes::{
        Client, Owner, StdFs,
        detect::{self, DetectInput, Detection, SourceHint},
        rows::{HomeClass, HomeSpec},
    },
    store::AccountRecord,
    wire::accounts::{AccountClient, AccountGenerator, GeneratorName, HomeLocation, HomeOrigin},
};

pub(super) fn client(client: AccountClient) -> Client {
    match client {
        AccountClient::ClaudeCode => Client::ClaudeCode,
        AccountClient::Codex => Client::Codex,
        AccountClient::QwenCode => Client::QwenCode,
        AccountClient::Antigravity => Client::Antigravity,
    }
}

pub(super) fn spec(client_kind: AccountClient, home: &Home, user_home: &Path) -> HomeSpec {
    HomeSpec {
        client: client(client_kind),
        class: if home.location == HomeLocation::ClientDefault {
            HomeClass::AdoptedPlain
        } else {
            HomeClass::AdoptedOther
        },
        root: home.canonical.as_path().to_owned(),
        user_home: user_home.to_owned(),
    }
}

pub(super) fn specs(accounts: &[AccountRecord], user_home: &Path) -> Vec<HomeSpec> {
    accounts
        .iter()
        .map(|row| HomeSpec {
            client: client(row.account.client),
            class: if row.account.home.origin == HomeOrigin::Created {
                HomeClass::Created
            } else if row.account.home.location == HomeLocation::ClientDefault {
                HomeClass::AdoptedPlain
            } else {
                HomeClass::AdoptedOther
            },
            root: row.canonical.as_path().to_owned(),
            user_home: user_home.to_owned(),
        })
        .collect()
}

pub(super) fn detect(
    platform: &ade_platform::Platform,
    env: Option<&Environment>,
    homes: &[HomeSpec],
    source_dirs: &[PathBuf],
) -> Detection {
    let fs = StdFs::new(Arc::clone(&platform.paths));
    let xdg = env
        .and_then(|env| env.get(OsStr::new("XDG_CONFIG_HOME")))
        .map(Path::new)
        .filter(|path| path.is_absolute());
    detect::detect(&DetectInput {
        fs: &fs,
        user_home: platform.paths.home(),
        xdg_config_home: xdg,
        extra_source_dirs: source_dirs,
        homes,
        manifests: &[],
    })
}

pub(super) fn sources<'a, 'b>(
    detection: &'a Detection,
    home: &'b HomeSpec,
) -> impl Iterator<Item = &'a SourceHint> + use<'a, 'b> {
    detection.sources.iter().filter(move |source| {
        if !source.targets.contains(&home.client) {
            return false;
        }
        if source.global != Some(false) && home.class == HomeClass::AdoptedPlain {
            return true;
        }
        let prefix = format!("Rulesync source {} writes ", source.dir.display());
        detection.home(&home.root).is_some_and(|report| {
            report
                .targets
                .iter()
                .any(|target| target.evidence.iter().any(|line| line.starts_with(&prefix)))
        })
    })
}

pub(super) fn hint(detection: &Detection, home: &HomeSpec) -> Option<AccountGenerator> {
    let mut rulesync = false;
    let mut evidence = Vec::new();
    if let Some(report) = detection.home(&home.root) {
        for target in &report.targets {
            if target.owner == Owner::Ade {
                continue;
            }
            for line in &target.evidence {
                rulesync |= !line.starts_with("link ");
                if !evidence.contains(line) {
                    evidence.push(line.clone());
                }
            }
        }
    }
    for source in sources(detection, home) {
        rulesync = true;
        let label = format!("Rulesync: {}", source.dir.display());
        if !evidence.contains(&label) {
            evidence.push(label);
        }
    }
    evidence.retain(|line| line.chars().count() <= 512);
    evidence.truncate(16);
    (rulesync || !evidence.is_empty()).then_some(AccountGenerator {
        name: if rulesync {
            GeneratorName::Rulesync
        } else {
            GeneratorName::Unknown
        },
        evidence,
    })
}
