//! The account wire operations for the existing generator, layer and adoption.

use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{Environment, FileId};
use serde_json::json;
use uuid::Uuid;

use super::{Home, Result, generator, get, invalid, platform_error, store_error};
use crate::{
    homes::{
        Feature, HomeFs, ProjectionError, Roots, StdFs,
        detect::{Detection, SourceHint},
        handover::{self, Inputs, Review},
        layer::{
            LayerPaths,
            build::{LayerBuilder, Selection},
            config::{Blocker, LayerSource},
            state::{self, LineContext, LineState, StateStore, WriteOutcome},
        },
        manifest::{Manifest, ManifestStore},
        project::{Approvals, Engine, OwnerRoot, ProjectRequest},
        rows::HomeSpec,
        rulesync::Runtime,
        source::{RunnerGit, SourceRepo},
    },
    ipc::{Fault, error, internal},
    store::{AccountRecord, Store},
    supervisor::Service,
    wire::{
        accounts::{
            AccountClient, AccountGenerator, GeneratorGetArgs, GeneratorHandover,
            GeneratorLayerAction, GeneratorLayerArgs, GeneratorLayerPlan, GeneratorLayerResult,
            GeneratorOptions, GeneratorPreview, GeneratorPreviewArgs, GeneratorTarget, HomeOrigin,
            Projection,
        },
        common::{Error, ErrorCode, Principal},
    },
};

#[derive(Default)]
pub(super) struct Choices {
    reviews: Mutex<HashMap<String, SavedReview>>,
    layer: Mutex<()>,
    source: Mutex<()>,
}

struct SavedReview {
    id: String,
    file_id: FileId,
    review: Review,
}

struct Context {
    spec: HomeSpec,
    detection: Detection,
    fs: StdFs,
    env: Option<Environment>,
}

impl Context {
    fn roots(&self) -> Roots {
        Roots {
            home: self.spec.root.clone(),
            user_home: self.spec.user_home.clone(),
        }
    }

    fn selected_source(&self, source: &str) -> Result<&SourceHint> {
        let path = Path::new(source);
        generator::sources(&self.detection, &self.spec)
            .find(|hint| hint.dir == path)
            .ok_or_else(|| invalid("/args/source", "rulesync_source_not_found"))
    }
}

impl Service {
    pub(super) fn generator_hint(
        &self,
        accounts: &[AccountRecord],
        client: AccountClient,
        home: &Home,
    ) -> Option<AccountGenerator> {
        let env = self.platform.shells.base_environment(false).ok();
        let user_home = self.platform.paths.home();
        let spec = generator::spec(client, home, user_home);
        let mut homes = generator::specs(accounts, user_home);
        if !homes
            .iter()
            .any(|known| known.root == spec.root && known.client == spec.client)
        {
            homes.push(spec.clone());
        }
        let detection = generator::detect(
            &self.platform,
            env.as_ref().map(|env| &env.env),
            &homes,
            &[],
        );
        generator::hint(&detection, &spec)
    }

    fn generator_context(
        &self,
        store: &Mutex<Store>,
        account_id: &str,
        source: Option<&str>,
    ) -> Result<(AccountRecord, Context)> {
        let (row, accounts) = {
            let store = store.lock().expect("store poisoned");
            (
                get(&store, account_id)?,
                store.accounts().map_err(store_error)?,
            )
        };
        if row.account.home.origin != HomeOrigin::Adopted {
            return Err(invalid("/args/account_id", "adopted_home_required"));
        }
        let home = self.inspect_home(
            &row.account.home.path,
            row.account.client,
            "account.generator",
        )?;
        if home.canonical != row.canonical || home.file_id != row.file_id {
            return Err(changed());
        }

        let user_home = self.platform.paths.home();
        let spec = generator::spec(row.account.client, &home, user_home);
        let paths = &self.platform.paths;
        let fs = StdFs::new(Arc::clone(paths));
        let env = self
            .platform
            .shells
            .base_environment(false)
            .ok()
            .map(|base| base.env);
        let homes = generator::specs(&accounts, user_home);
        let mut dirs = Vec::new();
        if let Some(source) = source {
            let dir = fs
                .canonicalize(Path::new(source))
                .map_err(|_| invalid("/args/source", "rulesync_source_not_found"))?;
            if homes.iter().any(|home| dir.starts_with(&home.root)) {
                return Err(invalid("/args/source", "rulesync_source_inside_account"));
            }
            dirs.push(dir);
        }
        let detection = generator::detect(&self.platform, env.as_ref(), &homes, &dirs);
        Ok((
            row,
            Context {
                spec,
                detection,
                fs,
                env,
            },
        ))
    }

