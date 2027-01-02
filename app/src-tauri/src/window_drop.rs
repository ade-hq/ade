//! Files dropped on the main window, for the page's attachments (ADE-1206).
//!
//! The page learns where a drag is, and of a drop its id and the number of files. It may claim
//! the last drop once: only then are the files looked at, and those within the attachment limits
//! are opened. Bytes are served from these open files alone, in order, up to the size they had
//! when they were opened. A path never reaches the page, and the page never names one.

use std::{
    collections::HashMap,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use serde::Serialize;
use tauri::{
    DragDropEvent, Manager, PhysicalPosition, State, Webview, Window,
    ipc::{Channel, Response},
};
use uuid::Uuid;

const MIB: u64 = 1024 * 1024;
const REFUSED: &str = "The dropped files are not available";

/// The limits of `attachment.put`, held before a file is read.
#[derive(Clone, Copy)]
struct Caps {
    files: usize,
    file: u64,
    total: u64,
    part: u64,
}

const CAPS: Caps = Caps {
    files: 8,
    file: 32 * MIB,
    total: 64 * MIB,
    part: MIB,
};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Signal {
    Over {
        x: f64,
        y: f64,
    },
    Leave,
    Drop {
        x: f64,
        y: f64,
        drop: String,
        count: usize,
    },
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Folder,
    Unreadable,
    Large,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Entry {
    File { name: String, size: u64 },
    Refused { name: String, refused: Refusal },
}

struct Opened {
    file: File,
    size: u64,
    next: u64,
}

#[derive(Default)]
struct Claimed {
    files: Vec<Option<Opened>>,
    served: u64,
}

#[derive(Default)]
struct Drops {
    channel: Option<Channel<Signal>>,
    /// The drag now over the window carries a file.
    offered: bool,
    unclaimed: Option<(String, Vec<PathBuf>)>,
    claimed: HashMap<String, Claimed>,
}

#[derive(Clone, Default)]
pub struct WindowDrops(Arc<Mutex<Drops>>);

impl WindowDrops {
    fn drops(&self) -> MutexGuard<'_, Drops> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn window_destroyed(&self) {
        let previous = std::mem::take(&mut *self.drops());
        close_files(previous);
    }
}

// Even closing a file can wait on its filesystem. The window thread only detaches it.
fn close_files(previous: Drops) {
    if !previous.claimed.is_empty() {
        let _worker = tauri::async_runtime::spawn_blocking(move || drop(previous));
    }
}

fn point(position: PhysicalPosition<f64>, scale: f64, physical: bool) -> (f64, f64) {
    if physical && scale.is_finite() && scale > 0.0 {
        (position.x / scale, position.y / scale)
    } else {
        (position.x, position.y)
    }
}

fn files(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths
        .iter()
        .filter(|path| path.is_absolute())
        .cloned()
        .collect()
}

fn name(path: &Path) -> String {
    path.file_name().map_or_else(
        || "file".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn open(path: &Path, caps: Caps) -> Result<Opened, Refusal> {
    let found = std::fs::metadata(path).map_err(|_| Refusal::Unreadable)?;
    if found.is_dir() {
        return Err(Refusal::Folder);
    }
    if !found.is_file() {
        return Err(Refusal::Unreadable);
    }
    if found.len() > caps.file {
        return Err(Refusal::Large);
    }
    let file = File::open(path).map_err(|_| Refusal::Unreadable)?;
    // The open file answers for what is served: the path may name another one by now.
    let held = file.metadata().map_err(|_| Refusal::Unreadable)?;
    if !held.is_file() {
        return Err(Refusal::Unreadable);
    }
    if held.len() > caps.file {
        return Err(Refusal::Large);
    }
    Ok(Opened {
        file,
        size: held.len(),
        next: 0,
    })
}

impl Drops {
    fn watch(&mut self, channel: Channel<Signal>) -> Self {
        // A page that starts to listen holds nothing of the page before it.
        std::mem::replace(
            self,
            Self {
                channel: Some(channel),
                ..Self::default()
            },
        )
    }

    fn event(
        &mut self,
        event: &DragDropEvent,
        scale: f64,
        physical: bool,
        id: impl FnOnce() -> String,
    ) -> Option<Signal> {
        match event {
            DragDropEvent::Enter { paths, position } => {
                self.unclaimed = None;
                let was_offered = self.offered;
                self.offered = paths.iter().any(|path| path.is_absolute());
                if !self.offered {
                    return was_offered.then_some(Signal::Leave);
                }
                let (x, y) = point(*position, scale, physical);
                Some(Signal::Over { x, y })
            }
            DragDropEvent::Over { position } => {
                let (x, y) = point(*position, scale, physical);
                self.offered.then_some(Signal::Over { x, y })
            }
            DragDropEvent::Drop { paths, position } => {
                let was_offered = std::mem::take(&mut self.offered);
                self.unclaimed = None;
                let files = files(paths);
                if files.is_empty() {
                    return was_offered.then_some(Signal::Leave);
                }
                let (x, y) = point(*position, scale, physical);
                let drop = id();
                let count = files.len();
                self.unclaimed = Some((drop.clone(), files));
                Some(Signal::Drop { x, y, drop, count })
            }
            DragDropEvent::Leave => std::mem::take(&mut self.offered).then_some(Signal::Leave),
            _ => None,
        }
    }
}

impl WindowDrops {
    fn claim(&self, drop: &str, caps: Caps) -> Option<Vec<Entry>> {
        self.claim_with(drop, caps, open)
    }

    fn claim_with(
        &self,
        drop: &str,
        caps: Caps,
        open_file: impl Fn(&Path, Caps) -> Result<Opened, Refusal>,
    ) -> Option<Vec<Entry>> {
        let paths = {
            let mut drops = self.drops();
            if drops.unclaimed.as_ref()?.0 != drop {
                return None;
            }
            let (id, paths) = drops.unclaimed.take()?;
            if paths.len() > caps.files {
                return Some(Vec::new());
            }
            // A release, a new watch or window destruction removes this reservation.
            drops.claimed.insert(id, Claimed::default());
            paths
        };
        let mut entries = Vec::with_capacity(paths.len());
        let mut files = Vec::with_capacity(paths.len());
        for path in &paths {
            let name = name(path);
            match open_file(path, caps) {
                Ok(opened) => {
                    entries.push(Entry::File {
                        name,
                        size: opened.size,
                    });
                    files.push(Some(opened));
                }
                Err(refused) => {
                    entries.push(Entry::Refused { name, refused });
                    files.push(None);
                }
            }
        }
        self.drops().claimed.get_mut(drop)?.files = files;
        Some(entries)
    }

    fn read(&self, drop: &str, index: usize, offset: u64, caps: Caps) -> Option<Vec<u8>> {
        self.read_with(drop, index, offset, caps, |file, length, bytes| {
            file.take(length).read_to_end(bytes)
        })
    }

    fn read_with(
        &self,
        drop: &str,
        index: usize,
        offset: u64,
        caps: Caps,
        read_part: impl FnOnce(&File, u64, &mut Vec<u8>) -> std::io::Result<usize>,
    ) -> Option<Vec<u8>> {
        let (mut opened, length) = {
            let mut drops = self.drops();
            let claimed = drops.claimed.get_mut(drop)?;
            let slot = claimed.files.get_mut(index)?;
            let opened = slot.as_ref()?;
            if offset != opened.next {
                return None;
            }
            let length = caps.part.min(opened.size - opened.next);
            if claimed.served + length > caps.total {
                return None;
            }
            // Reserve the bytes before another file can start. Only one read owns this handle.
            claimed.served += length;
            (slot.take()?, length)
        };
        let mut bytes = Vec::new();
        let read = read_part(&opened.file, length, &mut bytes);
        let mut drops = self.drops();
        let claimed = drops.claimed.get_mut(drop)?;
        if read.ok().and_then(|n| u64::try_from(n).ok()) != Some(length) {
            // The cursor may have advanced. Discard this file and return its unused budget.
            claimed.served -= length;
            return None;
        }
        opened.next += length;
        claimed.files[index] = Some(opened);
        Some(bytes)
    }

    fn release(&self, drop: &str) -> Option<Claimed> {
        self.drops().claimed.remove(drop)
    }
}

fn main_window(webview: &Webview) -> Result<(), &'static str> {
    if webview.label() == "main" {
        Ok(())
    } else {
        Err("Dropped files belong to the ADE window")
    }
}

/// A file drag over the main window, or its drop. Nothing is kept while no page listens.
pub fn event(window: &Window, event: &DragDropEvent) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let state = window.state::<WindowDrops>();
    let mut drops = state.drops();
    if drops.channel.is_none() {
        return;
    }
    let Some(signal) = drops.event(event, scale, ade_platform::DROP_POINT_PHYSICAL, || {
        Uuid::now_v7().simple().to_string()
    }) else {
        return;
    };
    let sent = drops
        .channel
        .as_ref()
        .is_some_and(|channel| channel.send(signal).is_ok());
    if !sent {
        drops.unclaimed = None;
    }
}

#[tauri::command]
pub fn window_watch_drops(
    webview: Webview,
    state: State<'_, WindowDrops>,
    channel: Channel<Signal>,
) -> Result<(), &'static str> {
    main_window(&webview)?;
    let previous = state.drops().watch(channel);
    close_files(previous);
    Ok(())
}

