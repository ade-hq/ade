//! Notices over the desktop's notification service, and the way back from a press to the window.
//! The core shows a notice and listens for its press; the window owns a name on the session bus
//! and takes the row's address there. Without a window the core starts one on the address.

use std::collections::{HashMap, VecDeque};
use std::future::poll_fn;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_core::Stream;
use tokio::{sync::Mutex, task::JoinHandle, time::timeout};
use zbus::connection::Builder;
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::{Connection, MatchRule, Message, MessageStream, Proxy, Variant, message};

use super::{OPEN_FLAG, Opening, TOKEN_ENV};
use crate::portable::{names, paths::bundled_exe};
use crate::unix::process::detached_session;

const NOTICES: &str = "org.freedesktop.Notifications";
const NOTICES_PATH: &str = "/org/freedesktop/Notifications";
/// The icon beside the words: the package installs it under the name of the window's executable.
const ICON: &str = names::DESKTOP_EXE;
/// The action a press on the notice itself invokes, by the notification specification.
const DEFAULT_ACTION: &str = "default";
const WINDOW: &str = "ai.adehq.Window";
const WINDOW_PATH: &str = "/ai/adehq/Window";
const BOUND: Duration = Duration::from_secs(3);
/// How many notices can still be pressed: a desktop may keep them unread for days.
const PRESSABLE: usize = 64;

/// A notice on the screen and what its press opens.
struct Row {
    id: u32,
    /// The unique bus name of the service that shows it. A restarted service counts from one
    /// again, so its numbers name other notices.
    server: String,
    address: String,
    token: Option<String>,
}

type Rows = Arc<Mutex<VecDeque<Row>>>;

struct Listener {
    bus: Connection,
    rows: Rows,
    task: JoinHandle<()>,
}

/// The core's notices and the window they open.
pub struct DesktopLink {
    /// The window's name on the session bus.
    window: String,
    /// The window's executable. None for a test instance: a started window would belong to the
    /// user's own ADE and could not know the row.
    program: Option<PathBuf>,
    /// Whether this process is a unit of the user's service manager.
    managed: bool,
    /// Another bus than the session's, for tests.
    address: Option<String>,
    listener: Mutex<Option<Listener>>,
    /// Holds the window's name for the life of the process.
    served: OnceLock<Connection>,
}

impl DesktopLink {
    pub(crate) fn new(instance: Option<&str>) -> Self {
        Self {
            window: names::with_suffix(WINDOW, instance),
            program: match instance {
                None => bundled_exe(names::DESKTOP_EXE).ok(),
                Some(_) => None,
            },
            managed: std::env::var_os("INVOCATION_ID").is_some(),
            address: None,
            listener: Mutex::default(),
            served: OnceLock::new(),
        }
    }

    fn bus(&self) -> Builder<'_> {
        match &self.address {
            Some(address) => Builder::address(address.as_str()),
            None => Builder::session(),
        }
    }

    /// Shows a notice whose press opens `address` in the window. `label` names the press, and the
    /// words of `link` where there is one.
    pub async fn notify(
        &self,
        title: &str,
        body: &str,
        link: Option<&str>,
        label: &str,
        address: &str,
    ) -> bool {
        let show = async {
            let mut slot = self.listener.lock().await;
            let listener = match slot.take() {
                Some(listener) if !listener.task.is_finished() => listener,
                _ => self.listen().await?,
            };
            let listener = slot.insert(listener);
            // Held until the row is noted, so a press at once still finds it.
            let mut rows = listener.rows.lock().await;
            let link = link.map(|link| (link, label));
            let (id, server) = send(&listener.bus, title, body, link, Some(label)).await?;
            if let Some(server) = server {
                rows.retain(|row| row.id != id || row.server != server);
                if rows.len() == PRESSABLE {
                    rows.pop_front();
                }
                rows.push_back(Row {
                    id,
                    server,
                    address: address.into(),
                    token: None,
                });
            }
            zbus::Result::Ok(())
        };
        timeout(BOUND, show).await.is_ok_and(|shown| shown.is_ok())
    }

    async fn listen(&self) -> zbus::Result<Listener> {
        let bus = self.bus().build().await?;
        let rule = MatchRule::builder()
            .msg_type(message::Type::Signal)
            .interface(NOTICES)
            .path(NOTICES_PATH)
            .build()?;
        let signals = MessageStream::for_match_rule(rule, &bus, None).await?;
        let rows = Rows::default();
        let task = tokio::spawn(presses(
            signals,
            rows.clone(),
            bus.clone(),
            self.window.clone(),
            self.program.clone(),
            self.managed,
        ));
        Ok(Listener { bus, rows, task })
    }

    /// From now on `open` gets the addresses meant for ADE's window and says whether it took one.
    /// While another window holds the name, this one waits behind it. A process started on an
    /// address gives it to that window; `true` then says there is nothing left to do here.
    pub async fn serve_window(
        &self,
        started_on: Option<&Opening>,
        open: impl Fn(Opening) -> bool + Send + Sync + 'static,
    ) -> bool {
        let serve = async {
            let bus = self
                .bus()
                .serve_at(WINDOW_PATH, Window(Box::new(open)))
                .build()
                .await?;
            let reply = bus
                .request_name_with_flags(self.window.as_str(), RequestNameFlags::empty())
                .await?;
            if reply == RequestNameReply::InQueue
                && let Some(opening) = started_on
                && hand_over(&bus, &self.window, opening).await
            {
                return Ok(true);
            }
            let _ = self.served.set(bus);
            zbus::Result::Ok(false)
        };
        timeout(BOUND, serve)
            .await
            .is_ok_and(|handed| handed.unwrap_or(false))
    }
}

