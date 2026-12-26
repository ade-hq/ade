//! Probe of ADE-907, never merged: where the time of one opening of the store goes. Each step has
//! its length, the processor time of its thread and the time inside SQLite's calls of the disk.

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, c_void};
use std::io::Write;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, Once};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rusqlite::ffi::{
    SQLITE_OK, sqlite3_file, sqlite3_int64, sqlite3_io_methods, sqlite3_vfs, sqlite3_vfs_find,
    sqlite3_vfs_register,
};

const CALLS: [&str; 9] = [
    "open", "delete", "read", "write", "sync", "lock", "close", "truncate", "shm",
];
type Io = [(u64, u64); CALLS.len()];

struct Step {
    version: Option<u64>,
    name: &'static str,
    wall: u64,
    cpu: u64,
    io: Io,
}

struct Record {
    label: String,
    began: u128,
    start: Instant,
    last: Instant,
    cpu: u64,
    io: Io,
    version: Option<u64>,
    steps: Vec<Step>,
}

thread_local! {
    static IO: Cell<Io> = const { Cell::new([(0, 0); CALLS.len()]) };
    static RECORD: RefCell<Option<Record>> = const { RefCell::new(None) };
    static LABEL: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub(crate) struct Open(bool);

/// The outermost caller of a thread owns the record; it is written when that caller ends.
pub(crate) fn begin(label: &str) -> Open {
    static INSTALL: Once = Once::new();
    if std::env::var_os("ADE_OPEN_PROBE").is_none() || RECORD.with_borrow(Option::is_some) {
        return Open(false);
    }
    INSTALL.call_once(install);
    let label = LABEL.take().unwrap_or_else(|| label.to_owned());
    let now = Instant::now();
    RECORD.set(Some(Record {
        label,
        began: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
        start: now,
        last: now,
        cpu: cpu(),
        io: IO.get(),
        version: None,
        steps: Vec::new(),
    }));
    Open(true)
}

#[cfg(test)]
pub(crate) fn label(label: &str) {
    LABEL.set(Some(label.to_owned()));
}

pub(crate) fn version(version: Option<u64>) {
    RECORD.with_borrow_mut(|record| {
        if let Some(record) = record {
            record.version = version;
        }
    });
}

/// Ends the step that ran since the last mark.
pub(crate) fn mark(name: &'static str) {
    RECORD.with_borrow_mut(|record| {
        let Some(record) = record else { return };
        let (now, cpu, io) = (Instant::now(), cpu(), IO.get());
        let spent =
            std::array::from_fn(|at| (io[at].0 - record.io[at].0, io[at].1 - record.io[at].1));
        record.steps.push(Step {
            version: record.version,
            name,
            wall: micros(now - record.last),
            cpu: cpu.saturating_sub(record.cpu),
            io: spent,
        });
        (record.last, record.cpu, record.io) = (now, cpu, io);
    });
}

impl Drop for Open {
    fn drop(&mut self) {
        static FILE: Mutex<()> = Mutex::new(());
        if !self.0 {
            return;
        }
        mark("rest");
        let record = RECORD.take().unwrap();
        let steps: Vec<_> = record
            .steps
            .iter()
            .map(|step| {
                let io: serde_json::Map<_, _> = CALLS
                    .iter()
                    .zip(step.io)
                    .filter(|(_, (count, _))| *count > 0)
                    .map(|(name, (count, us))| ((*name).to_owned(), serde_json::json!([count, us])))
                    .collect();
                serde_json::json!({"v": step.version, "name": step.name, "wall": step.wall, "cpu": step.cpu, "io": io})
            })
            .collect();
        let line = serde_json::json!({
            "label": record.label, "began": record.began as u64,
            "wall": micros(record.last - record.start), "steps": steps,
        });
        let _one = FILE.lock().unwrap_or_else(|held| held.into_inner());
        let path = std::env::var_os("ADE_OPEN_PROBE").unwrap();
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
        {
            let _ = file.write_all(format!("{line}\n").as_bytes());
        }
    }
}

fn micros(time: std::time::Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap()
}

/// The processor time of the calling thread in microseconds. Windows counts it in ticks of 15.6 ms.
#[cfg(windows)]
fn cpu() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> *mut c_void;
        fn GetThreadTimes(
            thread: *mut c_void,
            created: *mut u64,
            ended: *mut u64,
            kernel: *mut u64,
            user: *mut u64,
        ) -> i32;
    }
    let (mut created, mut ended, mut kernel, mut user) = (0, 0, 0, 0);
    // SAFETY: the pseudo handle of this thread and four outputs of eight bytes.
    unsafe {
        GetThreadTimes(
            GetCurrentThread(),
            &mut created,
            &mut ended,
            &mut kernel,
            &mut user,
        );
    }
    (kernel + user) / 10
}

#[cfg(unix)]
fn cpu() -> u64 {
    #[repr(C)]
    struct Time {
        seconds: i64,
        nanos: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: c_int, time: *mut Time) -> c_int;
    }
    let clock = if cfg!(target_os = "linux") { 3 } else { 16 };
    let mut time = Time {
        seconds: 0,
        nanos: 0,
    };
    // SAFETY: the clock of this thread and one output of its size.
    unsafe { clock_gettime(clock, &mut time) };
    (time.seconds * 1_000_000 + time.nanos / 1000) as u64
}