/// What the last drop holds, once. Files within the limits stay open for `window_drop_read`.
#[tauri::command]
pub async fn window_drop_claim(
    webview: Webview,
    state: State<'_, WindowDrops>,
    drop: String,
) -> Result<Vec<Entry>, &'static str> {
    main_window(&webview)?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.claim(&drop, CAPS))
        .await
        .map_err(|_| REFUSED)?
        .ok_or(REFUSED)
}

/// The next part of one claimed file: at most 1 MiB, from the offset the last part ended at.
#[tauri::command]
pub async fn window_drop_read(
    webview: Webview,
    state: State<'_, WindowDrops>,
    drop: String,
    index: usize,
    offset: u64,
) -> Result<Response, &'static str> {
    main_window(&webview)?;
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.read(&drop, index, offset, CAPS))
        .await
        .map_err(|_| REFUSED)?
        .map(Response::new)
        .ok_or(REFUSED)
}

#[tauri::command]
pub fn window_drop_release(
    webview: Webview,
    state: State<'_, WindowDrops>,
    drop: String,
) -> Result<(), &'static str> {
    main_window(&webview)?;
    if let Some(claimed) = state.release(&drop) {
        let _worker = tauri::async_runtime::spawn_blocking(move || std::mem::drop(claimed));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Caps, Entry, Refusal, Signal, WindowDrops, open, point};
    use std::{
        io::Read,
        path::{Path, PathBuf},
    };
    use tauri::{DragDropEvent, PhysicalPosition, ipc::Channel};

    const SMALL: Caps = Caps {
        files: 8,
        file: 8,
        total: 10,
        part: 4,
    };

    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("ade-window-drop-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn file(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// Windows removes no folder that still has an open file in it.
    fn done(drops: WindowDrops, root: &Path) {
        drop(drops);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn at(x: f64, y: f64) -> PhysicalPosition<f64> {
        PhysicalPosition::new(x, y)
    }

    fn dropped(drops: &WindowDrops, id: &str, paths: Vec<PathBuf>) -> Option<Signal> {
        drops.drops().event(
            &DragDropEvent::Drop {
                paths,
                position: at(30.0, 40.0),
            },
            1.0,
            false,
            || id.to_owned(),
        )
    }

    #[test]
    fn the_point_is_divided_by_the_scale_only_where_the_event_is_physical() {
        assert_eq!(point(at(300.0, 150.0), 1.5, true), (200.0, 100.0));
        assert_eq!(point(at(300.0, 150.0), 1.5, false), (300.0, 150.0));
        assert_eq!(point(at(300.0, 150.0), 0.0, true), (300.0, 150.0));
        let drops = WindowDrops::default();
        let enter = DragDropEvent::Enter {
            paths: vec![std::env::temp_dir().join("a.png")],
            position: at(300.0, 150.0),
        };
        assert_eq!(
            drops.drops().event(&enter, 2.0, true, String::new),
            Some(Signal::Over { x: 150.0, y: 75.0 })
        );
        assert_eq!(
            drops.drops().event(&enter, 2.0, false, String::new),
            Some(Signal::Over { x: 300.0, y: 150.0 })
        );
    }

    #[test]
    fn a_drag_without_an_absolute_path_is_not_offered() {
        let drops = WindowDrops::default();
        let paths = vec![PathBuf::from("https://example.com/a.png")];
        let enter = DragDropEvent::Enter {
            paths: paths.clone(),
            position: at(1.0, 2.0),
        };
        let over = DragDropEvent::Over {
            position: at(3.0, 4.0),
        };
        assert_eq!(drops.drops().event(&enter, 1.0, false, String::new), None);
        assert_eq!(drops.drops().event(&over, 1.0, false, String::new), None);
        assert_eq!(
            drops
                .drops()
                .event(&DragDropEvent::Leave, 1.0, false, String::new),
            None
        );
        assert_eq!(dropped(&drops, "one", paths), None);
        assert_eq!(drops.claim("one", SMALL), None);
    }

    #[test]
    fn more_than_eight_paths_open_nothing() {
        let root = scratch("count");
        let paths: Vec<_> = (0..9)
            .map(|index| file(&root, &format!("{index}.txt"), b"a"))
            .collect();
        let drops = WindowDrops::default();
        assert_eq!(
            dropped(&drops, "one", paths),
            Some(Signal::Drop {
                x: 30.0,
                y: 40.0,
                drop: "one".to_owned(),
                count: 9
            })
        );
        assert_eq!(drops.claim("one", SMALL), Some(Vec::new()));
        assert!(drops.drops().claimed.is_empty());
        assert_eq!(drops.read("one", 0, 0, SMALL), None);
        done(drops, &root);
    }

    #[test]
    fn a_folder_and_a_missing_file_are_named_without_their_path() {
        let root = scratch("named");
        let folder = root.join("photos");
        std::fs::create_dir(&folder).unwrap();
        let good = file(&root, "note.txt", b"note");
        let drops = WindowDrops::default();
        dropped(&drops, "one", vec![folder, root.join("gone.png"), good]);
        let entries = drops.claim("one", SMALL).unwrap();
        assert_eq!(
            entries,
            [
                Entry::Refused {
                    name: "photos".to_owned(),
                    refused: Refusal::Folder
                },
                Entry::Refused {
                    name: "gone.png".to_owned(),
                    refused: Refusal::Unreadable
                },
                Entry::File {
                    name: "note.txt".to_owned(),
                    size: 4
                },
            ]
        );
        assert_eq!(
            serde_json::to_string(&entries).unwrap(),
            r#"[{"name":"photos","refused":"folder"},{"name":"gone.png","refused":"unreadable"},{"name":"note.txt","size":4}]"#
        );
        // The good file beside them is served.
        assert_eq!(drops.read("one", 2, 0, SMALL).unwrap(), b"note");
        assert_eq!(drops.read("one", 0, 0, SMALL), None);
        assert_eq!(drops.read("one", 1, 0, SMALL), None);
        done(drops, &root);
    }

    #[test]
    fn a_file_above_the_cap_is_never_opened() {
        let root = scratch("large");
        let large = file(&root, "large.bin", b"123456789");
        let drops = WindowDrops::default();
        dropped(&drops, "one", vec![large]);
        assert_eq!(
            drops.claim("one", SMALL).unwrap(),
            [Entry::Refused {
                name: "large.bin".to_owned(),
                refused: Refusal::Large
            }]
        );
        assert!(drops.drops().claimed["one"].files[0].is_none());
        assert_eq!(drops.read("one", 0, 0, SMALL), None);
        done(drops, &root);
    }

    #[test]
    fn a_claim_is_served_once_and_only_under_its_own_id() {
        let root = scratch("claim");
        let path = file(&root, "a.txt", b"a");
        let drops = WindowDrops::default();
        dropped(&drops, "one", vec![path]);
        assert_eq!(drops.claim("other", SMALL), None);
        assert_eq!(drops.read("one", 0, 0, SMALL), None);
        assert_eq!(
            drops.claim("one", SMALL).map(|entries| entries.len()),
            Some(1)
        );
        assert_eq!(drops.claim("one", SMALL), None);
        assert_eq!(drops.read("other", 0, 0, SMALL), None);
        assert_eq!(drops.read("one", 1, 0, SMALL), None);
        assert_eq!(drops.read("one", 0, 0, SMALL).unwrap(), b"a");
        done(drops, &root);
    }

    #[test]
    fn reads_go_in_order_and_stop_at_the_claimed_size() {
        let root = scratch("order");
        let path = file(&root, "a.txt", b"12345678");
        let drops = WindowDrops::default();
        dropped(&drops, "one", vec![path.clone()]);
        drops.claim("one", SMALL).unwrap();
        assert_eq!(drops.read("one", 0, 4, SMALL), None);
        assert_eq!(drops.read("one", 0, 0, SMALL).unwrap(), b"1234");
        assert_eq!(drops.read("one", 0, 0, SMALL), None);
        // The file grows after the claim: what was added is not served.
        std::fs::write(&path, b"12345678more").unwrap();
        assert_eq!(drops.read("one", 0, 4, SMALL).unwrap(), b"5678");
        assert_eq!(drops.read("one", 0, 8, SMALL).unwrap(), b"");
        assert_eq!(drops.read("one", 0, 12, SMALL), None);
        done(drops, &root);
    }

    #[test]
    fn a_drop_serves_no_more_than_the_total_cap() {
        let root = scratch("total");
        let first = file(&root, "a.txt", b"12345678");
        let second = file(&root, "b.txt", b"abcdefgh");
        let drops = WindowDrops::default();
        dropped(&drops, "one", vec![first, second]);
        drops.claim("one", SMALL).unwrap();
        assert_eq!(drops.read("one", 0, 0, SMALL).unwrap(), b"1234");
        assert_eq!(drops.read("one", 0, 4, SMALL).unwrap(), b"5678");
        // 8 of 10 are served: a part of 4 would pass the total.
        assert_eq!(drops.read("one", 1, 0, SMALL), None);
        done(drops, &root);
    }

    #[test]
    fn an_unreadable_part_closes_the_file_and_returns_its_reserved_bytes() {
        let root = scratch("read-failure");
        let first = file(&root, "a.txt", b"12345678");
        let second = file(&root, "b.txt", b"abcdef");
        let drops = WindowDrops::default();
        dropped(&drops, "one", vec![first.clone(), second]);
        drops.claim("one", SMALL).unwrap();
        assert_eq!(drops.read("one", 0, 0, SMALL).unwrap(), b"1234");
        let failed = drops.read_with("one", 0, 4, SMALL, |_, _, _| {
            Err(std::io::Error::other("read failed"))
        });
        assert_eq!(failed, None);
        assert!(drops.drops().claimed["one"].files[0].is_none());
        std::fs::remove_file(first).unwrap();
        assert_eq!(drops.read("one", 0, 4, SMALL), None);
        // Only the first four bytes count, leaving six for the second file.
        assert_eq!(drops.drops().claimed["one"].served, 4);
        assert_eq!(drops.read("one", 1, 0, SMALL).unwrap(), b"abcd");
        assert_eq!(drops.read("one", 1, 4, SMALL).unwrap(), b"ef");
        done(drops, &root);
    }

    #[test]
    fn the_next_drag_forgets_an_unclaimed_drop() {
        let root = scratch("next");
        let path = file(&root, "a.txt", b"a");
        let drops = WindowDrops::default();
        dropped(&drops, "one", vec![path.clone()]);
        let enter = DragDropEvent::Enter {
            paths: vec![path.clone()],
            position: at(1.0, 2.0),
        };
        assert_eq!(
            drops.drops().event(&enter, 1.0, false, String::new),
            Some(Signal::Over { x: 1.0, y: 2.0 })
        );
        assert_eq!(drops.claim("one", SMALL), None);
        assert_eq!(
            drops
                .drops()
                .event(&DragDropEvent::Leave, 1.0, false, String::new),
            Some(Signal::Leave)
        );
        // A claimed drop stays through the next drag.
        dropped(&drops, "two", vec![path.clone()]);
        drops.claim("two", SMALL).unwrap();
        drops.drops().event(&enter, 1.0, false, String::new);
        dropped(&drops, "three", vec![path]);
        assert_eq!(drops.read("two", 0, 0, SMALL).unwrap(), b"a");
        done(drops, &root);
    }

    #[test]
    fn a_release_and_a_new_watch_close_the_files() {
        let root = scratch("release");
        let path = file(&root, "a.txt", b"a");
        let drops = WindowDrops::default();
        dropped(&drops, "one", vec![path.clone()]);
        drops.claim("one", SMALL).unwrap();
        drop(drops.release("one"));
        assert!(drops.drops().claimed.is_empty());
        assert_eq!(drops.read("one", 0, 0, SMALL), None);
        dropped(&drops, "two", vec![path.clone()]);
        drops.claim("two", SMALL).unwrap();
        dropped(&drops, "three", vec![path]);
        // A page that starts to listen: the page before it left these behind.
        drop(drops.drops().watch(Channel::new(|_| Ok(()))));
        assert_eq!(drops.read("two", 0, 0, SMALL), None);
        assert_eq!(drops.claim("three", SMALL), None);
        done(drops, &root);
    }

    #[test]
    fn files_are_opened_and_read_while_the_window_can_take_the_lock() {
        let root = scratch("lock");
        let path = file(&root, "a.txt", b"12345678");
        let drops = WindowDrops::default();
        dropped(&drops, "one", vec![path.clone()]);
        let entries = drops.claim_with("one", SMALL, |path, caps| {
            assert!(drops.0.try_lock().is_ok());
            open(path, caps)
        });
        assert_eq!(entries.unwrap().len(), 1);
        let bytes = drops.read_with("one", 0, 0, SMALL, |file, length, bytes| {
            assert!(drops.0.try_lock().is_ok());
            assert_eq!(drops.read("one", 0, 0, SMALL), None);
            file.take(length).read_to_end(bytes)
        });
        assert_eq!(bytes.unwrap(), b"1234");
        // A release during the next part discards both the bytes and the handle.
        let bytes = drops.read_with("one", 0, 4, SMALL, |file, length, bytes| {
            drop(drops.release("one"));
            file.take(length).read_to_end(bytes)
        });
        assert_eq!(bytes, None);
        assert_eq!(drops.read("one", 0, 4, SMALL), None);

        dropped(&drops, "two", vec![path]);
        let entries = drops.claim_with("two", SMALL, |path, caps| {
            let opened = open(path, caps)?;
            drop(drops.drops().watch(Channel::new(|_| Ok(()))));
            Ok(opened)
        });
        assert_eq!(entries, None);
        assert!(drops.drops().claimed.is_empty());
        assert_eq!(drops.read("two", 0, 0, SMALL), None);
        done(drops, &root);
    }

    #[test]
    fn a_drag_or_drop_without_a_file_takes_the_prompt_away() {
        let drops = WindowDrops::default();
        let enter = DragDropEvent::Enter {
            paths: vec![std::env::temp_dir().join("photo.png")],
            position: at(1.0, 2.0),
        };
        let empty = DragDropEvent::Enter {
            paths: Vec::new(),
            position: at(1.0, 2.0),
        };
        let over = Some(Signal::Over { x: 1.0, y: 2.0 });
        assert_eq!(drops.drops().event(&enter, 1.0, false, String::new), over);
        assert_eq!(
            drops.drops().event(&empty, 1.0, false, String::new),
            Some(Signal::Leave)
        );
        assert_eq!(drops.drops().event(&enter, 1.0, false, String::new), over);
        assert_eq!(dropped(&drops, "one", Vec::new()), Some(Signal::Leave));
        assert_eq!(drops.claim("one", SMALL), None);
        assert_eq!(
            drops
                .drops()
                .event(&DragDropEvent::Leave, 1.0, false, String::new),
            None
        );
    }
}
