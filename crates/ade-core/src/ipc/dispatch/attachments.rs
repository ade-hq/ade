//! The current connection's attachment selection and its core-issued file receipts.

use std::{
    collections::HashMap,
    fs::{self, File, FileTimes},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

use ade_platform::{FileId, Paths, Platform, is_link, verify_open_regular};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::json;
use uuid::Uuid;

use super::Execution;
use crate::{
    events::ConnectionId,
    git::IsolatedReads,
    handover::{
        files::{check_ignored, check_untracked, directory, prepare_adehq},
        git_part::ReadGit,
    },
    ipc::{Fault, error, object},
    pty::{AttachmentCheckout, AttachmentDraft, AttachmentPaste, AttachmentTarget},
    supervisor::Service,
    wire::{
        attachments::{Args, File as DeclaredFile, PutResult, Receipt, Surface},
        common::{Error, ErrorCode, Principal},
        worktrees,
    },
};

const ROOT: &str = ".adehq/attachments";
const PART_PREFIX: &str = ".ade-upload-";
const FILE_PREFIX: &str = "attachment-";
const MIB: u64 = 1024 * 1024;
const MAIN_RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);
type Result<T> = std::result::Result<T, Error<ErrorCode>>;

type Slot = Arc<Mutex<Option<Selection>>>;

#[derive(Default)]
pub(crate) struct Uploads(Mutex<HashMap<ConnectionId, Slot>>);

struct Selection {
    id: Uuid,
    target: AttachmentTarget,
    binding: AttachmentDraft,
    dir: Arc<Directory>,
    files: Vec<Entry>,
}

struct Entry {
    declared: DeclaredFile,
    state: State,
}

enum State {
    Ready,
    Partial(Partial),
    Published(Published),
    Cancelled,
}

struct Published {
    receipt: Receipt,
    identity: FileId,
    attempted: bool,
}

struct Partial {
    dir: Arc<Directory>,
    id: Uuid,
    file: File,
    offset: u64,
    header: Vec<u8>,
}

struct Directory {
    platform: Arc<Platform>,
    checkout: AttachmentCheckout,
    identity: FileId,
}

impl Directory {
    fn valid(&self) -> io::Result<()> {
        verify_directory(self.platform.paths.as_ref(), &self.checkout)?;
        let current = self
            .platform
            .paths
            .file_id(&self.absolute())
            .map_err(io::Error::other)?;
        if !current.same_object(&self.identity) {
            return Err(io::Error::other("attachments directory identity changed"));
        }
        Ok(())
    }

    fn absolute(&self) -> PathBuf {
        self.checkout.root.as_path().join(ROOT)
    }
}

fn verify_checkout(paths: &dyn Paths, checkout: &AttachmentCheckout) -> io::Result<()> {
    let root = checkout.root.as_path();
    directory(root)?;
    let canonical = paths.canonicalize(root).map_err(io::Error::other)?;
    let identity = paths.file_id(root).map_err(io::Error::other)?;
    if canonical != checkout.root || !identity.same_object(&checkout.identity) {
        return Err(io::Error::other("checkout identity changed"));
    }
    Ok(())
}

fn verify_directory(paths: &dyn Paths, checkout: &AttachmentCheckout) -> io::Result<()> {
    verify_checkout(paths, checkout)?;
    directory(&checkout.root.as_path().join(".adehq"))?;
    directory(&checkout.root.as_path().join(ROOT))
}

fn storage() -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        "Cannot save attachments in this checkout",
        false,
        json!({"reason": "attachment_storage"}),
    )
}

fn conflict(reason: &str, message: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::Conflict,
        message,
        false,
        json!({"reason": reason}),
    )
}

fn invalid(reason: &str, message: &str) -> Error<ErrorCode> {
    error(
        ErrorCode::InvalidArgument,
        message,
        false,
        json!({"reason": reason}),
    )
}

fn lost() -> Error<ErrorCode> {
    conflict(
        "attachment_connection",
        "The attachment connection was closed",
    )
}

fn missing() -> Error<ErrorCode> {
    conflict(
        "attachment_expired",
        "This attachment selection has expired",
    )
}