struct Window(Box<dyn Fn(Opening) -> bool + Send + Sync>);

#[zbus::interface(name = "ai.adehq.Window")]
impl Window {
    fn open(&self, address: String, token: String) -> bool {
        (self.0)(Opening {
            address,
            token: Some(token).filter(|token| !token.is_empty()),
        })
    }
}

/// Show an owner notification that opens nothing in ADE's window. `link` is an address and the
/// words that name it.
pub async fn desktop_notification(title: &str, body: &str, link: Option<(&str, &str)>) -> bool {
    let show = async {
        let bus = Connection::session().await?;
        send(&bus, title, body, link, None).await
    };
    timeout(BOUND, show).await.is_ok_and(|shown| shown.is_ok())
}

/// The notice's number, and the service that will report its press if it offers one.
async fn send(
    bus: &Connection,
    title: &str,
    body: &str,
    link: Option<(&str, &str)>,
    action: Option<&str>,
) -> zbus::Result<(u32, Option<String>)> {
    fn escape(text: &str) -> String {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    }

    let proxy = Proxy::new(bus, NOTICES, NOTICES_PATH, NOTICES).await?;
    let capabilities: Vec<String> = proxy.call("GetCapabilities", &()).await?;
    let has = |name: &str| capabilities.iter().any(|item| item == name);
    let mut body = if has("body-markup") {
        escape(body)
    } else {
        body.into()
    };
    if let Some((link, label)) = link {
        body.push('\n');
        if has("body-markup") && has("body-hyperlinks") {
            body.push_str(&format!(
                "<a href=\"{}\">{}</a>",
                escape(link),
                escape(label)
            ));
        } else if has("body-markup") {
            body.push_str(&escape(link));
        } else {
            body.push_str(link);
        }
    }
    let actions = match action {
        Some(label) if has("actions") => vec![DEFAULT_ACTION, label],
        _ => Vec::new(),
    };
    let pressable = !actions.is_empty();
    let hints: HashMap<&str, Variant<'_>> = HashMap::new();
    let reply = proxy
        .call_method(
            "Notify",
            &("adehq", 0_u32, ICON, title, body, actions, hints, -1_i32),
        )
        .await?;
    let id = reply.body().deserialize::<u32>()?;
    let server = reply.header().sender().map(ToString::to_string);
    Ok((id, server.filter(|_| pressable)))
}

/// Opens the row of each press, in the order of the presses, until the bus goes away.
async fn presses(
    mut signals: MessageStream,
    rows: Rows,
    bus: Connection,
    window: String,
    program: Option<PathBuf>,
    managed: bool,
) {
    while let Some(Ok(signal)) = poll_fn(|cx| Pin::new(&mut signals).poll_next(cx)).await {
        let opening = {
            let mut rows = rows.lock().await;
            pressed(&mut rows, &signal)
        };
        let Some(opening) = opening else {
            continue;
        };
        if !hand_over(&bus, &window, &opening).await
            && let Some(program) = &program
        {
            start(window_command(program, &opening, managed));
        }
    }
}

/// What a signal of the notification service opens. A closed notice is forgotten.
fn pressed(rows: &mut VecDeque<Row>, signal: &Message) -> Option<Opening> {
    let header = signal.header();
    let sender = header.sender()?.as_str();
    let body = signal.body();
    let at = |rows: &VecDeque<Row>, id: u32| {
        rows.iter()
            .position(|row| row.id == id && row.server == sender)
    };
    match header.member()?.as_str() {
        // Comes just before the press it belongs to.
        "ActivationToken" => {
            let (id, token) = body.deserialize::<(u32, String)>().ok()?;
            let at = at(rows, id)?;
            rows[at].token = Some(token);
            None
        }
        "ActionInvoked" => {
            let (id, action) = body.deserialize::<(u32, String)>().ok()?;
            let at = at(rows, id).filter(|_| action == DEFAULT_ACTION)?;
            Some(Opening {
                address: rows[at].address.clone(),
                // A token serves one activation.
                token: rows[at].token.take(),
            })
        }
        "NotificationClosed" => {
            let (id, _reason) = body.deserialize::<(u32, u32)>().ok()?;
            let at = at(rows, id)?;
            rows.remove(at);
            None
        }
        _ => None,
    }
}

