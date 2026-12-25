//! ADE-859 only. The fixture keeps the diagnostics alive without retaining the service or store.
use std::{
    cell::RefCell,
    sync::{
        Arc, Mutex, Once,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use crate::{store::StoreError, supervisor::now};

const TICK: Duration = Duration::from_millis(100);

// The supervisor opens the database on one blocking thread. Keep this clock separate
// from shutdown, which can start while opening still holds the instance guard.
thread_local! {
    static OPENING: RefCell<Option<Span>> = const { RefCell::new(None) };
}

pub(crate) struct Opening;

impl Opening {
    pub(crate) fn start(probe: &Arc<Probe>) -> Self {
        OPENING.with(|slot| *slot.borrow_mut() = Some(probe.span("open.meetings")));
        Self
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        OPENING.with(|slot| *slot.borrow_mut() = None);
    }
}

pub(crate) fn opening_step(name: &'static str) {
    OPENING.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(previous) = slot.take() {
            let probe = previous.probe.clone();
            drop(previous);
            *slot = Some(probe.span(name));
        }
    });
}

fn tick(previous: &mut Instant, clock: &str, case: &str) {
    let current = Instant::now();
    let gap = current.duration_since(*previous);
    *previous = current;
    if gap > Duration::from_secs(1) {
        eprintln!("W859 GAP {} {} {clock} {case}", gap.as_millis(), now());
    }
}

// One independent thread per test process. Each fixture also ticks on its own test runtime.
pub(crate) struct Clock(tokio::task::JoinHandle<()>);

impl Clock {
    pub(crate) fn start() -> Option<Self> {
        static OUTSIDE: Once = Once::new();
        let runtime = tokio::runtime::Handle::try_current().ok()?;
        let case = std::thread::current().name().unwrap_or("-").to_owned();
        OUTSIDE.call_once(|| {
            std::thread::spawn(|| {
                let mut previous = Instant::now();
                loop {
                    std::thread::sleep(TICK);
                    tick(&mut previous, "thread", "process");
                }
            });
        });
        let mut previous = Instant::now();
        Some(Self(runtime.spawn(async move {
            loop {
                tokio::time::sleep(TICK).await;
                tick(&mut previous, "runtime", &case);
            }
        })))
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) struct Probe {
    id: usize,
    start: Instant,
    wall: i64,
    enabled: AtomicBool,
    next: AtomicUsize,
    step: Mutex<Option<(&'static str, i64, Instant)>>,
    events: Mutex<Vec<String>>,
}

impl Default for Probe {
    fn default() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        Self {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            start: Instant::now(),
            wall: now(),
            enabled: AtomicBool::new(false),
            next: AtomicUsize::new(0),
            step: Mutex::default(),
            events: Mutex::default(),
        }
    }
}

impl Probe {
    pub(crate) fn ready(&self) {
        let elapsed = self.start.elapsed();
        let end = now();
        eprintln!(
            "W859 START {} start={} end={end} service={}",
            elapsed.as_millis(), self.wall, self.id
        );
        if elapsed > Duration::from_secs(2) {
            self.dump();
        }
    }

    pub(crate) fn enable(&self) {
        self.enabled.store(true, Ordering::Release);
    }

    pub(crate) fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Acquire)
    }

    pub(crate) fn note(&self, event: std::fmt::Arguments<'_>) {
        if self.enabled() {
            let thread = std::thread::current();
            let task = tokio::task::try_id();
            let at = self.start.elapsed().as_micros();
            let wall = crate::supervisor::now();
            let line = format!(
                "service={} {at}us wall={wall} thread={:?} name={:?} task={task:?} {event}",
                self.id,
                thread.id(),
                thread.name()
            );
            self.events.lock().unwrap().push(line);
        }
    }

    pub(crate) fn step(&self, name: &'static str) {
        if self.enabled() {
            let mut step = self.step.lock().unwrap();
            let at = Instant::now();
            let wall = now();
            if let Some((previous, start, began)) = step.replace((name, wall, at)) {
                let elapsed = at.duration_since(began).as_micros();
                self.note(format_args!(
                    "STEP {previous} start={start} end={wall} elapsed_us={elapsed}"
                ));
            }
            self.note(format_args!("stop step={name} start={wall}"));
        }
    }

    pub(crate) fn finish(&self) {
        if let Some((name, start, began)) = self.step.lock().unwrap().take() {
            let end = now();
            let elapsed = began.elapsed().as_micros();
            self.note(format_args!(
                "STEP {name} start={start} end={end} elapsed_us={elapsed}"
            ));
        }
    }

    pub(crate) fn span(self: &Arc<Self>, name: &'static str) -> Span {
        let start = Instant::now();
        let wall = now();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.note(format_args!("begin {name} span={id} start={wall}"));
        Span { probe: self.clone(), name, start, wall, id }
    }

    pub(crate) fn refused(&self, operation: &str, error: &StoreError) {
        let code = match error {
            StoreError::Sqlite(error) => error.sqlite_error_code(),
            _ => None,
        };
        self.note(format_args!(
            "refused {operation} sqlite={code:?} busy={} kind={:?}",
            error.busy(),
            std::mem::discriminant(error)
        ));
    }

    pub(crate) fn dump(&self) {
        let step = self.step.lock().unwrap();
        if let Some((name, start, began)) = *step {
            eprintln!(
                "ADE859 OPEN {name} start={start} observed={} elapsed_us={}",
                now(), began.elapsed().as_micros()
            );
        }
        let events = self.events.lock().unwrap().clone();
        drop(step);
        for line in events {
            eprintln!("ADE859 {line}");
        }
    }
}

pub(crate) struct Span {
    probe: Arc<Probe>,
    name: &'static str,
    start: Instant,
    wall: i64,
    id: usize,
}

impl Drop for Span {
    fn drop(&mut self) {
        self.probe.note(format_args!(
            "end {} span={} start={} end={} elapsed={}us",
            self.name,
            self.id,
            self.wall,
            now(),
            self.start.elapsed().as_micros()
        ));
    }
}