fn pass<'a>(
    service: &'a Service,
    connection: ConnectionId,
    principal: &Principal,
) -> Result<crate::lan::Pass<'a>> {
    let pass = service
        .lan
        .fence
        .pass(principal)
        .map_err(|_| Fault::CapabilityRevoked.into_error())?;
    if !service.hub.is_open(connection) {
        return Err(lost());
    }
    Ok(pass)
}

fn read_git<'a>(service: &'a Service, root: &'a Path) -> ReadGit<'a> {
    ReadGit {
        runner: &service.git,
        root,
        deadline: Instant::now() + Duration::from_secs(4),
    }
}

fn valid_name(name: &str) -> bool {
    (1..=255).contains(&name.len())
        && !matches!(name, "." | "..")
        && !name
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '/' | '\\'))
}

fn limits(files: &[DeclaredFile]) -> Result<()> {
    // The wire schema rejects this count at /args before dispatch. Keep the bound here too.
    if !(1..=8).contains(&files.len()) {
        return Err(invalid(
            "attachment_count",
            "No more than 8 files at a time",
        ));
    }
    for file in files {
        if !valid_name(&file.name) {
            return Err(invalid("attachment_name", "The file name is invalid"));
        }
        if file.size > 32 * MIB {
            return Err(invalid("attachment_file_size", "The file exceeds 32 MB"));
        }
    }
    if files.iter().map(|file| file.size).sum::<u64>() > 64 * MIB {
        return Err(invalid(
            "attachment_total_size",
            "The files exceed 64 MB in total",
        ));
    }
    Ok(())
}

impl Uploads {
    pub(crate) fn disconnect(&self, connection: ConnectionId) {
        self.0
            .lock()
            .expect("attachment uploads poisoned")
            .remove(&connection);
    }

    pub(crate) fn ended(&self, service: &Service, terminal: &str, generation: u64) {
        let Some(runtime) = service.runtime_handle.get() else {
            return;
        };
        let slots: Vec<_> = self
            .0
            .lock()
            .expect("attachment uploads poisoned")
            .values()
            .cloned()
            .collect();
        for slot in slots {
            // An in-flight action that still holds the slot rechecks the generation at its next
            // effect. The terminal lifecycle must never wait for an upload holding that slot.
            if let Ok(mut active) = slot.try_lock()
                && active.as_ref().is_some_and(|selection| {
                    selection.target.terminal == terminal
                        && selection.target.generation == generation
                })
            {
                let selection = active.take();
                drop(runtime.spawn_blocking(move || drop(selection)));
            }
        }
    }