/// Whether the window that holds the name took the address.
async fn hand_over(bus: &Connection, window: &str, opening: &Opening) -> bool {
    let arguments = (
        opening.address.as_str(),
        opening.token.as_deref().unwrap_or_default(),
    );
    let call = bus.call_method(Some(window), WINDOW_PATH, Some(WINDOW), "Open", &arguments);
    match timeout(BOUND, call).await {
        Ok(Ok(reply)) => reply.body().deserialize::<bool>().unwrap_or(false),
        _ => false,
    }
}

/// Under the service manager the window gets a unit of its own: in the core's it would end with
/// the core, which the window itself can restart. `ExitType=cgroup` lets an editor opened from
/// the window outlive it, as after a start from the menu.
fn window_command(program: &Path, opening: &Opening, managed: bool) -> Command {
    let mut command;
    if managed {
        command = Command::new("systemd-run");
        command.args([
            "--user",
            "--quiet",
            "--collect",
            "--slice=app.slice",
            "--property=ExitType=cgroup",
        ]);
        if let Some(token) = &opening.token {
            command.arg(format!("--setenv={TOKEN_ENV}={token}"));
        }
        command.arg("--").arg(program);
    } else {
        command = Command::new(program);
        match &opening.token {
            Some(token) => command.env(TOKEN_ENV, token),
            None => command.env_remove(TOKEN_ENV),
        };
    }
    command.arg(OPEN_FLAG).arg(&opening.address);
    command
}

