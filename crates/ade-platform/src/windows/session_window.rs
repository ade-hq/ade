//! How a Windows core hears that it should stop (contract 3.3): one thread waits for the stop event
//! and owns the hidden top-level window that Windows tells about the end of the session.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM};
use windows_sys::Win32::System::Threading::INFINITE;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_WNDPROC, MSG,
    MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    SetWindowLongPtrW, WM_ENDSESSION, WM_QUERYENDSESSION, WS_OVERLAPPED,
};

use super::win::{Event, last_error, wide};
use crate::{SHUTDOWN_BUDGET, StopCause};

type Asked = Rc<dyn Fn(StopCause)>;

thread_local! {
    /// What the window procedure needs; the window lives on this thread only.
    static SESSION: RefCell<Option<(Asked, Arc<Event>)>> = const { RefCell::new(None) };
}

/// Listens until dropped.
pub(super) struct StopListener {
    quit: Arc<Event>,
    thread: Option<JoinHandle<()>>,
}

impl StopListener {
    /// Returns once both ways are listened to. The flag says whether the window exists: without
    /// it only the end of the session goes unheard.
    pub(super) fn start(
        title: &str,
        stop: Option<Event>,
        asked: impl Fn(StopCause) + Send + 'static,
    ) -> io::Result<(StopListener, bool)> {
        let quit = Arc::new(Event::new(true)?);
        let (ready, listening) = mpsc::channel();
        let title = wide(title.as_ref());
        let thread = thread::Builder::new().name("ade-core-stop".into()).spawn({
            let quit = quit.clone();
            move || {
                let asked: Asked = Rc::new(asked);
                SESSION.set(Some((asked.clone(), quit.clone())));
                let window = create_window(&title);
                let _ = ready.send(window.is_ok());
                listen(&quit, stop, &*asked);
                if let Ok(window) = window {
                    // SAFETY: this thread's own window.
                    unsafe { DestroyWindow(window) };
                }
            }
        })?;
        let window = listening.recv().unwrap_or(false);
        let thread = Some(thread);
        Ok((StopListener { quit, thread }, window))
    }
}

impl Drop for StopListener {
    fn drop(&mut self) {
        self.quit.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn listen(quit: &Event, stop: Option<Event>, asked: &dyn Fn(StopCause)) {
    // `stop` stays open until the end: its name goes with the last handle, and a second `stop()`
    // that finds no event ends the core by force in the middle of its shutdown.
    let mut awaited = stop.as_ref();
    loop {
        let handles = [quit.raw(), awaited.unwrap_or(quit).raw()];
        let count = 1 + u32::from(awaited.is_some());
        // SAFETY: `count` handles that live through the wait.
        let woken = unsafe {
            MsgWaitForMultipleObjectsEx(
                count,
                handles.as_ptr(),
                INFINITE,
                QS_ALLINPUT,
                MWMO_INPUTAVAILABLE,
            )
        };
        if woken == WAIT_OBJECT_0 + count {
            // SAFETY: an all-zero MSG is a valid output buffer.
            let mut message: MSG = unsafe { std::mem::zeroed() };
            // SAFETY: this thread's own queue and an output buffer; a sent message is handled
            // inside the call.
            while unsafe { PeekMessageW(&mut message, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0
            {
                // SAFETY: a message the queue has just given.
                unsafe { DispatchMessageW(&message) };
            }
        } else if woken == WAIT_OBJECT_0 + 1 && awaited.is_some() {
            // The event stays set, so it is not waited for again.
            awaited = None;
            asked(StopCause::StopRequest);
        } else {
            return;
        }
    }
}

/// A hidden top-level window: a message-only one is not told about the end of the session. The
/// system's own `STATIC` class with ADE's procedure needs no class of its own.
fn create_window(title: &[u16]) -> io::Result<HWND> {
    let class = wide("STATIC".as_ref());
    // SAFETY: NUL-terminated names; no parent, menu or instance is needed for a system class.
    let window = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    };
    if window.is_null() {
        return Err(last_error());
    }
    let procedure = on_message as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;
    // SAFETY: this thread's own window and a procedure of the right signature.
    unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, procedure as usize as isize) };
    Ok(window)
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_QUERYENDSESSION => 1,
        WM_ENDSESSION => {
            let session = SESSION.with_borrow(Clone::clone);
            if let (Some((asked, quit)), true) = (session, wparam != 0) {
                asked(StopCause::SessionEnding);
                // Windows may end the process once this returns, so the ordered stop comes first.
                quit.wait(SHUTDOWN_BUDGET);
            }
            0
        }
        // SAFETY: the arguments Windows passed to this procedure.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}