    pub(super) fn put(
        &self,
        service: &Service,
        connection: ConnectionId,
        principal: &Principal,
        args: &Args,
    ) -> Result<Execution> {
        let slot = {
            let mut connections = self.0.lock().expect("attachment uploads poisoned");
            if !service.hub.is_open(connection) {
                return Err(lost());
            }
            connections.entry(connection).or_default().clone()
        };
        let mut active = slot.lock().expect("attachment selection poisoned");
        if let Args::Begin {
            project_id,
            terminal_id,
            expect_generation,
            surface,
            files,
        } = args
        {
            if *surface != Surface::Terminal {
                return Err(invalid(
                    "attachment_surface",
                    "Attachments are available in the Terminal tab",
                ));
            }
            limits(files)?;
            if active.as_ref().is_some_and(|selection| {
                let current = service.pty.attachment_draft(service, &selection.target);
                current
                    .and_then(|draft| selection.binding.check(&draft))
                    .is_err()
            }) {
                active.take();
            }
            if active.as_ref().is_some_and(|selection| {
                selection
                    .files
                    .iter()
                    .any(|entry| matches!(entry.state, State::Ready | State::Partial(_)))
            }) {
                return Err(conflict(
                    "attachment_in_progress",
                    "Finish or cancel the current selection first",
                ));
            }
            let target = AttachmentTarget {
                project: project_id.clone(),
                terminal: terminal_id.clone(),
                generation: *expect_generation,
            };
            let draft = service.pty.attachment_draft(service, &target)?;
            let checkout = draft.checkout.clone();
            let paths = service.platform.paths.as_ref();
            verify_checkout(paths, &checkout).map_err(|_| storage())?;
            let _isolated = IsolatedReads::enter();
            let root = checkout.root.as_path();
            check_untracked(read_git(service, root), ROOT).map_err(|_| storage())?;
            verify_checkout(paths, &checkout).map_err(|_| storage())?;
            let effect = Effect {
                service,
                connection,
                principal,
                target: &target,
                binding: &draft,
            };
            let _pass = effect.before_write()?;
            prepare_adehq(root).map_err(|_| storage())?;
            drop(_pass);
            verify_checkout(paths, &checkout).map_err(|_| storage())?;
            directory(&root.join(".adehq")).map_err(|_| storage())?;
            let _pass = effect.before_write()?;
            let absolute = root.join(ROOT);
            paths.ensure_private_dir(&absolute).map_err(|_| storage())?;
            verify_directory(paths, &checkout).map_err(|_| storage())?;
            let identity = paths.file_id(&absolute).map_err(|_| storage())?;
            drop(_pass);
            effect.check()?;
            let dir = Arc::new(Directory {
                platform: service.platform.clone(),
                checkout,
                identity,
            });
            let id = Uuid::now_v7();
            *active = Some(Selection {
                id,
                target,
                binding: draft,
                dir,
                files: files
                    .iter()
                    .cloned()
                    .map(|declared| Entry {
                        declared,
                        state: State::Ready,
                    })
                    .collect(),
            });
            return Ok(Execution::Reply(object(PutResult::Begin {
                upload_id: id.to_string(),
            })));
        }

        let upload_id = match args {
            Args::Part { upload_id, .. }
            | Args::Finish { upload_id, .. }
            | Args::Cancel { upload_id, .. }
            | Args::Insert { upload_id, .. } => upload_id,
            Args::Begin { .. } => unreachable!("handled above"),
        };
        let mut selection = active.take().ok_or_else(missing)?;
        if Uuid::parse_str(upload_id).ok() != Some(selection.id) {
            *active = Some(selection);
            return Err(missing());
        }
        let target = selection.target.clone();
        let draft = service.pty.attachment_draft(service, &target)?;
        selection.binding.check(&draft)?;
        if selection.binding.session.is_none() {
            selection.binding.session = draft.session;
        }
        selection.dir.valid().map_err(|_| storage())?;
        let binding = selection.binding.clone();
        let effect = Effect {
            service,
            connection,
            principal,
            target: &target,
            binding: &binding,
        };
        let mut current = true;
        let result = (|| match args {
            Args::Part {
                index,
                offset,
                data,
                ..
            } => {
                let next = selection.part(&effect, *index, *offset, data)?;
                Ok(Execution::Reply(object(PutResult::Part {
                    next_offset: next,
                })))
            }
            Args::Finish { index, .. } => selection
                .finish(&effect, *index)
                .map(|receipt| Execution::Reply(object(PutResult::Finish(receipt)))),
            Args::Cancel { index, .. } => {
                let _pass = pass(service, connection, principal)?;
                if let Some(index) = index {
                    selection.entry(*index)?.state = State::Cancelled;
                } else {
                    current = false;
                }
                Ok(Execution::Reply(object(PutResult::Cancel {})))
            }
            Args::Insert {
                index,
                stream,
                expect_generation,
                path_only,
                explicit,
                ..
            } => {
                if *expect_generation != target.generation {
                    return Err(error(
                        ErrorCode::GenerationMismatch,
                        "The agent was restarted. Attach the file again",
                        false,
                        json!({"reason": "attachment_generation"}),
                    ));
                }
                let dir = selection.dir.clone();
                let State::Published(published) = &mut selection.entry(*index)?.state else {
                    return Err(missing());
                };
                if published.attempted {
                    return Err(conflict(
                        "attachment_uncertain",
                        "Check the terminal draft before inserting again",
                    ));
                }
                let path = &published.receipt.path;
                let metadata = fs::symlink_metadata(path).map_err(|_| storage())?;
                if !metadata.is_file()
                    || is_link(&metadata)
                    || !dir
                        .platform
                        .paths
                        .file_id(Path::new(path))
                        .is_ok_and(|identity| identity.same_object(&published.identity))
                    || metadata.len() != published.receipt.size
                {
                    return Err(storage());
                }
                let photo = published.receipt.media_type.starts_with("image/");
                if photo
                    && !*path_only
                    && !matches!(
                        published.receipt.media_type.as_str(),
                        "image/png" | "image/jpeg"
                    )
                {
                    return Err(conflict(
                        "attachment_image_format",
                        "This photo format can be shared as a file path",
                    ));
                }
                let data = reference(path, *path_only)?;
                let written = service.pty.insert_attachment(
                    service,
                    connection,
                    principal,
                    &target,
                    &binding,
                    AttachmentPaste {
                        stream: *stream,
                        data,
                        needs_image: photo && !*path_only,
                        automatic: !*explicit,
                    },
                )?;
                published.attempted = true;
                Ok(Execution::Input(written))
            }
            Args::Begin { .. } => unreachable!("handled above"),
        })();
        if result
            .as_ref()
            .is_err_and(|error| error.code == ErrorCode::GenerationMismatch)
        {
            current = false;
        }
        if current {
            *active = Some(selection);
        }
        result
    }