fn start(mut command: Command) {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if detached_session(&mut command).is_ok()
        && let Ok(mut child) = command.spawn()
    {
        std::thread::spawn(move || child.wait());
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{BufRead, BufReader};
    use std::process::Child;

    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

    use super::*;
    use crate::desktop::editors::tests::Fixture;
    use crate::fake::notices::NoticeDesktop;

    const FIRST: &str = "?section=overview&waiting=first";
    const SECOND: &str = "?section=overview&waiting=second";
    const WAIT: Duration = Duration::from_secs(10);

    /// A session bus of the test's own.
    pub(crate) struct Bus {
        daemon: Child,
        pub(crate) address: String,
    }

    impl Bus {
        pub(crate) fn start() -> Self {
            let mut daemon = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--nopidfile", "--print-address"])
                .stdout(Stdio::piped())
                .spawn()
                .expect("start a private session bus");
            let mut address = String::new();
            BufReader::new(daemon.stdout.take().unwrap())
                .read_line(&mut address)
                .unwrap();
            Self {
                daemon,
                address: address.trim().into(),
            }
        }

        fn link(&self) -> DesktopLink {
            DesktopLink {
                program: None,
                managed: false,
                address: Some(self.address.clone()),
                ..DesktopLink::new(Some("test"))
            }
        }

        async fn desktop(&self, capabilities: &[&str]) -> NoticeDesktop {
            NoticeDesktop::start(Some(&self.address), capabilities)
                .await
                .unwrap()
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    async fn window(link: &DesktopLink) -> UnboundedReceiver<Opening> {
        let (sender, opened) = unbounded_channel();
        assert!(
            !link
                .serve_window(None, move |opening| sender.send(opening).is_ok())
                .await
        );
        opened
    }

    async fn next(opened: &mut UnboundedReceiver<Opening>) -> (String, Option<String>) {
        let opening = timeout(WAIT, opened.recv())
            .await
            .expect("an opening in time")
            .expect("the window still listens");
        (opening.address, opening.token)
    }

    async fn ask(core: &DesktopLink, address: &str) {
        assert!(
            core.notify("Shop · Lead", "Asks", None, "Open the question", address)
                .await
        );
    }

    #[tokio::test]
    async fn each_press_opens_its_own_row_with_its_token() {
        let bus = Bus::start();
        let (core, app) = (bus.link(), bus.link());
        let desktop = bus.desktop(&["actions", "body"]).await;
        let mut opened = window(&app).await;
        ask(&core, FIRST).await;
        ask(&core, SECOND).await;
        let shown = desktop.shown();
        for notice in &shown {
            assert_eq!(notice.actions, ["default", "Open the question"]);
        }
        desktop.press(shown[1].id, Some("token-2")).await.unwrap();
        desktop.press(shown[0].id, None).await.unwrap();
        assert_eq!(
            next(&mut opened).await,
            (SECOND.into(), Some("token-2".into()))
        );
        assert_eq!(next(&mut opened).await, (FIRST.into(), None));
    }

    #[tokio::test]
    async fn a_closed_notice_opens_nothing() {
        let bus = Bus::start();
        let (core, app) = (bus.link(), bus.link());
        let desktop = bus.desktop(&["actions"]).await;
        let mut opened = window(&app).await;
        ask(&core, FIRST).await;
        ask(&core, SECOND).await;
        let shown = desktop.shown();
        desktop.close(shown[0].id).await.unwrap();
        desktop.press(shown[0].id, None).await.unwrap();
        // Presses are answered in order, so the first one has been passed over by now.
        desktop.press(shown[1].id, None).await.unwrap();
        assert_eq!(next(&mut opened).await.0, SECOND);
        assert!(opened.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_service_without_actions_shows_the_notice_as_before() {
        let bus = Bus::start();
        let core = bus.link();
        let desktop = bus.desktop(&["body", "body-markup"]).await;
        assert!(
            core.notify(
                "Shop · Lead",
                "Asks",
                Some("https://example.org/?a=1&b=2"),
                "Open the question",
                FIRST
            )
            .await
        );
        let shown = desktop.shown();
        assert!(shown[0].actions.is_empty());
        assert_eq!(shown[0].body, "Asks\nhttps://example.org/?a=1&amp;b=2");
        let listener = core.listener.lock().await;
        assert!(listener.as_ref().unwrap().rows.lock().await.is_empty());
    }

    #[tokio::test]
    async fn a_restarted_service_does_not_press_an_old_number() {
        let bus = Bus::start();
        let (core, app) = (bus.link(), bus.link());
        let desktop = bus.desktop(&["actions"]).await;
        let mut opened = window(&app).await;
        ask(&core, FIRST).await;
        let old = desktop.shown()[0].id;
        desktop.stop().await.unwrap();

        let desktop = bus.desktop(&["actions"]).await;
        desktop.press(old, None).await.unwrap();
        ask(&core, SECOND).await;
        let new = desktop.shown()[0].id;
        assert_eq!(new, old, "the new service counts from the start");
        desktop.press(new, None).await.unwrap();
        assert_eq!(next(&mut opened).await.0, SECOND);
        assert!(opened.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_press_without_a_window_starts_ade_on_the_row() {
        use std::os::unix::fs::PermissionsExt;

        let bus = Bus::start();
        let scratch = Fixture::new("notice-start");
        let (program, said) = (scratch.0.join("ade-desktop"), scratch.0.join("said"));
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" \"${TOKEN_ENV}\" >'{0}.part'\nmv '{0}.part' '{0}'\n",
                said.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
        let core = DesktopLink {
            program: Some(program),
            ..bus.link()
        };
        let desktop = bus.desktop(&["actions"]).await;
        ask(&core, FIRST).await;
        desktop
            .press(desktop.shown()[0].id, Some("token"))
            .await
            .unwrap();
        let text = timeout(WAIT, async {
            loop {
                if let Ok(text) = std::fs::read_to_string(&said) {
                    return text;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the window was started");
        assert_eq!(text, format!("--open\n{FIRST}\ntoken\n"));
    }

    #[tokio::test]
    async fn a_window_started_on_a_row_gives_it_to_the_open_one() {
        let bus = Bus::start();
        let (first, second, third) = (bus.link(), bus.link(), bus.link());
        let mut opened = window(&first).await;
        let opening = Opening {
            address: SECOND.into(),
            token: Some("token".into()),
        };
        assert!(second.serve_window(Some(&opening), |_| true).await);
        assert_eq!(
            next(&mut opened).await,
            (SECOND.into(), Some("token".into()))
        );
        // An ordinary second start stays a window of its own.
        assert!(!third.serve_window(None, |_| true).await);
        assert!(opened.try_recv().is_err());
    }

    #[test]
    fn a_managed_core_starts_the_window_in_a_unit_of_its_own() {
        let opening = Opening {
            address: FIRST.into(),
            token: Some("token".into()),
        };
        let command = window_command(Path::new("/usr/bin/ade-desktop"), &opening, true);
        assert_eq!(command.get_program(), "systemd-run");
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(
            args[args.len() - 5..],
            [
                "--setenv=DESKTOP_STARTUP_ID=token",
                "--",
                "/usr/bin/ade-desktop",
                "--open",
                FIRST
            ]
        );
    }
}
