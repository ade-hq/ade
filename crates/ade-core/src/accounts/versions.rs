//! Last observed version for each resolved executable and its probe identity.

use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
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
pub(super) struct Cache(Mutex<HashMap<Key, Entry>>);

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
        let entries = self.0.lock().expect("version cache poisoned");
        let entry = entries.get(&(client.program(), program.to_owned()))?;
        (entry.observed.as_ref() == Some(&identity))
            .then(|| entry.version.clone())
            .flatten()
    }

    fn reserve(&self, key: &Key, identity: &Identity, force: bool) -> (Option<String>, bool) {
        let mut entries = self.0.lock().expect("version cache poisoned");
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
        let mut entries = self.0.lock().expect("version cache poisoned");
        let entry = entries.get_mut(key).expect("version probe was reserved");
        if entry.pending.as_ref() != Some(&identity) {
            return;
        }
        entry.pending = None;
        let Some(version) = result else {
            entry.observed = None;
            return;
        };
        entry.observed = Some(identity);
        if entry.version.as_ref() != Some(&version) {
            entry.version = Some(version.clone());
            publish(version);
        }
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
        tokio::task::spawn_blocking(move || {
            let paths = service.platform.paths.as_ref();
            let program = &key.1;
            let result = service.active_requests.try_read().ok().and_then(|_active| {
                let version = detection::version(
                    &service.platform,
                    &env,
                    program,
                    service.accounts.vendor_timeout,
                )?;
                (Identity::read(paths, program).as_ref() == Some(&identity)).then_some(version)
            });
            service
                .accounts
                .versions
                .complete(&key, identity, result, |version| {
                    service.hub.publish(
                        SubscriptionData::AccountClientVersionUpdated {
                            client,
                            program: program.to_string_lossy().into_owned(),
                            version: Some(version),
                        },
                        None,
                    );
                });
        });
    }
    cached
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