    pub(crate) fn reclaim(&self, service: &Service, startup: bool) {
        let Some(store) = service.store_handle() else {
            return;
        };
        let roots = {
            let store = store.lock().expect("store poisoned");
            let Ok(projects) = store.projects(false) else {
                return;
            };
            let mut roots = Vec::new();
            for project in projects {
                if startup && let Ok(trees) = store.worktrees(&project.id) {
                    roots.extend(trees.into_iter().filter_map(|tree| {
                        (tree.state == worktrees::State::Ready).then_some(())?;
                        Some((
                            AttachmentCheckout {
                                root: tree.canonical_path?,
                                identity: tree.file_id?,
                            },
                            false,
                        ))
                    }));
                }
                roots.push((
                    AttachmentCheckout {
                        root: project.canonical_path,
                        identity: project.file_id,
                    },
                    true,
                ));
            }
            roots
        };
        for (checkout, main) in roots {
            reclaim_checkout(service, &checkout, main, startup);
        }
    }
}

struct Effect<'a> {
    service: &'a Service,
    connection: ConnectionId,
    principal: &'a Principal,
    target: &'a AttachmentTarget,
    binding: &'a AttachmentDraft,
}

impl Effect<'_> {
    fn check(&self) -> Result<()> {
        let current = self
            .service
            .pty
            .attachment_draft(self.service, self.target)?;
        self.binding.check(&current)
    }

    fn before_write(&self) -> Result<crate::lan::Pass<'_>> {
        self.check()?;
        let pass = pass(self.service, self.connection, self.principal)?;
        self.binding.check_writer()?;
        Ok(pass)
    }
}

impl Selection {
    fn entry(&mut self, index: usize) -> Result<&mut Entry> {
        self.files
            .get_mut(index)
            .ok_or_else(|| invalid("attachment_index", "Invalid attachment index"))
    }

    fn part(
        &mut self,
        effect: &Effect<'_>,
        index: usize,
        offset: u64,
        encoded: &str,
    ) -> Result<u64> {
        let data = STANDARD
            .decode(encoded)
            .ok()
            .filter(|data| !data.is_empty() && data.len() as u64 <= MIB)
            .ok_or_else(|| invalid("attachment_part", "Invalid attachment part"))?;
        let dir = self.dir.clone();
        let entry = self.entry(index)?;
        let next = offset
            .checked_add(data.len() as u64)
            .filter(|next| *next <= entry.declared.size)
            .ok_or_else(|| {
                invalid(
                    "attachment_offset",
                    "The attachment part exceeds the declared size",
                )
            })?;
        if matches!(entry.state, State::Ready) && offset == 0 {
            entry.state = State::Partial(Partial::start(effect, dir.clone())?);
        }
        let State::Partial(staged) = &mut entry.state else {
            return Err(invalid(
                "attachment_offset",
                "The attachment part is out of order",
            ));
        };
        if offset != staged.offset {
            return Err(invalid(
                "attachment_offset",
                "The attachment part is out of order",
            ));
        }
        dir.valid().map_err(|_| storage())?;
        let _pass = effect.before_write()?;
        let sample = data.len().min(32 - staged.header.len());
        staged.header.extend_from_slice(&data[..sample]);
        if let Err(error) = check_image_size(&staged.header, entry.declared.size)
            .and_then(|_| staged.file.write_all(&data).map_err(|_| storage()))
        {
            entry.state = State::Cancelled;
            return Err(error);
        }
        drop(_pass);
        if let Err(error) = effect.check() {
            entry.state = State::Cancelled;
            return Err(error);
        }
        staged.offset = next;
        Ok(next)
    }