static BASE: AtomicPtr<sqlite3_vfs> = AtomicPtr::new(std::ptr::null_mut());

#[repr(C)]
struct Shim {
    methods: sqlite3_io_methods,
    original: *const sqlite3_io_methods,
}

fn timed<T>(call: usize, run: impl FnOnce() -> T) -> T {
    let from = Instant::now();
    let result = run();
    let mut io = IO.get();
    io[call].0 += 1;
    io[call].1 += micros(from.elapsed());
    IO.set(io);
    result
}

/// A default VFS that is the system's own with its calls timed.
fn install() {
    // SAFETY: SQLite's own default VFS, copied; the copy lives as long as the process.
    unsafe {
        let base = sqlite3_vfs_find(std::ptr::null());
        BASE.store(base, Ordering::SeqCst);
        let mut copy = std::ptr::read(base);
        copy.pNext = std::ptr::null_mut();
        copy.zName = c"ade-open-probe".as_ptr();
        copy.xOpen = Some(open);
        copy.xDelete = Some(delete);
        assert_eq!(
            sqlite3_vfs_register(Box::leak(Box::new(copy)), 1),
            SQLITE_OK
        );
    }
}

unsafe extern "C" fn open(
    _: *mut sqlite3_vfs,
    name: *const c_char,
    file: *mut sqlite3_file,
    flags: c_int,
    out: *mut c_int,
) -> c_int {
    static SHIMS: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());
    let base = BASE.load(Ordering::SeqCst);
    // SAFETY: SQLite's own arguments go to the VFS they are meant for; the methods of the file are
    // replaced by a copy that knows the original.
    unsafe {
        let result = timed(0, || ((*base).xOpen.unwrap())(base, name, file, flags, out));
        let original = (*file).pMethods;
        if !original.is_null() {
            let mut shims = SHIMS.lock().unwrap();
            let known = shims.iter().find(|(of, _)| *of == original as usize);
            let shim = known.map(|(_, shim)| *shim).unwrap_or_else(|| {
                let mut methods = std::ptr::read(original);
                methods.xClose = Some(close);
                methods.xRead = Some(read);
                methods.xWrite = Some(write);
                methods.xSync = Some(sync);
                methods.xTruncate = Some(truncate);
                methods.xLock = Some(lock);
                if methods.iVersion >= 2 && methods.xShmMap.is_some() {
                    methods.xShmMap = Some(shm);
                }
                let shim = Box::leak(Box::new(Shim { methods, original })) as *const Shim as usize;
                shims.push((original as usize, shim));
                shim
            });
            (*file).pMethods = shim as *const sqlite3_io_methods;
        }
        result
    }
}

unsafe extern "C" fn delete(_: *mut sqlite3_vfs, name: *const c_char, sync_dir: c_int) -> c_int {
    let base = BASE.load(Ordering::SeqCst);
    // SAFETY: as in `open`.
    timed(1, || unsafe {
        ((*base).xDelete.unwrap())(base, name, sync_dir)
    })
}

/// # Safety
/// `file` was opened by `open` above, so its methods are the first field of a `Shim`.
unsafe fn original(file: *mut sqlite3_file) -> &'static sqlite3_io_methods {
    unsafe { &*(*((*file).pMethods as *const Shim)).original }
}

unsafe extern "C" fn read(
    file: *mut sqlite3_file,
    to: *mut c_void,
    length: c_int,
    at: sqlite3_int64,
) -> c_int {
    unsafe { timed(2, || (original(file).xRead.unwrap())(file, to, length, at)) }
}

unsafe extern "C" fn write(
    file: *mut sqlite3_file,
    from: *const c_void,
    length: c_int,
    at: sqlite3_int64,
) -> c_int {
    unsafe {
        timed(3, || {
            (original(file).xWrite.unwrap())(file, from, length, at)
        })
    }
}

unsafe extern "C" fn sync(file: *mut sqlite3_file, flags: c_int) -> c_int {
    unsafe { timed(4, || (original(file).xSync.unwrap())(file, flags)) }
}

unsafe extern "C" fn lock(file: *mut sqlite3_file, level: c_int) -> c_int {
    unsafe { timed(5, || (original(file).xLock.unwrap())(file, level)) }
}

unsafe extern "C" fn close(file: *mut sqlite3_file) -> c_int {
    unsafe { timed(6, || (original(file).xClose.unwrap())(file)) }
}

unsafe extern "C" fn truncate(file: *mut sqlite3_file, size: sqlite3_int64) -> c_int {
    unsafe { timed(7, || (original(file).xTruncate.unwrap())(file, size)) }
}

unsafe extern "C" fn shm(
    file: *mut sqlite3_file,
    page: c_int,
    size: c_int,
    extend: c_int,
    out: *mut *mut c_void,
) -> c_int {
    unsafe {
        timed(8, || {
            (original(file).xShmMap.unwrap())(file, page, size, extend, out)
        })
    }
}
