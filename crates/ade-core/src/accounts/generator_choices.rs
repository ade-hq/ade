//! The account wire operations for the existing generator, layer and adoption.

use std::{
    collections::HashMap,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use ade_platform::{Environment, FileId, HostOs, host_os};
use serde_json::json;
use uuid::Uuid;

use super::{
    Home, Result, generator, get, invalid, projection::record_home, store_error, unusable,
};
use crate::{
    homes::{
        Feature, HomeFs, ProjectionError, Roots, StdFs,
        detect::{Detection, SourceHint},
        handover::{self, FirstProjection, Inputs, Review},
        layer::{
            LayerPaths,
            build::{LayerBuilder, Selection, list_items},
            check::{ChangedBy, CheckRequest, Checker, ItemState, ItemStatus},
            config::{Blocker, LayerSource},
            state::{self, LayerState, LineContext, LineState, StateStore, WriteOutcome},
        },
        manifest::{Manifest, ManifestStore},
        project::{Approvals, Engine, OwnerRoot, ProjectRequest},
        projector::{Pending, ProjectionState, StateName, StateStore as ProjectionStates},
        provision::{self, Failure, Step},
        rows::{HomeSpec, projection_features},
        rulesync::Runtime,
        service::Action,
        source::{RunnerGit, SourceRepo},
    },
    ipc::{Fault, error},
    store::{AccountRecord, Store},
    supervisor::Service,
    wire::{
        accounts::{
            AccountClient, AccountGenerator, GeneratorGetArgs, GeneratorHandover,
            GeneratorLayerAction, GeneratorLayerArgs, GeneratorLayerItem, GeneratorLayerPlan,
            GeneratorLayerResult, GeneratorOptions, GeneratorPreview, GeneratorPreviewArgs,
            GeneratorTarget, HomeOrigin, Projection,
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

impl FirstProjection for Service {
    fn start(&self, baseline: &Manifest, inputs: &Inputs) {
        let manifests = self.generator_manifests();
        let pending = manifests
            .active(&baseline.account_id)
            .is_ok_and(|active| active.is_some_and(|active| active.n == baseline.n));
        let approved = manifests
            .read_adoption(&baseline.account_id)
            .is_ok_and(|adoption| {
                adoption
                    .is_some_and(|(stored, approved)| stored == *baseline && approved == *inputs)
            });
        if pending
            && approved
            && let Some(store) = self.store_handle()
            && let Ok(record) = self.record(&store, &baseline.account_id)
        {
            // The ordinary S11-b path publishes the result and persists a client wait and what
            // the engine refused. A run that stopped before the engine is recorded here, or the
            // queued work would go on showing as a wait.
            let home = record_home(&record);
            if let Err(cause) = self.projection(&home, Action::Apply) {
                self.projection_did_not_run(&home, &cause, None);
            }
        }
    }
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
    requested_source: Option<PathBuf>,
}

impl Context {
    fn roots(&self) -> Roots {
        Roots {
            home: self.spec.root.clone(),
            user_home: self.spec.user_home.clone(),
        }
    }

    fn selected_source(&self) -> Result<&SourceHint> {
        self.requested_source
            .as_ref()
            .and_then(|dir| {
                generator::sources(&self.detection, &self.spec).find(|hint| &hint.dir == dir)
            })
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
        generator::hint(&detection, &spec).map(AccountGenerator::from)
    }

    fn generator_context(
        &self,
        store: &Mutex<Store>,
        account_id: &str,
        source: Option<&str>,
    ) -> Result<(AccountRecord, Context)> {
        let (row, accounts) = {
            let store = store.lock().expect("store poisoned");
            let row = get(&store, account_id)?;
            if row.profile_retired {
                return Err(unusable(account_id, "home_missing"));
            }
            (row, store.accounts().map_err(store_error)?)
        };
        if row.account.home.origin != HomeOrigin::Adopted {
            return Err(invalid("/args/account_id", "adopted_home_required"));
        }
        let home = self.inspect_home(
            &row.account.home.path,
            row.account.client,
            "account.generator",
        )?;
        if home.canonical != row.canonical || !home.file_id.same_object(&row.file_id) {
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
        let requested_source = if let Some(source) = source {
            let dir = fs
                .canonicalize(Path::new(source))
                .map_err(|_| invalid("/args/source", "rulesync_source_not_found"))?;
            let default_homes = AccountClient::REGISTERED
                .into_iter()
                .flat_map(|client| client.owner_paths(env.as_ref(), user_home));
            if homes.iter().any(|home| dir.starts_with(&home.root))
                || default_homes
                    .filter_map(|home| fs.canonicalize(&home).ok())
                    .any(|home| dir.starts_with(home))
            {
                return Err(invalid("/args/source", "rulesync_source_inside_account"));
            }
            Some(dir)
        } else {
            None
        };
        let detection = generator::detect(
            &self.platform,
            env.as_ref(),
            &homes,
            requested_source.as_slice(),
        );
        Ok((
            row,
            Context {
                spec,
                detection,
                fs,
                env,
                requested_source,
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
                .unwrap_or(OsStr::new("")),
        }
    }

    /// What the owner handed over before their Rulesync changed, while nothing of it is written
    /// (homes.md 1.5). Only then is a folder that ADE updates reviewed and handed over again.
    pub(super) fn unwritten_handover(
        &self,
        row: &AccountRecord,
    ) -> Result<Option<(Manifest, Inputs)>> {
        if row.account.projection != Projection::Ade
            || !self
                .projection_states()
                .read(&row.account.id)
                .map_err(projection_error)?
                .needs_new_review()
        {
            return Ok(None);
        }
        self.generator_manifests()
            .read_adoption(&row.account.id)
            .map_err(projection_error)
    }

    pub(crate) fn generator_options(
        &self,
        store: &Mutex<Store>,
        args: &GeneratorGetArgs,
    ) -> Result<GeneratorOptions> {
        // A new review starts from the source handed over, which may be one the owner named.
        let handed = if args.source.is_none() {
            let row = get(&store.lock().expect("store poisoned"), &args.account_id)?;
            self.unwritten_handover(&row)?
                .map(|(_, inputs)| inputs.source)
                .filter(|source| source.is_dir())
                .map(|source| path_text(&source))
        } else {
            None
        };
        let (_, context) = self.generator_context(
            store,
            &args.account_id,
            args.source.as_deref().or(handed.as_deref()),
        )?;
        let sources: Vec<_> = generator::sources(&context.detection, &context.spec).collect();
        let selected = if args.source.is_some() {
            Some(context.selected_source()?)
        } else {
            context
                .selected_source()
                .ok()
                .or_else(|| sources.first().copied())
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
                        blockers: plan
                            .blockers
                            .iter()
                            .map(|item| blocker(item).into())
                            .collect(),
                    }
                })
            })
            .transpose()
            .map_err(projection_error)?;
        let (evidence, signs) = generator::hint(&context.detection, &context.spec)
            .map(generator::Hint::into_lists)
            .unwrap_or_default();
        Ok(GeneratorOptions {
            evidence,
            signs: Some(signs),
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
        let (row, context) = self.generator_context(store, &args.account_id, Some(&args.source))?;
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
        let source = context.selected_source()?;
        let line_context = self.layer_context(&context, &source.dir);
        if args.action == GeneratorLayerAction::Check {
            if record.local_file.as_deref().and_then(Path::parent) != Some(source.dir.as_path()) {
                return Err(changed());
            }
            let runtime = self.generator_runtime()?;
            return Ok(layer_result("checked", Vec::new())
                .with_items(self.check_layer(&context, source, &record, &runtime)?));
        }
        let pass = || {
            self.lan
                .fence
                .pass(principal)
                .map_err(|_| Fault::CapabilityRevoked.into_error())
        };
        if args.action == GeneratorLayerAction::Disable {
            // Do not hold the phone's revocation lock during a possible download.
            drop(pass()?);
            if record.local_file.as_deref().and_then(Path::parent) != Some(source.dir.as_path()) {
                return Err(changed());
            }
            let (known, node_download_failed) =
                self.check_layer_for_change(&context, source, &record, host_os());
            let _pass = pass()?;
            let disabled = state::disable(paths, &context.fs, &known).map_err(projection_error)?;
            let mut result = match disabled.local_file {
                state::LocalFileOutcome::Changed(path) | state::LocalFileOutcome::Moved(path) => {
                    let mut retained = state_store.read().map_err(projection_error)?;
                    retained.revision = None;
                    retained.layer_hash = None;
                    state_store.write(&retained).map_err(projection_error)?;
                    layer_result("remove_line", vec![path_text(&path)])
                }
                _ => layer_result("off", Vec::new()),
            };
            result.node_download_failed = node_download_failed;
            result.items = disabled
                .remnants
                .into_iter()
                .map(|item| GeneratorLayerItem {
                    name: item.item.name,
                    path: path_text(&item.path),
                    state: if item.folded { "next_run" } else { "remnant" }.into(),
                })
                .collect();
            return Ok(result);
        }
        let layer_pass = pass()?;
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
        let mut result = self.with_git_context(store, |git| -> Result<GeneratorLayerResult> {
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
            let result = match outcome {
                WriteOutcome::Written { path, .. } => {
                    layer_result("written", vec![path_text(&path)])
                }
                WriteOutcome::Shown(_) => layer_result("shown", Vec::new()),
                WriteOutcome::OtherSourceActive(path) => {
                    return Ok(layer_result("other_source", vec![path_text(&path)]));
                }
                WriteOutcome::Changed | WriteOutcome::NotChosen => return Err(changed()),
            };
            state_store.record_build(&built).map_err(projection_error)?;
            Ok(result)
        })?;
        drop(_source);
        drop(layer_pass);
        if matches!(result.state.as_str(), "written" | "shown")
            && let Ok(record) = state_store.read()
        {
            let (items, node_download_failed) =
                self.check_layer_for_change(&context, source, &record, host_os());
            result = result.with_items(items);
            result.node_download_failed = node_download_failed;
        }
        Ok(result)
    }

    fn check_layer_for_change(
        &self,
        context: &Context,
        source: &SourceHint,
        record: &LayerState,
        host: HostOs,
    ) -> (Vec<ItemStatus>, bool) {
        let runtime = if host == HostOs::Windows {
            self.accounts.projections.finder(&self.platform).find()
        } else {
            provision::find_runtime(&self.platform).map_err(ProjectionError::from)
        };
        match runtime {
            Ok(runtime) => (
                self.check_layer(context, source, record, &runtime)
                    .unwrap_or_default(),
                false,
            ),
            Err(error) => (
                Vec::new(),
                error.runtime_failure == Some((Step::Node, Failure::DownloadFailed)),
            ),
        }
    }

    fn check_layer(
        &self,
        context: &Context,
        source: &SourceHint,
        record: &LayerState,
        runtime: &Runtime,
    ) -> Result<Vec<ItemStatus>> {
        let revision = record.revision.as_deref().ok_or_else(changed)?;
        let layer = LayerPaths::new(&*self.platform.paths).layer;
        let source = LayerSource::read(&context.fs, &source.dir).map_err(projection_error)?;
        let roots = owner_roots(&context.fs, &source, &layer)?;
        Checker {
            platform: &self.platform,
            fs: &context.fs,
            runtime,
        }
        .check(&CheckRequest {
            layer: &layer,
            revision,
            items: &list_items(&context.fs, &layer),
            source: &source,
            owner_roots: &roots,
            user_home: self.platform.paths.home(),
        })
        .map(|checked| checked.statuses)
        .map_err(projection_error)
    }

    pub(crate) fn generator_preview(
        &self,
        store: &Mutex<Store>,
        args: &GeneratorPreviewArgs,
    ) -> Result<GeneratorPreview> {
        let (row, context) = self.generator_context(store, &args.account_id, Some(&args.source))?;
        let handed = self.unwritten_handover(&row)?;
        if row.account.projection == Projection::Ade && handed.is_none() {
            return Err(invalid("/args/account_id", "home_already_managed"));
        }
        let source = context.selected_source()?;
        let layer_source = LayerSource::read(&context.fs, &source.dir).map_err(projection_error)?;
        let layer = LayerPaths::new(&*self.platform.paths).layer;
        let owner_roots = owner_roots(&context.fs, &layer_source, &layer)?;
        let features: Vec<_> = layer_source
            .features_for(context.spec.client)
            .into_iter()
            .filter(|feature| {
                *feature != Feature::Hooks
                    && projection_features(context.spec.client).contains(feature)
            })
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
                    scope: row.target.scope.name().into(),
                    kind: row.target.kind.name().into(),
                    size: row.size,
                    current_hash: row.current_hash.clone(),
                    generated_hash: row.generated_hash.clone(),
                    blocked: row.blocked,
                    chosen: !row.blocked
                        && handed
                            .as_ref()
                            .is_some_and(|(handed, _)| handed.entry(&row.target.id).is_some()),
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

    /// The runtime that the projection runs with, installed when it is missing (homes.md 1.11).
    fn generator_runtime(&self) -> Result<Runtime> {
        self.accounts
            .projections
            .finder(&self.platform)
            .find()
            .map_err(projection_error)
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
                    && row.file_id.same_object(&home.file_id)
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

    pub(super) fn queue_handover(&self, baseline: Manifest, inputs: &Inputs) -> Result<Manifest> {
        let baseline = self
            .generator_manifests()
            .write_adoption(baseline, inputs)
            .map_err(projection_error)?;
        let paths = &self.platform.paths;
        let states = ProjectionStates::new(paths.dirs().data.join("projection"), Arc::clone(paths));
        // The periodic S11-b pass can pick up the work if the core exits just after the row commits.
        states
            .write(
                &baseline.account_id,
                &ProjectionState {
                    state: StateName::Waiting,
                    pending: Some(Pending::Apply(baseline.revision.clone())),
                    ..ProjectionState::default()
                },
            )
            .map_err(projection_error)?;
        Ok(baseline)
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
            if let Some((baseline, _)) = manifests
                .read_adoption(&row.account.id)
                .map_err(projection_error)?
                && owned.last().is_none_or(|active| {
                    active.account_id != baseline.account_id || active.n != baseline.n
                })
            {
                owned.push(baseline);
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
    GeneratorLayerResult {
        state: state.into(),
        paths,
        items: Vec::new(),
        node_download_failed: false,
    }
}

impl GeneratorLayerResult {
    fn with_items(mut self, items: Vec<ItemStatus>) -> Self {
        self.items = items
            .into_iter()
            .map(|item| GeneratorLayerItem {
                name: item.item.name,
                path: path_text(&item.path),
                state: match item.state {
                    ItemState::Present => "present",
                    ItemState::Changed(ChangedBy::Owner) => "owner",
                    ItemState::Changed(_) => "changed",
                    ItemState::Missing => "missing",
                    ItemState::Unverified(_) => "unverified",
                }
                .into(),
            })
            .collect();
        self
    }
}

fn owner_roots(fs: &dyn HomeFs, source: &LayerSource, layer: &Path) -> Result<Vec<OwnerRoot>> {
    if source.his_roots().invalid {
        return Err(invalid("/args/source", "rulesync_source_roots_invalid"));
    }
    source
        .owner_roots(layer)
        .into_iter()
        .map(|tree| {
            let canonical = fs.canonicalize(&tree).map_err(|_| changed())?;
            if canonical != tree {
                return Err(invalid("/args/source", "rulesync_source_root_link"));
            }
            Ok(OwnerRoot {
                approved: canonical,
                tree,
            })
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        accounts::{new_account, projection::fixture},
        homes::{
            Scope, TargetId, TargetKind,
            handover::ReviewedTarget,
            hashing::{Probe, probe, sha256_hex},
            manifest::HandedTarget,
            projector::CLIENT_RUNNING,
        },
        store::Change,
        wire::{
            accounts::{AccountKind, ProjectionChoice, ProjectionStateName, UpdateArgs},
            common::{AuthScheme, PrincipalKind},
        },
    };

    const CLAUDE: &str = "01a254bc-f780-7004-8004-448000000006";
    const CODEX: &str = "01a254bc-f780-7004-8004-448000000007";
    const REVIEW: &str = "01a254bc-f780-7004-8004-448000000008";

    #[test]
    fn the_windows_layer_check_flags_only_a_node_download_failure() {
        struct OfflineRuntime(std::result::Result<Runtime, ProjectionError>);

        impl crate::homes::service::RulesyncFinder for OfflineRuntime {
            fn find(&self) -> std::result::Result<Runtime, ProjectionError> {
                self.0.clone()
            }
        }

        let created = fixture::created(&[CLAUDE]);
        let service = &created.service;
        let paths = &service.platform.paths;
        let folder = paths.home().join("rules");
        std::fs::create_dir_all(folder.join(".rulesync")).unwrap();
        std::fs::write(
            folder.join("rulesync.jsonc"),
            r#"{"targets":["claudecode"]}"#,
        )
        .unwrap();
        let folder = paths.canonicalize(&folder).unwrap().as_path().to_owned();
        let specs = generator::specs(&created.records, paths.home());
        let detection = generator::detect(
            &service.platform,
            None,
            &specs,
            std::slice::from_ref(&folder),
        );
        let context = Context {
            spec: specs.into_iter().next().unwrap(),
            detection,
            fs: StdFs::new(Arc::clone(paths)),
            env: None,
            requested_source: Some(folder),
        };
        let source = context.detection.sources.first().unwrap();
        let record = LayerState {
            revision: Some("a".repeat(40)),
            ..LayerState::default()
        };
        let runtime = Runtime::new(paths.home().join("node.exe"), paths.home().join("rulesync"));
        // An empty layer completes the comparison without executing Rulesync.
        assert!(
            service
                .check_layer(&context, source, &record, &runtime)
                .unwrap()
                .is_empty()
        );
        let failure = |step, failure| {
            let mut error = ProjectionError::new(crate::homes::Reason::Rulesync, "test failure");
            error.runtime_failure = Some((step, failure));
            Err(error)
        };
        for (result, expected) in [
            (failure(Step::Node, Failure::DownloadFailed), true),
            (failure(Step::Rulesync, Failure::DownloadFailed), false),
            (failure(Step::Node, Failure::DigestMismatch), false),
            (Ok(runtime), false),
        ] {
            created.set_runtime_finder(OfflineRuntime(result));
            let (items, node_download_failed) =
                service.check_layer_for_change(&context, source, &record, HostOs::Windows);
            assert!(items.is_empty());
            assert_eq!(node_download_failed, expected);
        }
    }

    /// The row is saved before the first write, so the answer and the account afterwards have to
    /// say that nothing was written, and why.
    #[test]
    fn a_handover_whose_first_write_failed_says_so_with_the_reason() {
        // Windows has no pinned Node yet (homes.md 1.11).
        if ade_platform::host_os() == ade_platform::HostOs::Windows {
            ade_platform::fixture_fs::left_out("Rulesync needs a pinned Windows Node build");
            return;
        }
        // The fixture's own account is one of Claude Code, and the store never changes the client of
        // an account: the one of Codex is a second account.
        for (id, client, no_launchers, reason) in [
            // No Rulesync is there: the engine refuses.
            (CLAUDE, AccountClient::ClaudeCode, false, "rulesync"),
            // The launchers of Codex cannot be made: the run stops before the engine.
            (CODEX, AccountClient::Codex, true, "io"),
        ] {
            let created = fixture::created(&[CLAUDE]);
            let service = &created.service;
            let paths = &service.platform.paths;
            if no_launchers {
                std::fs::write(paths.dirs().data.join("bin"), "").unwrap();
            }
            let mut record = created.records[0].clone();
            record.account.id = id.into();
            record.account.client = client;
            record.account.home.origin = HomeOrigin::Adopted;
            record.account.projection = Projection::External;
            let store = service.store_handle().unwrap();
            store
                .lock()
                .unwrap()
                .change_accounts(&[Change::PutAccount(&record)])
                .unwrap();

            let home = record.canonical.as_path();
            let file = home.join("notes.md");
            std::fs::write(&file, "apples\n").unwrap();
            let fs = StdFs::new(Arc::clone(paths));
            let Probe::Present { hash, mode } = probe(&fs, home, TargetKind::File, &file, None)
            else {
                panic!("the file of the fixture cannot be read");
            };
            let revision = "a".repeat(40);
            let review = Review {
                revision: revision.clone(),
                inputs: Inputs {
                    source: created.scratch.path().join("rules"),
                    source_revision: revision,
                    owner_roots: Vec::new(),
                    features: vec!["rules".into()],
                    generated_hashes: Vec::new(),
                },
                targets: vec![ReviewedTarget {
                    target: HandedTarget {
                        id: TargetId::file(path_text(&file)),
                        kind: TargetKind::File,
                        scope: Scope::AdoptedHome,
                    },
                    current_hash: Some(hash),
                    mode,
                    generated_hash: Some(sha256_hex(b"pears\n")),
                    size: None,
                    blocked: false,
                }],
                left_out: Vec::new(),
            };
            service.accounts.generator.reviews.lock().unwrap().insert(
                id.into(),
                SavedReview {
                    id: REVIEW.into(),
                    file_id: record.file_id.clone(),
                    review,
                },
            );
            let owner: Principal = serde_json::from_value(
                json!({"kind": PrincipalKind::Owner, "via": AuthScheme::Peer}),
            )
            .unwrap();
            let args: UpdateArgs = serde_json::from_value(json!({
                "account_id": id,
                "projection": "ade",
                "confirm_sole_writer": true,
                "handover": {"review": REVIEW, "targets": [0]},
            }))
            .unwrap();

            let account = service
                .update_account(&store, &owner, &args)
                .unwrap()
                .account;

            assert_eq!(account.projection, Projection::Ade);
            let answered = account.projection_state.unwrap();
            assert_eq!(answered.state, ProjectionStateName::Failed, "{reason}");
            assert_eq!(answered.reason.as_deref(), Some(reason));
            let kept = service.projection_states().read(id).unwrap();
            assert_eq!(kept.state, StateName::Failed, "{reason}");
            assert_eq!(kept.reason.as_deref(), Some(reason));
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "apples\n");
        }
    }

    /// The person changes their Rulesync while the first write waits for a client. Nothing is
    /// written then, and the same account is reviewed and handed over once more.
    #[test]
    fn a_rulesync_changed_before_the_first_write_is_reviewed_and_handed_over_again() {
        if ade_platform::host_os() != ade_platform::HostOs::Linux {
            ade_platform::fixture_fs::left_out(
                "the generator handover fixture is qualified only on Linux",
            );
            return;
        }
        let (service, _scratch) = fixture::real();
        let store = service.store_handle().unwrap();
        let user_home = service.platform.paths.home();
        let put = |path: &Path, text: &str| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let home = user_home.join(".claude");
        let fruit = home.join("rules/fruit.md");
        let nuts = home.join("rules/nuts.md");
        put(&fruit, "apples\n");
        // A folder that only the person can name: no detection looks there.
        let source = user_home.join("orchard");
        put(
            &source.join("rulesync.jsonc"),
            r#"{"targets": ["claudecode"], "features": ["rules"]}"#,
        );
        let own_rule = |name: &str, body: &str| {
            put(
                &source.join(format!(".rulesync/rules/{name}.md")),
                &format!("---\nroot: false\ntargets: [\"*\"]\ndescription: Food\n---\n{body}\n"),
            );
        };
        own_rule("fruit", "pears");

        let client = AccountClient::ClaudeCode;
        let folder = service
            .inspect_home(home.to_str().unwrap(), client, "test")
            .unwrap();
        let mut record = new_account(
            client,
            "Orchard".into(),
            AccountKind::Subscription,
            folder,
            0,
        );
        record.account.projection = Projection::External;
        let id = record.account.id.clone();
        store
            .lock()
            .unwrap()
            .change_accounts(&[Change::PutAccount(&record)])
            .unwrap();

        let owner: Principal =
            serde_json::from_value(json!({"kind": PrincipalKind::Owner, "via": AuthScheme::Peer}))
                .unwrap();
        let preview = || {
            let args: GeneratorPreviewArgs =
                serde_json::from_value(json!({"account_id": id, "source": source})).unwrap();
            service.generator_preview(&store, &args)
        };
        let row = |review: &GeneratorPreview, path: &Path| {
            let found = review
                .targets
                .iter()
                .find(|row| Path::new(&row.path) == path);
            let found = found.expect("the file is among those to hand over");
            assert!(!found.blocked);
            (found.id, found.chosen)
        };
        let hand_over = |review: &GeneratorPreview, target: usize| {
            let args: UpdateArgs = serde_json::from_value(json!({
                "account_id": id,
                "projection": "ade",
                "confirm_sole_writer": true,
                "handover": {"review": review.review, "targets": [target]},
            }))
            .unwrap();
            service
                .update_account(&store, &owner, &args)
                .map(|answer| answer.account)
        };

        // Any process that names this folder is a client at work, until its input closes.
        let mut at_work = std::process::Command::new("cat")
            .env("CLAUDE_CONFIG_DIR", &home)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let first = preview().unwrap();
        let (target, chosen) = row(&first, &fruit);
        assert!(!chosen, "nothing is ticked in the first review");
        let waiting = hand_over(&first, target).unwrap().projection_state.unwrap();
        assert_eq!(waiting.state, ProjectionStateName::Waiting);
        assert_eq!(waiting.reason.as_deref(), Some(CLIENT_RUNNING));
        // What waits is still the handover they approved.
        let refused = preview().map(|_| ()).unwrap_err();
        assert_eq!(refused.details["reason"], "home_already_managed");

        own_rule("fruit", "plums");
        own_rule("nuts", "walnuts");
        put(&nuts, "hazelnuts\n");
        drop(at_work.stdin.take());
        at_work.wait().unwrap();
        service.projection_tick();

        let asks_for_a_review = |when: &str, file: &str| {
            let kept = service.projection_states().read(&id).unwrap();
            assert_eq!(kept.state, StateName::Failed, "{when}");
            assert_eq!(kept.reason.as_deref(), Some("source_changed"), "{when}");
            assert_eq!(std::fs::read_to_string(&fruit).unwrap(), file, "{when}");
        };
        asks_for_a_review("the write that waited", "apples\n");

        // Their own Rulesync runs too: the check before a launch leaves the answer as it is, and
        // ADE's copy, asked for after a pause, ends in it again.
        put(&fruit, "cherries\n");
        drop(service.before_launch(&id));
        asks_for_a_review("the check of changed files", "cherries\n");
        let paused = service.projection_apply(&store, &id).unwrap().projection;
        assert_eq!(paused.state, ProjectionStateName::Paused);
        let restored = service
            .projection_resolve(
                &store,
                &id,
                &paused.pause.unwrap().pause_id,
                ProjectionChoice::Restore,
            )
            .map(|_| ())
            .unwrap_err();
        assert_eq!(restored.code, ErrorCode::ProjectionFailed);
        assert_eq!(restored.details["reason"], "source_changed");
        asks_for_a_review("the copy asked for", "cherries\n");

        let args: GeneratorGetArgs = serde_json::from_value(json!({"account_id": id})).unwrap();
        let options = service.generator_options(&store, &args).unwrap();
        assert_eq!(options.layer.unwrap().folder, path_text(&source));
        let again = preview().unwrap();
        let (target, chosen) = row(&again, &fruit);
        assert!(chosen, "what they chose before is ticked");
        assert!(!row(&again, &nuts).1, "what appeared since is not");
        let account = hand_over(&again, target).unwrap();
        assert_eq!(account.id, id);
        assert_eq!(account.projection, Projection::Ade);
        assert_eq!(
            account.projection_state.unwrap().state,
            ProjectionStateName::Ok
        );
        let written = std::fs::read_to_string(&fruit).unwrap();
        assert!(written.contains("plums") && !written.contains("cherries"));
        assert_eq!(std::fs::read_to_string(&nuts).unwrap(), "hazelnuts\n");

        // Once it is written, the folder is ADE's as any other.
        let refused = preview().map(|_| ()).unwrap_err();
        assert_eq!(refused.details["reason"], "home_already_managed");
        let refused = hand_over(&again, target).map(|_| ()).unwrap_err();
        assert_eq!(refused.code, ErrorCode::ProjectionNeedsConfirm);
    }
}