    fn finish(&mut self, effect: &Effect<'_>, index: usize) -> Result<Receipt> {
        let dir = self.dir.clone();
        let entry = self.entry(index)?;
        if let State::Published(published) = &entry.state {
            let _pass = effect.before_write()?;
            return Ok(published.receipt.clone());
        }
        if entry.declared.size == 0 && matches!(entry.state, State::Ready) {
            entry.state = State::Partial(Partial::start(effect, dir.clone())?);
        }
        let State::Partial(staged) = &mut entry.state else {
            return Err(missing());
        };
        if staged.offset != entry.declared.size {
            return Err(invalid("attachment_size", "The attachment is incomplete"));
        }
        let result = staged.publish(effect, &entry.declared);
        match result {
            Ok(published) => {
                let receipt = published.receipt.clone();
                entry.state = State::Published(published);
                Ok(receipt)
            }
            Err(error) => {
                entry.state = State::Cancelled;
                Err(error)
            }
        }
    }
}

fn partial_name(id: Uuid) -> String {
    format!("{PART_PREFIX}{id}.partial")
}

impl Partial {
    fn start(effect: &Effect<'_>, dir: Arc<Directory>) -> Result<Self> {
        let id = Uuid::now_v7();
        let name = partial_name(id);
        let relative = format!("{ROOT}/{name}");
        let _isolated = IsolatedReads::enter();
        check_ignored(
            read_git(effect.service, dir.checkout.root.as_path()),
            &relative,
        )
        .map_err(|_| storage())?;
        dir.valid().map_err(|_| storage())?;
        let _pass = effect.before_write()?;
        let file = effect
            .service
            .platform
            .paths
            .create_private_file(&dir.absolute().join(name))
            .map_err(|_| storage())?;
        Ok(Self {
            dir,
            id,
            file,
            offset: 0,
            header: Vec::new(),
        })
    }

    fn publish(&self, effect: &Effect<'_>, declared: &DeclaredFile) -> Result<Published> {
        let image = check_image_size(&self.header, declared.size)?;
        let (media_type, extension) =
            image.unwrap_or_else(|| ("application/octet-stream", extension(&declared.name)));
        let name = format!("{FILE_PREFIX}{}.{}", self.id, extension);
        let partial = partial_name(self.id);
        let _isolated = IsolatedReads::enter();
        let git = read_git(effect.service, self.dir.checkout.root.as_path());
        check_ignored(git, &format!("{ROOT}/{partial}")).map_err(|_| storage())?;
        check_ignored(git, &format!("{ROOT}/{name}")).map_err(|_| storage())?;
        self.dir.valid().map_err(|_| storage())?;
        let folder = self.dir.absolute();
        let staged = folder.join(partial);
        let destination = folder.join(name);
        let path = destination
            .to_str()
            .filter(|path| !path.chars().any(char::is_control))
            .ok_or_else(storage)?
            .to_owned();
        let metadata = fs::symlink_metadata(&staged).map_err(|_| storage())?;
        if !metadata.is_file() || is_link(&metadata) || metadata.len() != declared.size {
            return Err(storage());
        }
        let paths = effect.service.platform.paths.as_ref();
        let staged_path = paths.canonicalize(&staged).map_err(|_| storage())?;
        verify_open_regular(&self.file, &staged_path).map_err(|_| storage())?;
        let identity = paths.file_id(&staged).map_err(|_| storage())?;
        self.dir.valid().map_err(|_| storage())?;
        let _pass = effect.before_write()?;
        self.file
            .set_times(FileTimes::new().set_modified(SystemTime::now()))
            .map_err(|_| storage())?;
        drop(_pass);
        self.dir.valid().map_err(|_| storage())?;
        let _pass = effect.before_write()?;
        // The name becomes visible in one filesystem operation. An existing entry wins a collision.
        fs::hard_link(&staged, &destination).map_err(|_| storage())?;
        drop(_pass);
        if let Err(error) = effect.check() {
            if self.dir.valid().is_ok()
                && paths
                    .file_id(&destination)
                    .is_ok_and(|file| file.same_object(&identity))
            {
                let _ = fs::remove_file(&destination);
            }
            return Err(error);
        }
        Ok(Published {
            receipt: Receipt {
                file_id: self.id.to_string(),
                name: declared.name.clone(),
                size: declared.size,
                media_type: media_type.to_owned(),
                path,
            },
            identity,
            attempted: false,
        })
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        if self.dir.valid().is_ok() {
            let _ = fs::remove_file(self.dir.absolute().join(partial_name(self.id)));
        }
    }
}