    fn layer_context<'a>(&'a self, context: &'a Context, dir: &'a Path) -> LineContext<'a> {
        LineContext {
            paths: self.platform.paths.as_ref(),
            fs: &context.fs,
            shells: self.platform.shells.as_ref(),
            dir,
            path: context
                .env
                .as_ref()
                .and_then(|env| env.get(OsStr::new("PATH")))
                .unwrap_or_else(|| OsStr::new("")),
        }
    }

    pub(crate) fn generator_options(
        &self,
        store: &Mutex<Store>,
        args: &GeneratorGetArgs,
    ) -> Result<GeneratorOptions> {
        let (_, context) =
            self.generator_context(store, &args.account_id, args.source.as_deref())?;
        let sources: Vec<_> = generator::sources(&context.detection, &context.spec).collect();
        let selected = match &args.source {
            Some(source) => Some(context.selected_source(source)?),
            None => sources.first().copied(),
        };
        let _layer = self
            .accounts
            .generator
            .layer
            .lock()
            .expect("layer poisoned");
        let paths = &*self.platform.paths;
        let record = StateStore {
            paths,
            fs: &context.fs,
        }
        .read()
        .map_err(projection_error)?;
        let layer = selected
            .map(|source| {
                state::preview(&self.layer_context(&context, &source.dir)).map(|plan| {
                    GeneratorLayerPlan {
                        base: path_text(&plan.line.base_file),
                        folder: path_text(&plan.line.working_folder),
                        destination: path_text(&plan.line.local_file),
                        content: plan.line.content,
                        blockers: plan.blockers.iter().map(blocker).collect(),
                    }
                })
            })
            .transpose()
            .map_err(projection_error)?;
        Ok(GeneratorOptions {
            evidence: generator::hint(&context.detection, &context.spec)
                .map_or_else(Vec::new, |hint| hint.evidence),
            sources: sources
                .iter()
                .map(|source| path_text(&source.dir))
                .collect(),
            layer_on: selected.is_some_and(|source| {
                record.revision.is_some()
                    && record.local_file.as_deref().and_then(Path::parent)
                        == Some(source.dir.as_path())
            }),
            layer,
        })
    }

    pub(crate) fn generator_layer(
        &self,
        store: &Mutex<Store>,
        principal: &Principal,
        args: &GeneratorLayerArgs,
    ) -> Result<GeneratorLayerResult> {
        let (row, context) =
            self.generator_context(store, &args.account_id, args.source.as_deref())?;
        if args.action == GeneratorLayerAction::Add
            && row.account.projection != Projection::External
        {
            return Err(invalid("/args/account_id", "external_home_required"));
        }
        let _layer = self
            .accounts
            .generator
            .layer
            .lock()
            .expect("layer poisoned");
        let paths = &*self.platform.paths;
        let state_store = StateStore {
            paths,
            fs: &context.fs,
        };
        let record = state_store.read().map_err(projection_error)?;
        let source = context.selected_source(
            args.source
                .as_deref()
                .ok_or_else(|| invalid("/args/source", "rulesync_source_required"))?,
        )?;
        let line_context = self.layer_context(&context, &source.dir);
        let _pass = self
            .lan
            .fence
            .pass(principal)
            .map_err(|_| Fault::CapabilityRevoked.into_error())?;
        if args.action == GeneratorLayerAction::Disable {
            if record.local_file.as_deref().and_then(Path::parent) != Some(source.dir.as_path()) {
                return Err(changed());
            }
            let disabled = state::disable(paths, &context.fs, &[]).map_err(projection_error)?;
            return Ok(match disabled.local_file {
                state::LocalFileOutcome::Changed(path) | state::LocalFileOutcome::Moved(path) => {
                    layer_result("remove_line", vec![path_text(&path)])
                }
                _ => layer_result("off", Vec::new()),
            });
        }
        let destination = args
            .destination
            .as_deref()
            .ok_or_else(|| invalid("/args/destination", "layer_review_required"))?;
        let content = args
            .content
            .as_deref()
            .ok_or_else(|| invalid("/args/content", "layer_review_required"))?;
        let plan = state::preview(&line_context).map_err(projection_error)?;
        if Path::new(destination) != plan.line.local_file || content != plan.line.content {
            return Err(changed());
        }
        if (record.revision.is_some() || record.state == LineState::Written)
            && record
                .local_file
                .as_ref()
                .is_some_and(|file| file != &plan.line.local_file)
        {
            return Ok(layer_result(
                "other_source",
                record
                    .local_file
                    .iter()
                    .map(|file| path_text(file))
                    .collect(),
            ));
        }

        let _source = self
            .accounts
            .generator
            .source
            .lock()
            .expect("source poisoned");
        self.with_git_context(store, |git| {
            let git = RunnerGit(git.runner);
            let repo = SourceRepo::open(paths, &git).map_err(projection_error)?;
            let revision = repo.head().map_err(projection_error)?;
            let built = LayerBuilder {
                paths,
                fs: &context.fs,
                source: &repo,
            }
            .build(&revision, &Selection::All)
            .map_err(projection_error)?;
            let outcome = state::apply(
                &line_context,
                Some(state::Approved {
                    destination: Path::new(destination),
                    content,
                }),
            )
            .map_err(projection_error)?;
            state_store.record_build(&built).map_err(projection_error)?;
            Ok(match outcome {
                WriteOutcome::Written { path, .. } => {
                    layer_result("written", vec![path_text(&path)])
                }
                WriteOutcome::Shown(_) => layer_result("shown", Vec::new()),
                WriteOutcome::OtherSourceActive(path) => {
                    layer_result("other_source", vec![path_text(&path)])
                }
                WriteOutcome::Changed | WriteOutcome::NotChosen => return Err(changed()),
            })
        })
    }

    pub(crate) fn generator_preview(
        &self,
        store: &Mutex<Store>,
        args: &GeneratorPreviewArgs,
    ) -> Result<GeneratorPreview> {
        let (row, context) = self.generator_context(store, &args.account_id, Some(&args.source))?;
        if row.account.projection == Projection::Ade {
            return Err(invalid("/args/account_id", "home_already_managed"));
        }
        let source = context.selected_source(&args.source)?;
        let layer_source = LayerSource::read(&context.fs, &source.dir).map_err(projection_error)?;
        let layer = LayerPaths::new(&*self.platform.paths).layer;
        if layer_source.his_roots().invalid {
            return Err(invalid("/args/source", "rulesync_source_roots_invalid"));
        }
        let owner_roots = layer_source
            .owner_roots(&layer)
            .into_iter()
            .map(|tree| {
                let canonical = context.fs.canonicalize(&tree).map_err(|_| changed())?;
                if canonical != tree {
                    return Err(invalid("/args/source", "rulesync_source_root_link"));
                }
                Ok(OwnerRoot {
                    approved: canonical,
                    tree,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let features: Vec<_> = layer_source
            .features_for(context.spec.client)
            .into_iter()
            .filter(|feature| *feature != Feature::Hooks)
            .collect();
        if features.is_empty() {
            return Err(invalid("/args/source", "rulesync_source_has_no_features"));
        }
        let owned =
            self.owned_manifests(&store.lock().expect("store poisoned"), &args.account_id)?;
        let _source = self
            .accounts
            .generator
            .source
            .lock()
            .expect("source poisoned");
        let runtime = self.generator_runtime()?;
        let paths = &*self.platform.paths;
        let review = self.with_git_context(store, |git| {
            let git = RunnerGit(git.runner);
            let repo = SourceRepo::open(paths, &git).map_err(projection_error)?;
            let revision = repo.head().map_err(projection_error)?;
            let generated = Engine {
                platform: &self.platform,
                fs: &context.fs,
                runtime: &runtime,
                source: &repo,
            }
            .project(&ProjectRequest {
                account_id: &row.account.id,
                n: 0,
                client: context.spec.client,
                features: &features,
                revision: &revision,
                owner_trees: &owner_roots,
                home: &context.spec,
                approvals: &Approvals::default(),
                active: None,
            })
            .map_err(projection_error)?;
            let detected = context
                .detection
                .home(&context.spec.root)
                .map_or(&[][..], |report| report.targets.as_slice());
            Ok::<_, Error<ErrorCode>>(handover::review(
                &context.fs,
                &context.roots(),
                detected,
                &owned,
                generated,
                Inputs {
                    source: source.dir.clone(),
                    source_revision: revision,
                    owner_roots,
                    features: features
                        .iter()
                        .map(|feature| feature.name().to_owned())
                        .collect(),
                    generated_hashes: Vec::new(),
                },
            ))
        })?;
        let id = Uuid::now_v7().to_string();
        let result = GeneratorPreview {
            review: id.clone(),
            left_out: review.left_out.clone(),
            targets: review
                .targets
                .iter()
                .enumerate()
                .map(|(id, row)| GeneratorTarget {
                    id,
                    path: row.target.id.path.clone(),
                    key: row.target.id.key_path.clone(),
                    scope: row.target.scope.name(),
                    kind: row.target.kind.name(),
                    size: row.size,
                    current_hash: row.current_hash.clone(),
                    generated_hash: row.generated_hash.clone(),
                    blocked: row.blocked,
                })
                .collect(),
        };
        self.accounts
            .generator
            .reviews
            .lock()
            .expect("reviews poisoned")
            .insert(
                row.account.id,
                SavedReview {
                    id,
                    file_id: row.file_id,
                    review,
                },
            );
        Ok(result)
    }

    fn generator_runtime(&self) -> Result<Runtime> {
        tokio::runtime::Handle::current()
            .block_on(crate::homes::provision::ensure_runtime(&self.platform))
            .map_err(|cause| projection_error(cause.into()))
    }

    pub(super) fn approve_generator_handover(
        &self,
        store: &Store,
        row: &AccountRecord,
        choice: &GeneratorHandover,
    ) -> Result<(Manifest, Inputs)> {
        let paths = &self.platform.paths;
        let home =
            self.inspect_home(&row.account.home.path, row.account.client, "account.update")?;
        let fs = StdFs::new(Arc::clone(paths));
        let reviews = self
            .accounts
            .generator
            .reviews
            .lock()
            .expect("reviews poisoned");
        let saved = reviews
            .get(&row.account.id)
            .filter(|saved| {
                saved.id == choice.review
                    && saved.file_id == home.file_id
                    && row.file_id == home.file_id
                    && row.canonical == home.canonical
            })
            .ok_or_else(changed)?;
        let roots = Roots {
            home: row.canonical.as_path().to_owned(),
            user_home: paths.home().to_owned(),
        };
        let owned = self.owned_manifests(store, &row.account.id)?;
        handover::approve(
            &fs,
            &roots,
            &row.account.id,
            &saved.review,
            &choice.targets,
            &owned,
        )
        .map_err(projection_error)
    }

    pub(super) fn generator_manifests(&self) -> ManifestStore {
        let paths = &self.platform.paths;
        ManifestStore::new(paths.dirs().data.join("projection"), Arc::clone(paths))
    }

    fn owned_manifests(&self, store: &Store, account_id: &str) -> Result<Vec<Manifest>> {
        let mut owned = Vec::new();
        let manifests = self.generator_manifests();
        for row in store
            .accounts()
            .map_err(store_error)?
            .into_iter()
            .filter(|row| row.account.projection == Projection::Ade && row.account.id != account_id)
        {
            if let Some(manifest) = manifests
                .active(&row.account.id)
                .map_err(projection_error)?
            {
                owned.push(manifest);
            }
        }
        Ok(owned)
    }

    pub(super) fn clear_generator_review(&self, account_id: &str) {
        self.accounts
            .generator
            .reviews
            .lock()
            .expect("reviews poisoned")
            .remove(account_id);
    }
}

fn changed() -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "Review the generator files again",
        false,
        json!({"state": "generator_changed"}),
    )
}

pub(super) fn projection_error(cause: ProjectionError) -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "Could not prepare the generator choice",
        false,
        json!({"state": "generator_failed", "reason": cause.reason.name(), "item": cause.item}),
    )
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn layer_result(state: &'static str, paths: Vec<String>) -> GeneratorLayerResult {
    GeneratorLayerResult { state, paths }
}

fn blocker(blocker: &Blocker) -> &'static str {
    match blocker {
        Blocker::NoRootKey | Blocker::InvalidRoots | Blocker::RelativeEntry(_) => "roots",
        Blocker::SecondBaseFile(_) => "another_config",
        Blocker::ExistingLocalFile => "local_file",
        Blocker::GlobalKey(_) => "global",
        Blocker::VersionBelowMinimum(_) | Blocker::VersionUnknown => "version",
        Blocker::LayerNamed => "layer_named",
    }
}
