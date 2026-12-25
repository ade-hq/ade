//! ADE-859 only. The fixture keeps the diagnostics alive without retaining the service or store.
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Instant,
};

use crate::store::StoreError;

pub(crate) struct Probe {
    start: Instant,
    enabled: AtomicBool,
    next: AtomicUsize,
    step: Mutex<Option<Instant>>,
    events: Mutex<Vec<String>>,
}

impl Default for Probe {
    fn default() -> Self {
        Self {
            start: Instant::now(),
            enabled: AtomicBool::new(false),
            next: AtomicUsize::new(0),
            step: Mutex::default(),
            events: Mutex::default(),
        }
    }
}

impl Probe {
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
                "{at}us wall={wall} thread={:?} name={:?} task={task:?} {event}",
                thread.id(),
                thread.name()
            );
            self.events.lock().unwrap().push(line);
        }
    }

    pub(crate) fn step(&self, name: &str) {
        if self.enabled() {
            let mut step = self.step.lock().unwrap();
            let at = Instant::now();
            let elapsed = step.replace(at).map(|previous| at.duration_since(previous).as_micros());
            self.note(format_args!("stop step={name} previous_us={elapsed:?}"));
        }
    }

    pub(crate) fn span(self: &Arc<Self>, name: &'static str) -> Span {
        let start = Instant::now();
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.note(format_args!("begin {name} span={id}"));
        Span { probe: self.clone(), name, start, id }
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
        let events = self.events.lock().unwrap().clone();
        for line in events {
            eprintln!("ADE859 {line}");
        }
    }
}

pub(crate) struct Span {
    probe: Arc<Probe>,
    name: &'static str,
    start: Instant,
    id: usize,
}

impl Drop for Span {
    fn drop(&mut self) {
        self.probe.note(format_args!(
            "end {} span={} elapsed={}us",
            self.name,
            self.id,
            self.start.elapsed().as_micros()
        ));
    }
}