fn check_image_size(data: &[u8], size: u64) -> Result<Option<(&'static str, &'static str)>> {
    let image = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if data.starts_with(b"\xff\xd8\xff") {
        Some(("image/jpeg", "jpg"))
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some(("image/gif", "gif"))
    } else if data.starts_with(b"RIFF") && data.get(8..12) == Some(b"WEBP") {
        Some(("image/webp", "webp"))
    } else if data.get(4..8) == Some(b"ftyp")
        && matches!(
            data.get(8..12),
            Some(b"heic" | b"heix" | b"hevc" | b"hevx" | b"mif1" | b"msf1")
        )
    {
        return Err(invalid(
            "attachment_photo_format",
            "Could not open the photo. Choose JPEG or PNG",
        ));
    } else if data.get(4..8) == Some(b"ftyp") && matches!(data.get(8..12), Some(b"avif" | b"avis"))
    {
        Some(("image/avif", "avif"))
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        Some(("image/tiff", "tiff"))
    } else if data.starts_with(b"BM") && data.get(6..10) == Some(b"\0\0\0\0") {
        Some(("image/bmp", "bmp"))
    } else {
        None
    };
    if image.is_some() && size > 10 * MIB {
        return Err(invalid("attachment_photo_size", "The photo exceeds 10 MB"));
    }
    Ok(image)
}

fn extension(name: &str) -> &str {
    name.rsplit_once('.')
        .map(|(_, extension)| extension)
        .filter(|extension| safe_extension(extension))
        .unwrap_or("bin")
}

fn safe_extension(extension: &str) -> bool {
    (1..=12).contains(&extension.len())
        && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
}

fn reference(path: &str, path_only: bool) -> Result<Vec<u8>> {
    let quoted = format!("'{}'", path.replace('\'', "'\\''"));
    // Backticks make the fallback a text reference in Codex, including when the file is an image.
    let text = if path_only {
        let longest = quoted
            .split(|ch| ch != '`')
            .map(str::len)
            .max()
            .unwrap_or(0);
        let fence = "`".repeat(longest + 1);
        format!("{fence}{quoted}{fence}")
    } else {
        quoted
    };
    let bytes = format!("\x1b[200~{text}\x1b[201~ ").into_bytes();
    if bytes.len() > 65_536 || path.chars().any(char::is_control) {
        return Err(storage());
    }
    Ok(bytes)
}

fn reclaim_checkout(service: &Service, checkout: &AttachmentCheckout, main: bool, startup: bool) {
    let paths = service.platform.paths.as_ref();
    if verify_directory(paths, checkout).is_err() {
        return;
    }
    let folder = checkout.root.as_path().join(ROOT);
    let Ok(entries) = fs::read_dir(&folder) else {
        return;
    };
    let _isolated = IsolatedReads::enter();
    let git = read_git(service, checkout.root.as_path());
    let mut checked_index = false;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let partial = startup && issued_name(name, PART_PREFIX, |extension| extension == "partial");
        let completed = main && issued_name(name, FILE_PREFIX, safe_extension);
        if !partial && !completed {
            continue;
        }
        let Ok(metadata) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        if !metadata.is_file() || is_link(&metadata) {
            continue;
        }
        let expired = completed
            && metadata
                .modified()
                .ok()
                .and_then(|at| at.elapsed().ok())
                .is_some_and(|age| age >= MAIN_RETENTION);
        if !partial && !expired {
            continue;
        }
        if !checked_index {
            if check_untracked(git, ROOT).is_err() {
                return;
            }
            checked_index = true;
        }
        if verify_directory(paths, checkout).is_ok() {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn issued_name(name: &str, prefix: &str, extension: impl FnOnce(&str) -> bool) -> bool {
    name.strip_prefix(prefix)
        .and_then(|suffix| suffix.split_once('.'))
        .is_some_and(|(id, ext)| {
            Uuid::parse_str(id).is_ok_and(|id| id.get_version_num() == 7) && extension(ext)
        })
}
