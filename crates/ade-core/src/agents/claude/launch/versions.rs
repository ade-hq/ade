//! Keep a launch version tied to the files that actually answered it.

use std::{ffi::OsString, fs::Metadata};

use ade_platform::{FileId, same_file_revision};

use super::{
    AccountClient, Environment, LaunchSpec, LaunchVersion, Path, PathBuf, Platform, read_version,
    version_spec,
};

#[derive(Default)]
pub(crate) struct LaunchVersions {
    observed: Vec<Observation>,
    stale_carried: bool,
    after_replacement: bool,
}

struct Observation {
    request: LaunchSpec,
    expansion: Option<(PathBuf, Vec<OsString>)>,
    files: Vec<(PathBuf, Option<Revision>)>,
    answered: bool,
}

struct Revision {
    id: FileId,
    metadata: Metadata,
}

impl Revision {
    fn read(platform: &Platform, path: &Path) -> Option<Self> {
        Some(Self {
            id: platform.paths.file_id(path).ok()?,
            metadata: std::fs::metadata(path).ok()?,
        })
    }

    fn matches(&self, current: &Self) -> bool {
        self.id == current.id && same_file_revision(&self.metadata, &current.metadata)
    }
}

impl Observation {
    fn before(platform: &Platform, request: LaunchSpec, expanded: Option<&LaunchSpec>) -> Self {
        let mut paths = vec![request.program.clone()];
        if let Some(spec) = expanded {
            if spec.program != request.program {
                paths.push(spec.program.clone());
            }
            // Windows npm launchers can resolve to node.exe followed by the package's script.
            if let [.., script, _version] = spec.args.as_slice() {
                paths.push(PathBuf::from(script));
            }
        }
        Self {
            request,
            expansion: expanded.map(|spec| (spec.program.clone(), spec.args.clone())),
            files: paths
                .into_iter()
                .map(|path| {
                    let revision = Revision::read(platform, &path);
                    (path, revision)
                })
                .collect(),
            answered: false,
        }
    }

    fn current(&self, platform: &Platform) -> bool {
        let expanded = crate::clients::start::expand(platform, &self.request);
        let expansion = expanded
            .ok()
            .map(|spec| (spec.program.clone(), spec.args.clone()));
        self.expansion == expansion
            && self.files.iter().all(|(path, before)| {
                match (before, Revision::read(platform, path)) {
                    (Some(before), Some(current)) => before.matches(&current),
                    (None, None) => !self.answered,
                    _ => false,
                }
            })
    }
}

impl LaunchVersions {
    pub(crate) fn after_replacement() -> Self {
        Self {
            after_replacement: true,
            ..Self::default()
        }
    }

    pub(super) fn read(
        &mut self,
        platform: &Platform,
        program: &Path,
        cwd: &Path,
        env: &Environment,
        client: AccountClient,
    ) -> Option<String> {
        let request = version_spec(program, cwd, env);
        let expanded = crate::clients::start::expand(platform, &request).ok();
        let mut observation = Observation::before(platform, request.clone(), expanded.as_deref());
        let answer = expanded.and_then(|spec| read_version(platform, &spec, client));
        observation.answered = answer.is_some();
        self.observed.push(observation);
        answer
    }

    pub(super) fn carried(
        &mut self,
        platform: &Platform,
        program: &Path,
        cwd: &Path,
        env: &Environment,
        proof: Option<&LaunchVersion>,
        client: AccountClient,
    ) -> Option<String> {
        let proof = proof?;
        let request = version_spec(program, cwd, env);
        let expanded = crate::clients::start::expand(platform, &request).ok();
        let mut observation = Observation::before(platform, request.clone(), expanded.as_deref());
        if let Some(answer) = proof.for_program(platform, program) {
            observation.answered = true;
            self.observed.push(observation);
            Some(answer)
        } else if self.after_replacement {
            self.read(platform, program, cwd, env, client)
        } else {
            self.stale_carried = true;
            None
        }
    }

    pub(crate) fn current(&self, platform: &Platform) -> bool {
        !self.stale_carried
            && self
                .observed
                .iter()
                .all(|observed| observed.current(platform))
    }
}
