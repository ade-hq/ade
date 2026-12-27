//! Last observed version for each resolved executable and its probe identity.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex},
    time::{Duration, SystemTime},
};

use ade_platform::{Environment, FileId, Paths};

use super::detection;
use crate::{
    supervisor::Service,
    wire::{accounts::AccountClient, events::SubscriptionData},
};

type Key = (&'static str, PathBuf);

#[derive(Clone, PartialEq, Eq)]
struct Identity {
    file: FileId,
    len: u64,
    modified: Option<SystemTime>,
}

impl Identity {
    fn read(paths: &dyn Paths, program: &Path) -> Option<Self> {
        let metadata = fs::metadata(program).ok()?;
        Some(Self {
            file: paths.file_id(program).ok()?,
            len: metadata.len(),
            modified: metadata.modified().ok(),
        })
    }
}

#[derive(Default)]
pub(super) struct Cache {
    entries: Mutex<HashMap<Key, Entry>>,
    completed: Condvar,
}

#[derive(Default)]
struct Entry {
    observed: Option<Identity>,
    pending: Option<Identity>,
    version: Option<String>,
}

impl Cache {
    pub(super) fn observed(
        &self,
        paths: &dyn Paths,
        client: AccountClient,
        program: &Path,
    ) -> Option<String> {
        let identity = Identity::read(paths, program)?;
        let entries = self.entries.lock().expect("version cache poisoned");
        let entry = entries.get(&(client.program(), program.to_owned()))?;
        (entry.observed.as_ref() == Some(&identity))
            .then(|| entry.version.clone())
            .flatten()
    }

    fn reserve(&self, key: &Key, identity: &Identity, force: bool) -> (Option<String>, bool) {
        let mut entries = self.entries.lock().expect("version cache poisoned");
        let entry = entries.entry(key.clone()).or_default();
        let probe = entry.pending.as_ref() != Some(identity)
            && (force || entry.observed.as_ref() != Some(identity));
        if probe {
            entry.pending = Some(identity.clone());
        }
        (entry.version.clone(), probe)
    }

    fn complete(
        &self,
        key: &Key,
        identity: Identity,
        result: Option<String>,
        publish: impl FnOnce(String),
    ) {
        self.finish(key, identity, result, false, |result| {
            if let Some(version) = result {
                publish(version);
            }
        });
    }

    fn finish(
        &self,
        key: &Key,
        identity: Identity,
        result: Option<String>,
        remember_silence: bool,
        publish: impl FnOnce(Option<String>),
    ) {
        let mut entries = self.entries.lock().expect("version cache poisoned");
        let entry = entries.get_mut(key).expect("version probe was reserved");
        if entry.pending.as_ref() != Some(&identity) {
            return;
        }
        entry.pending = None;
        self.completed.notify_all();
        if result.is_none() && !remember_silence {
            entry.observed = None;
            return;
        }
        let new_file = entry.observed.as_ref() != Some(&identity);
        entry.observed = Some(identity);
        if entry.version != result || (remember_silence && new_file) {
            entry.version.clone_from(&result);
            publish(result);
        }
    }

    fn wait(&self, key: &Key, identity: &Identity, timeout: Duration) {
        let entries = self.entries.lock().expect("version cache poisoned");
        drop(
            self.completed
                .wait_timeout_while(entries, timeout, |entries| {
                    entries.get(key).and_then(|entry| entry.pending.as_ref()) == Some(identity)
                })
                .expect("version cache poisoned"),
        );
    }
}

pub(super) fn read(
    service: &Arc<Service>,
    client: AccountClient,
    program: &Path,
    env: &Environment,
    force: bool,
) -> Option<String> {
    let identity = Identity::read(service.platform.paths.as_ref(), program)?;
    let key = (client.program(), program.to_owned());
    let (cached, probe) = service.accounts.versions.reserve(&key, &identity, force);
    if probe {
        let service = service.clone();
        let env = env.clone();
        let timeout = if client == AccountClient::OpenCode2 {
            Duration::from_secs(2)
        } else {
            service.accounts.vendor_timeout
        };
        tokio::task::spawn_blocking(move || {
            if let Ok(_active) = service.active_requests.try_read() {
                probe_version(&service, client, &key, identity, &env, timeout);
            } else {
                service
                    .accounts
                    .versions
                    .complete(&key, identity, None, |_| {});
            }
        });
    }
    cached
}

pub(super) enum OpenCodeVersion {
    Checking,
    Unknown,
    Named(String),
}

/// A version lookup for detection has no wait. Silence is cached for this executable's identity.
pub(super) fn read_opencode(
    service: &Arc<Service>,
    program: &Path,
    env: &Environment,
    probe: bool,
    force: bool,
) -> OpenCodeVersion {
    let client = AccountClient::OpenCode2;
    if probe {
        read(service, client, program, env, force);
    }
    let Some(identity) = Identity::read(service.platform.paths.as_ref(), program) else {
        return OpenCodeVersion::Unknown;
    };
    let key = (client.program(), program.to_owned());
    let entries = service
        .accounts
        .versions
        .entries
        .lock()
        .expect("version cache poisoned");
    match entries.get(&key) {
        Some(entry) if entry.observed.as_ref() == Some(&identity) => entry
            .version
            .clone()
            .map_or(OpenCodeVersion::Unknown, OpenCodeVersion::Named),
        _ => OpenCodeVersion::Checking,
    }
}

/// A locked caller only checks the executable identities already qualified.
pub(super) fn opencode_program(
    service: &Service,
    env: &Environment,
    budget: Option<Duration>,
) -> Option<(PathBuf, String)> {
    let client = AccountClient::OpenCode2;
    if !client.definition().launch_available {
        return None;
    }
    crate::clients::start::opencode_candidates(&service.platform, env).find_map(|path| {
        let version = if let Some(budget) = budget {
            verified_program(service, client, path.clone(), env, budget)
        } else {
            service
                .accounts
                .versions
                .observed(service.platform.paths.as_ref(), client, &path)
        }?;
        crate::agents::opencode::pinned(&version).then_some((path, version))
    })
}

/// Called by a blocking catalogue request which already holds the active-request guard.
pub(super) fn verified(
    service: &Service,
    client: AccountClient,
    env: &Environment,
    budget: Duration,
) -> Option<String> {
    let program = detection::program(&service.platform, client, env)?;
    verified_program(service, client, program, env, budget)
}

/// The version of one named program, from the same cache.
pub(super) fn verified_program(
    service: &Service,
    client: AccountClient,
    program: PathBuf,
    env: &Environment,
    budget: Duration,
) -> Option<String> {
    let key = (client.program(), program);
    let paths = service.platform.paths.as_ref();
    let cache = &service.accounts.versions;
    if let Some(version) = cache.observed(paths, client, &key.1) {
        return Some(version);
    }
    let identity = Identity::read(paths, &key.1)?;
    let (_, probe) = cache.reserve(&key, &identity, false);
    if probe {
        let timeout = budget
            .saturating_sub(super::probe::STOP_GRACE)
            .min(service.accounts.vendor_timeout);
        probe_version(service, client, &key, identity, env, timeout);
    } else {
        cache.wait(&key, &identity, budget);
    }
    cache.observed(paths, client, &key.1)
}

fn probe_version(
    service: &Service,
    client: AccountClient,
    key: &Key,
    identity: Identity,
    env: &Environment,
    timeout: Duration,
) {
    let program = &key.1;
    let probe = if client == AccountClient::OpenCode2 {
        detection::opencode_version
    } else {
        detection::version
    };
    let result = probe(&service.platform, env, program, timeout).filter(|_| {
        Identity::read(service.platform.paths.as_ref(), program).as_ref() == Some(&identity)
    });
    let publish = |version| {
        service.hub.publish(
            SubscriptionData::AccountClientVersionUpdated {
                client,
                program: program.to_string_lossy().into_owned(),
                version,
            },
            None,
        );
    };
    let cache = &service.accounts.versions;
    if client == AccountClient::OpenCode2 {
        cache.finish(key, identity, result, true, publish);
    } else {
        cache.complete(key, identity, result, |version| publish(Some(version)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ade_platform::fake::{self, FakeConfig};

    fn fixture() -> (tempfile::TempDir, Arc<dyn Paths>, Key, Identity) {
        let home = tempfile::tempdir().unwrap();
        let (platform, _) = fake::platform(FakeConfig::new(home.path())).unwrap();
        let program = home.path().join("codex");
        fs::write(&program, "first executable").unwrap();
        let identity = Identity::read(platform.paths.as_ref(), &program).unwrap();
        (home, platform.paths, ("codex", program), identity)
    }

    fn finish(cache: &Cache, key: &Key, identity: Identity, version: &str) {
        cache.complete(key, identity, Some(version.into()), |_| {});
    }

    #[test]
    fn cache_hit_reuses_the_version_and_coalesces_an_inflight_probe() {
        let (_home, _paths, key, identity) = fixture();
        let cache = Cache::default();
        assert_eq!(cache.reserve(&key, &identity, false), (None, true));
        assert_eq!(cache.reserve(&key, &identity, false), (None, false));
        cache.complete(&key, identity.clone(), None, |_| {
            panic!("a failed probe must not publish a version");
        });
        assert_eq!(cache.reserve(&key, &identity, false), (None, true));
        finish(&cache, &key, identity.clone(), "1.2.3");
        assert_eq!(
            cache.reserve(&key, &identity, false),
            (Some("1.2.3".into()), false)
        );
    }

    #[test]
    fn replacement_at_the_same_path_refreshes_the_cached_version() {
        let (home, paths, key, identity) = fixture();
        let cache = Cache::default();
        assert!(cache.reserve(&key, &identity, false).1);
        finish(&cache, &key, identity.clone(), "1.2.3");
        let replacement = home.path().join("replacement");
        fs::write(&replacement, "replacement").unwrap();
        fs::rename(&replacement, &key.1).unwrap();
        let updated = Identity::read(paths.as_ref(), &key.1).unwrap();
        assert!(identity != updated);
        assert_eq!(
            cache.reserve(&key, &updated, false),
            (Some("1.2.3".into()), true)
        );

        let mut reported = None;
        cache.complete(&key, updated.clone(), Some("2.0.0".into()), |version| {
            reported = Some(version);
        });
        assert_eq!(reported.as_deref(), Some("2.0.0"));
        assert_eq!(
            cache.reserve(&key, &updated, false),
            (Some("2.0.0".into()), false)
        );
    }

    #[test]
    fn rescan_forces_a_refresh_of_the_same_binary() {
        let (_home, _paths, key, identity) = fixture();
        let cache = Cache::default();
        assert!(cache.reserve(&key, &identity, false).1);
        finish(&cache, &key, identity.clone(), "1.2.3");
        assert_eq!(
            cache.reserve(&key, &identity, true),
            (Some("1.2.3".into()), true)
        );
        cache.complete(&key, identity.clone(), None, |_| {
            panic!("a failed rescan must not publish a version");
        });
        assert_eq!(
            cache.reserve(&key, &identity, false),
            (Some("1.2.3".into()), true)
        );
    }
}
