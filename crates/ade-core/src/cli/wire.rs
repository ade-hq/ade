use std::{io, time::Duration};

use ade_platform::{Platform, PlatformError};
use serde_json::Value;
use tokio::time::{Instant, error::Elapsed, sleep_until, timeout_at};
use uuid::Uuid;

use crate::{
    ipc::{Carrier, HELLO_BYTES, Local, Receive},
    wire::{
        JsonObject,
        common::Error,
        envelope::{Approval, Failure as ErrorResponse, RequestEnvelope, RequestTag, Success},
        session::{Auth, Bye, ClientInfo, Hello, HelloTag, ProtocolOffer, Welcome},
    },
};

use super::Failure;

const CONNECT_BOUND: Duration = Duration::from_secs(2);
const HELLO_BOUND: Duration = Duration::from_secs(5);
const ANSWER_BOUND: Duration = Duration::from_secs(30);
const RETRY_BOUND: Duration = Duration::from_secs(30);
/// How long a start waits for its answer before that: the core may be asking the client of the
/// account who pays (accounts.md 4.4). Both together end before an agent's own command is usually
/// cut, after two minutes.
pub(super) const LAUNCH_BOUND: Duration = Duration::from_secs(85);
/// When a start without an answer says that it goes on.
const SAYS_AFTER: Duration = Duration::from_secs(10);
const GOES_ON: &str = "ade: still starting. adehq may be asking the client who pays for the \
    account; this can take up to two minutes. Do not run the command again.";
const RETRY_PAUSE: Duration = Duration::from_millis(250);

pub(super) struct Client<'a> {
    platform: &'a Platform,
    auth: Auth,
    wire: Local,
    pub welcome: Welcome,
    pub approval_timeout: Duration,
    /// This command as a shell reads it back, which a wait for the owner hands to the core.
    pub command: Option<String>,
    ahead: Option<Ahead>,
    id: u32,
    /// The command has said that its start goes on (`GOES_ON`).
    said: bool,
}

/// The write that a command is still reading for.
#[derive(Clone, Copy)]
struct Ahead {
    op_id: Option<Uuid>,
    /// The end of the wait for the core, once a read has begun it.
    deadline: Option<Instant>,
}

impl<'a> Client<'a> {
    /// The first connection of a command. The core finds a session in its store, so a session
    /// waits for a core that is starting or stopping, as often and as long as a write does. A
    /// core that restarts has no endpoint for a moment, so after such an answer a try that finds
    /// no core is not the end. The command has sent no request by then.
    pub async fn open(platform: &'a Platform, auth: Auth) -> Result<Self, Failure> {
        let deadline = Instant::now() + RETRY_BOUND;
        let mut answer = match Self::connect(platform, auth.clone()).await {
            Err(failure) if not_open_yet(&failure) => failure,
            opened => return opened,
        };
        while Instant::now() < deadline {
            sleep_until((Instant::now() + RETRY_PAUSE).min(deadline)).await;
            match timeout_at(deadline, Self::connect(platform, auth.clone())).await {
                Ok(Err(failure)) if not_open_yet(&failure) => answer = failure,
                Ok(Err(failure)) if no_core(&failure) => {}
                Ok(opened) => return opened,
                Err(_) => break,
            }
        }
        Err(answer)
    }

    pub async fn connect(platform: &'a Platform, auth: Auth) -> Result<Self, Failure> {
        let connection = platform
            .ipc
            .connect(CONNECT_BOUND)
            .await
            .map_err(connect_error)?;
        let mut wire = Local::new(connection.stream);
        let hello = Hello {
            t: HelloTag::Hello,
            protocol: ProtocolOffer { versions: vec![1] },
            client: ClientInfo {
                name: "ade".into(),
                version: ade_platform::build_id().to_string(),
            },
            features: [
                "agents",
                "accounts",
                "usage",
                "control",
                "tasks",
                "project_run",
                "owner_pages",
                crate::wire::worktrees::CLEANUP_FEATURE,
                crate::wire::tasks::NOT_DONE_FEATURE,
                crate::wire::tasks::WAIT_END_FEATURE,
                crate::wire::strictness::FEATURE,
            ]
            .map(String::from)
            .to_vec(),
            auth: Some(auth.clone()),
        };
        let deadline = Instant::now() + HELLO_BOUND;
        let frame = timeout_at(deadline, async {
            wire.send(&serde_json::to_string(&hello).expect("hello serializes"))
                .await
                .ok()?;
            receive(&mut wire, HELLO_BYTES).await
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(handshake_lost)?;
        if frame["t"] == "bye" {
            return Err(bye_error(frame, true).unwrap_or_else(handshake_lost));
        }
        if frame["t"] != "welcome" {
            return Err(handshake_lost());
        }
        if frame["protocol"] != 1
            || !frame["features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|feature| feature == "control"))
        {
            return Err(old_core());
        }
        let welcome = serde_json::from_value(frame).map_err(|_| handshake_lost())?;
        Ok(Self {
            platform,
            auth,
            wire,
            welcome,
            approval_timeout: Duration::from_secs(540),
            command: None,
            ahead: None,
            id: 0,
            said: false,
        })
    }

    /// From here to its first write the command reads what the write needs. Those reads wait for
    /// the core as the write does, and one deadline ends the wait of them all. `op_id` is the
    /// write's, when it has one.
    pub fn expect_write(&mut self, op_id: Option<Uuid>) {
        self.ahead = Some(Ahead {
            op_id,
            deadline: None,
        });
    }

    pub async fn call(&mut self, op: &str, args: Value) -> Result<Value, Failure> {
        super::approval::call(self, op, args, None, None).await
    }

    pub(super) fn write_id(&self, op_id: Option<Uuid>) -> Uuid {
        op_id
            .or(self.ahead.and_then(|ahead| ahead.op_id))
            .unwrap_or_else(Uuid::now_v7)
    }

    pub async fn write(
        &mut self,
        op: &str,
        args: Value,
        op_id: Option<Uuid>,
        bound: Option<Duration>,
    ) -> Result<Value, Failure> {
        let op_id = self.write_id(op_id);
        super::approval::call(self, op, args, Some(op_id), bound).await
    }

    pub async fn wait_call(
        &mut self,
        op: &str,
        args: Value,
        wait_ms: u32,
    ) -> Result<Value, Failure> {
        let bound = Duration::from_millis(u64::from(wait_ms)) + CONNECT_BOUND;
        self.request(op, args, None, None, Some(bound)).await
    }

    /// False while the core cannot look the session up yet.
    pub async fn reconnect(&mut self) -> Result<bool, Failure> {
        let mut connected = match Self::connect(self.platform, self.auth.clone()).await {
            Ok(connected) => connected,
            Err(error) if not_open_yet(&error) => {
                crate::projects::create::fault::point("cli_session_reconnect_starting");
                return Ok(false);
            }
            Err(error) => return Err(error),
        };
        connected.approval_timeout = self.approval_timeout;
        connected.ahead = self.ahead;
        connected.said = self.said;
        connected.command.clone_from(&self.command);
        *self = connected;
        Ok(true)
    }

    pub(super) fn save_session(
        &self,
        opened: &crate::wire::control::SessionOpenResult,
    ) -> Result<(), Failure> {
        ade_platform::portable::names::check_slug(&opened.session.name)
            .map_err(|_| Failure::unknown(None))?;
        let paths = self.platform.paths.as_ref();
        let file = paths.dirs().state.join("cli").join(&opened.session.name);
        crate::lan::records::write_private(paths, &file, opened.proof.as_bytes()).map_err(|_| {
            Failure::new(
                1,
                "session_save_failed",
                "The core opened the session, but ade could not save its proof",
                "Check the ADE state directory and open the session again.",
            )
        })
    }

    // Reuse the same operation id and arguments if the first connection lost its answer. A read
    // before a write is asked again in the same way; a write without an operation id never is.
    pub(super) async fn request(
        &mut self,
        op: &str,
        args: Value,
        op_id: Option<Uuid>,
        approval_id: Option<&str>,
        answer_bound: Option<Duration>,
    ) -> Result<Value, Failure> {
        let answer_bound = answer_bound.unwrap_or(ANSWER_BOUND);
        self.id = self.id.wrapping_add(1);
        let request = RequestEnvelope {
            t: RequestTag::Req,
            id: self.id,
            op: op.into(),
            args: serde_json::from_value(args).expect("request args are an object"),
            op_id: op_id.map(|id| id.to_string()),
            approval: approval_id.map(|approval_id| Approval {
                approval_id: approval_id.into(),
            }),
            extensions: JsonObject::new(),
        };
        let frame = serde_json::to_string(&request).expect("request serializes");
        let write = op_id.is_some()
            || matches!(
                op,
                "role.keep" | "role.reap" | "role.set_sandbox" | "control.session.open"
            );
        let ahead = if write { self.ahead.take() } else { self.ahead };
        let starts = matches!(op, "agent.start" | "agent.relaunch");
        let mut said = self.said;
        let answer = self.answered(&frame, request.id, Instant::now() + answer_bound, write);
        let first = saying_after(answer, || {
            if starts && !said {
                eprintln!("{GOES_ON}");
                said = true;
            }
        })
        .await;
        self.said = said;
        let late = first.is_err();
        let first = first.ok().flatten();
        if op_id.is_none() && (write || ahead.is_none()) {
            return first.unwrap_or_else(|| {
                let mut lost = Failure::unknown(None);
                lost.late = late;
                Err(lost)
            });
        }
        let mut last = match first {
            Some(result) if settled(&result) => return result,
            unsettled => unsettled,
        };

        let deadline = ahead
            .and_then(|ahead| ahead.deadline)
            .unwrap_or_else(|| Instant::now() + RETRY_BOUND);
        if let Some(ahead) = &mut self.ahead {
            ahead.deadline = Some(deadline);
        }
        while let Ok(reconnect) = timeout_at(deadline, self.reconnect()).await {
            match reconnect {
                Ok(true) => {
                    self.id = request.id;
                    match self.exchange(&frame, request.id, deadline, write).await {
                        Some(result) if settled(&result) => return result,
                        unsettled => last = unsettled.or(last),
                    }
                }
                Err(error) if session_unknown(&error) => return Err(error),
                Ok(false) | Err(_) => {}
            }
            sleep_until((Instant::now() + RETRY_PAUSE).min(deadline)).await;
            if Instant::now() >= deadline {
                break;
            }
        }
        match (op_id.or(ahead.and_then(|ahead| ahead.op_id)), last) {
            // Nothing was sent that could be looked up, so the core's own answer says more.
            (None, Some(answer)) => answer,
            (op_id, _) => Err(Failure::unknown(op_id)),
        }
    }

    async fn exchange(
        &mut self,
        frame: &str,
        id: u32,
        deadline: Instant,
        write: bool,
    ) -> Option<Result<Value, Failure>> {
        self.answered(frame, id, deadline, write)
            .await
            .ok()
            .flatten()
    }

    /// The same, and `Err` where the deadline came while the connection stood. `None` is an
    /// exchange that ended by itself without an answer.
    async fn answered(
        &mut self,
        frame: &str,
        id: u32,
        deadline: Instant,
        write: bool,
    ) -> Result<Option<Result<Value, Failure>>, Elapsed> {
        timeout_at(deadline, async {
            self.wire.send(frame).await.ok()?;
            loop {
                let frame = receive(&mut self.wire, self.welcome.limits.max_frame_bytes).await?;
                match frame["t"].as_str() {
                    Some("bye") if write => return None,
                    Some("bye") => {
                        return bye_error(frame, false).filter(|err| err.exit == 3).map(Err);
                    }
                    Some("res") if frame["id"] == id => {
                        return if frame["ok"] == true {
                            let reply: Success<JsonObject> = serde_json::from_value(frame).ok()?;
                            Some(Ok(Value::Object(reply.result)))
                        } else {
                            let reply: ErrorResponse = serde_json::from_value(frame).ok()?;
                            Some(Err(Failure::wire(reply.error)))
                        };
                    }
                    Some("evt") => continue,
                    _ => return None,
                }
            }
        })
        .await
    }
}

/// The end of `work`. `say` is called once where that takes long.
async fn saying_after<T>(work: impl Future<Output = T>, say: impl FnOnce()) -> T {
    let mut work = std::pin::pin!(work);
    if let Ok(done) = timeout_at(Instant::now() + SAYS_AFTER, work.as_mut()).await {
        return done;
    }
    say();
    work.await
}

/// The core answered a hello, but its store is not open yet or is closing.
fn not_open_yet(failure: &Failure) -> bool {
    matches!(failure.error.code.as_str(), "not_ready" | "shutting_down")
}

/// No core answered: there is no endpoint, or the connection ended first.
fn no_core(failure: &Failure) -> bool {
    matches!(
        failure.error.code.as_str(),
        "core_not_running" | "core_unreachable"
    )
}

fn session_unknown(failure: &Failure) -> bool {
    failure.error.code == "unauthenticated"
        && failure.error.details.get("reason").and_then(Value::as_str) == Some("session_unknown")
}

/// Whether the core has said that the session is closed or that its time is over. An open command
/// of a session that is closed ends with `capability_revoked`, which has other causes too, so the
/// core is asked once more.
pub(super) async fn session_over(platform: &Platform, auth: Auth, failure: &Failure) -> bool {
    let over =
        |failure: &Failure| session_unknown(failure) || failure.error.code == "session_expired";
    if failure.error.code != "capability_revoked" {
        return over(failure);
    }
    let again = Client::connect(platform, auth).await;
    again.err().is_some_and(|failure| over(&failure))
}

fn settled(answer: &Result<Value, Failure>) -> bool {
    answer.as_ref().err().is_none_or(|err| {
        !matches!(
            err.error.code.as_str(),
            "op_in_progress" | "not_ready" | "shutting_down"
        )
    })
}

async fn receive(wire: &mut Local, limit: u64) -> Option<Value> {
    let Receive::Text(text) = wire.receive(limit).await else {
        return None;
    };
    serde_json::from_str(&text).ok()
}

fn connect_error(error: PlatformError) -> Failure {
    match error {
        PlatformError::Io { source, .. } if source.kind() == io::ErrorKind::PermissionDenied => {
            Failure::new(
                7,
                "socket_blocked",
                "A client sandbox or socket permissions blocked the ADE connection",
                "Ask the owner to allow access to the local ADE socket.",
            )
        }
        PlatformError::Timeout { .. } => Failure::new(
            7,
            "core_not_running",
            "ADE is not running",
            "Ask the owner to start ADE.",
        ),
        _ => Failure::new(
            7,
            "core_unreachable",
            "The ADE socket is unavailable",
            "Ask the owner to check ADE.",
        ),
    }
}

pub(super) fn old_core() -> Failure {
    Failure::new(
        7,
        "core_too_old",
        "The running core does not support this version of ade",
        "Ask the owner to restart ADE.",
    )
}

fn handshake_lost() -> Failure {
    Failure::new(
        7,
        "core_unreachable",
        "The adehq core did not complete the handshake",
        "Ask the owner to check ADE.",
    )
}

fn bye_error(frame: Value, during_hello: bool) -> Option<Failure> {
    let bye: Bye = serde_json::from_value(frame).ok()?;
    let details = bye.details.unwrap_or_default();
    // Before control callers landed, the core reserved both auth schemes in the
    // schema but rejected them with a bare unauthenticated bye.
    if bye.code == "unsupported_version"
        || (during_hello && bye.code == "unauthenticated" && details.is_empty())
    {
        return Some(old_core());
    }
    if details
        .get("reason")
        .is_some_and(|reason| reason == "control_unavailable")
    {
        let message = match details.get("cause").and_then(Value::as_str) {
            Some("no_containment") => {
                "This adehq core cannot offer role control without process containment"
            }
            Some("platform") => "This platform does not offer ADE role control",
            _ => "This adehq core cannot offer role control",
        };
        let mut failure = Failure::new(
            7,
            bye.code,
            message,
            "Ask the owner to check role control in ADE.",
        );
        failure.error.details = details;
        return Some(failure);
    }
    let failure = Failure::wire(Error {
        code: bye.code,
        message: bye.message,
        retryable: bye.reconnect_after_ms.is_some(),
        admitted: false,
        details,
    });
    // A session's hello gets the state of a core that is not ready (core-ipc 1.3).
    let not_ready =
        during_hello && (not_open_yet(&failure) || failure.error.code == "store_unavailable");
    Some(if failure.exit == 3 || not_ready {
        failure
    } else {
        handshake_lost()
    })
}

#[cfg(test)]
mod tests {
    use std::{
        ops::Range,
        process::ExitCode,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use super::*;
    use crate::wire::{
        common::{AuthScheme, CoreInfo, CoreState, Principal, PrincipalKind},
        session::WelcomeTag,
    };
    use ade_platform::{
        BoxFuture, EndpointAddress, InstanceGuard, IpcConnection, IpcListener, LocalIpc,
    };
    use serde_json::json;

    #[test]
    fn no_usable_core_diagnostics_are_distinct() {
        let missing = connect_error(PlatformError::Timeout {
            what: "test",
            after: CONNECT_BOUND,
        });
        let blocked = connect_error(PlatformError::Io {
            op: "connect",
            source: io::ErrorKind::PermissionDenied.into(),
        });
        let rejection = |code: &str| {
            bye_error(
                json!({
                    "t":"bye","code":code,"message":"test","reconnect_after_ms":null
                }),
                true,
            )
            .unwrap()
        };
        let unsupported = rejection("unsupported_version");
        assert_eq!(rejection("unauthenticated").error.code, "core_too_old");
        assert_eq!(
            bye_error(
                json!({
                    "t":"bye","code":"unauthenticated","message":"test","reconnect_after_ms":null,
                    "details":{"reason":"session_unknown"}
                }),
                true
            )
            .unwrap()
            .exit,
            3
        );
        let control =
            |cause| {
                bye_error(json!({
                "t":"bye","code":"unauthenticated","message":"test","reconnect_after_ms":null,
                "details":{"reason":"control_unavailable","cause":cause}
            }), true)
            .unwrap()
            };
        let cases = [
            missing,
            blocked,
            unsupported,
            control("no_containment"),
            control("platform"),
        ];
        let mut messages = std::collections::HashSet::new();
        for failure in cases {
            assert_eq!(failure.exit, 7);
            assert!(messages.insert(failure.error.message));
        }
    }

    /// Only a held store opens by itself, so only its answer may promise that.
    #[test]
    fn an_unusable_store_is_promised_to_open_only_when_it_is_held() {
        for state in [
            "store_too_new",
            "migration_failed",
            "foreign",
            "locked",
            "unavailable",
        ] {
            let failure = bye_error(
                json!({
                    "t":"bye","code":"store_unavailable","message":"test",
                    "reconnect_after_ms":null,"details":{"state":state}
                }),
                true,
            )
            .unwrap();
            assert_eq!(failure.error.code, "store_unavailable");
            assert_eq!(failure.exit, 1);
            assert_eq!(
                failure.hint.contains("opens it by itself"),
                state == "locked",
                "{state}"
            );
        }
    }

    /// An endpoint that some tries do not find, as while a core restarts. It waits in the test's
    /// virtual time; the fake one waits by the real clock.
    struct Endpoint {
        fake: Arc<dyn LocalIpc>,
        gone: Range<usize>,
        tries: AtomicUsize,
    }

    impl LocalIpc for Endpoint {
        fn address(&self) -> Result<EndpointAddress, PlatformError> {
            self.fake.address()
        }

        fn bind(&self, guard: &InstanceGuard) -> Result<Box<dyn IpcListener>, PlatformError> {
            self.fake.bind(guard)
        }

        fn connect(
            &self,
            timeout: Duration,
        ) -> BoxFuture<'_, Result<IpcConnection, PlatformError>> {
            Box::pin(async move {
                if self
                    .gone
                    .contains(&self.tries.fetch_add(1, Ordering::Relaxed))
                {
                    tokio::time::sleep(timeout).await;
                    return Err(PlatformError::Timeout {
                        what: "test",
                        after: timeout,
                    });
                }
                self.fake.connect(timeout).await
            })
        }
    }

    /// A platform whose endpoint the tries in `gone` do not find, counted from 0.
    fn endpoint_gone_for(
        root: &std::path::Path,
        gone: Range<usize>,
    ) -> (Platform, Box<dyn IpcListener>, InstanceGuard) {
        let (mut platform, _) =
            ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(root)).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let listener = platform.ipc.bind(&guard).unwrap();
        platform.ipc = Arc::new(Endpoint {
            fake: platform.ipc.clone(),
            gone,
            tries: AtomicUsize::new(0),
        });
        (platform, listener, guard)
    }

    fn session() -> Auth {
        Auth {
            scheme: AuthScheme::CliApproval,
            proof: Some("c2Vzc2lvbg==".into()),
        }
    }

    fn not_ready() -> String {
        json!({
            "t":"bye","code":"not_ready","message":"The core is starting",
            "reconnect_after_ms":250,"details":{"retry_after_ms":100}
        })
        .to_string()
    }

    #[tokio::test]
    async fn a_core_that_still_requires_the_role_title_gets_one_retry_with_the_same_id() {
        let root = tempfile::tempdir().unwrap();
        let (platform, mut listener, _guard) = endpoint_gone_for(root.path(), 0..0);
        let server = tokio::spawn(async move {
            let mut wire = Local::new(listener.accept().await.unwrap().stream);
            receive(&mut wire, HELLO_BYTES).await.unwrap();
            let welcome = json!({
                "t":"welcome","protocol":1,
                "core":{"version":"1","instance_id":Uuid::now_v7(),
                    "boot":"fixture","state":"ready","started_at":"2026-01-01T00:00:00Z"},
                "features":["control"],"limits":crate::ipc::default_limits(),
                "principal":{"kind":"cli","via":"cli-approval","session":"desk"},"grants":[]
            });
            wire.send(&welcome.to_string()).await.unwrap();
            let omitted = receive(&mut wire, HELLO_BYTES).await.unwrap();
            assert_eq!(omitted["op"], "agent.start");
            assert_eq!(omitted["args"]["role"], json!({"key":"dev"}));
            let refusal = json!({
                "t":"res","id":omitted["id"],"ev":0,"ok":false,
                "error":{"code":"invalid_argument","message":"Invalid request argument",
                    "retryable":false,"admitted":false,"details":{"pointer":"/args/role/title"}}
            });
            wire.send(&refusal.to_string()).await.unwrap();
            let named = receive(&mut wire, HELLO_BYTES).await.unwrap();
            assert_eq!(named["op"], "agent.start");
            assert_eq!(named["op_id"], omitted["op_id"]);
            assert_eq!(named["args"]["role"], json!({"key":"dev","title":"dev"}));
            let reply = json!({
                "t":"res","id":named["id"],"ev":0,"ok":true,"result":{"role":{"title":"dev"}}
            });
            wire.send(&reply.to_string()).await.unwrap();
        });
        let mut client = Client::open(&platform, session())
            .await
            .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        let op_id = Uuid::now_v7();
        client.expect_write(Some(op_id));
        let result = super::super::roles::start_with_title_fallback(
            &mut client,
            json!({"role":{"key":"dev"}}),
            "dev",
            None,
        )
        .await
        .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        assert_eq!(result["role"]["title"], "dev");
        server.await.unwrap();
    }

    /// Event: a start takes longer than a command waits, as with a long migration, or the core
    /// answers twice and is gone.
    #[tokio::test(start_paused = true)]
    async fn a_session_waits_for_a_starting_core_for_thirty_seconds() {
        for answered in [usize::MAX, 2] {
            let root = tempfile::tempdir().unwrap();
            let (platform, mut listener, _guard) =
                endpoint_gone_for(root.path(), answered..usize::MAX);
            let hellos = Arc::new(AtomicUsize::new(0));
            let seen = hellos.clone();
            let server = tokio::spawn(async move {
                loop {
                    let mut wire = Local::new(listener.accept().await.unwrap().stream);
                    // The last hello is given up at the deadline, before its answer.
                    if receive(&mut wire, HELLO_BYTES).await.is_some() {
                        seen.fetch_add(1, Ordering::Relaxed);
                        let _ = wire.send(&not_ready()).await;
                    }
                }
            });
            let started = Instant::now();
            let failure = Client::open(&platform, session()).await.err().unwrap();
            let waited = started.elapsed();
            assert_eq!(failure.error.code, "not_ready");
            assert_eq!(failure.exit, 1);
            assert!(
                (Duration::from_secs(30)..Duration::from_millis(30_100)).contains(&waited),
                "{waited:?}"
            );
            assert!(hellos.load(Ordering::Relaxed) > 1);
            server.abort();
        }
    }

    /// Event: the core restarts while a command waits for it, and for a moment nothing listens.
    #[tokio::test(start_paused = true)]
    async fn a_session_command_goes_through_when_the_core_restarts_meanwhile() {
        let root = tempfile::tempdir().unwrap();
        let (platform, mut listener, _guard) = endpoint_gone_for(root.path(), 1..2);
        let server = tokio::spawn(async move {
            let mut wire = Local::new(listener.accept().await.unwrap().stream);
            receive(&mut wire, HELLO_BYTES).await.unwrap();
            wire.send(&not_ready()).await.unwrap();

            let mut wire = Local::new(listener.accept().await.unwrap().stream);
            receive(&mut wire, HELLO_BYTES).await.unwrap();
            let welcome = Welcome {
                t: WelcomeTag::Welcome,
                protocol: 1,
                core: CoreInfo {
                    version: "1".into(),
                    instance_id: Uuid::now_v7().to_string(),
                    installation_id: None,
                    build: None,
                    boot: "fixture".into(),
                    state: CoreState::Ready,
                    started_at: "2026-01-01T00:00:00Z".into(),
                },
                features: vec!["control".into()],
                limits: crate::ipc::default_limits(),
                principal: Principal {
                    kind: PrincipalKind::Cli,
                    via: AuthScheme::CliApproval,
                    role_id: None,
                    project_id: None,
                    generation: None,
                    device_id: None,
                    set: None,
                    session: Some("desk".into()),
                },
                grants: Vec::new(),
                session: None,
            };
            wire.send(&serde_json::to_string(&welcome).unwrap())
                .await
                .unwrap();
            let request = receive(&mut wire, HELLO_BYTES).await.unwrap();
            assert_eq!(request["op"], "control.context");
            let reply =
                json!({"t":"res","id":request["id"],"ok":true,"ev":0,"result":{"role":null}});
            wire.send(&reply.to_string()).await.unwrap();
        });
        let mut client = Client::open(&platform, session())
            .await
            .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        let result = client
            .request("control.context", json!({}), None, None, None)
            .await
            .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        assert_eq!(result, json!({"role":null}));
        server.await.unwrap();
    }

    /// Event: `ade event wait` has an end of its own, and the answer to a slice that did not name that end
    /// comes after it. The command asks once more, now with the end, and only that answer is its result.
    #[tokio::test(start_paused = true)]
    async fn a_wait_ends_only_with_the_answer_to_the_slice_that_named_its_end() {
        let root = tempfile::tempdir().unwrap();
        let (platform, mut listener, _guard) = endpoint_gone_for(root.path(), 0..0);
        let server = tokio::spawn(async move {
            let mut wire = Local::new(listener.accept().await.unwrap().stream);
            receive(&mut wire, HELLO_BYTES).await.unwrap();
            let welcome = json!({
                "t":"welcome","protocol":1,
                "core":{"version":"1","instance_id":Uuid::now_v7(),
                    "boot":"fixture","state":"ready","started_at":"2026-01-01T00:00:00Z"},
                "features":["control", crate::wire::tasks::WAIT_END_FEATURE],
                "limits":crate::ipc::default_limits(),
                "principal":{"kind":"cli","via":"cli-approval","session":"desk"},"grants":[]
            });
            wire.send(&welcome.to_string()).await.unwrap();
            let mut asked = Vec::new();
            for (after_ms, says) in [(61_500, "the late answer"), (5_000, "the last word")] {
                let request = receive(&mut wire, HELLO_BYTES).await.unwrap();
                tokio::time::sleep(Duration::from_millis(after_ms)).await;
                let reply = json!({"t":"res","id":request["id"],"ev":0,"ok":true,
                    "result":{"state":"timeout","met":[],"messages":[],"now":says}});
                asked.push(request["args"].clone());
                wire.send(&reply.to_string()).await.unwrap();
            }
            asked
        });
        let mut client = Client::open(&platform, session())
            .await
            .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        let mail = vec![json!({"kind":"mail"})];
        let end = Some(Duration::from_secs(61));
        let result = crate::cli::events::wait(&mut client, mail, end)
            .await
            .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        assert_eq!(
            result["now"], "the last word",
            "it ended on an answer that knew nothing of its end"
        );
        let asked = server.await.unwrap();
        assert_eq!(asked[0].get("ends_in_ms"), None, "the first slice");
        assert_eq!(asked[1]["ends_in_ms"], 0, "the slice after the end");
    }

    /// Event: a person closes a session while its command waits for mail.
    #[tokio::test]
    async fn only_a_core_with_an_open_store_says_that_a_session_is_over() {
        let bye = |code: &str, details: Value| {
            json!({"t":"bye","code":code,"message":"test","reconnect_after_ms":null,
                "details":details})
        };
        let unknown = bye("unauthenticated", json!({"reason":"session_unknown"}));
        let expired = bye("session_expired", json!({"name":"desk"}));
        let revoked = bye("capability_revoked", json!({}));
        let starting = bye("not_ready", json!({"retry_after_ms":100}));
        let stopping = bye("shutting_down", json!({}));
        let held = bye("store_unavailable", json!({"state":"locked"}));
        let stranger = bye("unauthenticated", json!({"reason":"peer_gone"}));
        for (answer, again, over) in [
            (&unknown, None, true),
            (&expired, None, true),
            (&starting, None, false),
            (&stopping, None, false),
            (&held, None, false),
            (&stranger, None, false),
            (&revoked, Some(&unknown), true),
            (&revoked, Some(&expired), true),
            (&revoked, Some(&starting), false),
            (&revoked, Some(&held), false),
        ] {
            let root = tempfile::tempdir().unwrap();
            let (platform, mut listener, _guard) = endpoint_gone_for(root.path(), 0..0);
            let server = tokio::spawn({
                let again = again.map(Value::to_string);
                async move {
                    let mut wire = Local::new(listener.accept().await.unwrap().stream);
                    receive(&mut wire, HELLO_BYTES).await.unwrap();
                    let again = again.expect("the core is asked only after a revoked connection");
                    wire.send(&again).await.unwrap();
                }
            });
            let failure = bye_error(answer.clone(), true).unwrap();
            assert_eq!(
                session_over(&platform, session(), &failure).await,
                over,
                "{answer} {again:?}"
            );
            if again.is_some() {
                server.await.unwrap();
            } else {
                assert!(!server.is_finished());
                server.abort();
            }
        }
    }

    /// What a core answers an operation with, and from which second on. Until then, and to every
    /// operation that has no answer, it says that it is starting.
    type Ready = fn(&str) -> Option<(u64, Value)>;

    /// Runs `ade` with `words`, without a session, on a core that starts as `ready` says. Gives the
    /// command's end, how long it took and the requests in the order of their arrival.
    async fn outside(words: &[&str], ready: Ready) -> (Result<(), Failure>, Duration, Vec<Value>) {
        outside_answering(words, move |request| ready(request["op"].as_str().unwrap())).await
    }

    async fn outside_answering(
        words: &[&str],
        ready: impl Fn(&Value) -> Option<(u64, Value)> + Send + Sync + 'static,
    ) -> (Result<(), Failure>, Duration, Vec<Value>) {
        let (ended, waited, asked, _) = outside_held(words, false, ready).await;
        (ended, waited, asked)
    }

    /// The same, and whether the command said that a start goes on. With `held` a request waits in
    /// the core for its second instead of a refusal.
    async fn outside_held(
        words: &[&str],
        held: bool,
        ready: impl Fn(&Value) -> Option<(u64, Value)> + Send + Sync + 'static,
    ) -> (Result<(), Failure>, Duration, Vec<Value>, bool) {
        let (ended, waited, asked, said) = outside_exit(words, held, ready).await;
        (ended.map(|_| ()), waited, asked, said)
    }

    /// The same, with the exit code of a command that ended without a failure.
    async fn outside_exit(
        words: &[&str],
        held: bool,
        ready: impl Fn(&Value) -> Option<(u64, Value)> + Send + Sync + 'static,
    ) -> (Result<ExitCode, Failure>, Duration, Vec<Value>, bool) {
        let root = tempfile::tempdir().unwrap();
        let (platform, mut listener, _guard) = endpoint_gone_for(root.path(), 0..0);
        let auth = Auth {
            scheme: AuthScheme::CliApproval,
            proof: None,
        };
        let welcome = json!({
            "t":"welcome","protocol":1,
            "core":{"version":"1","instance_id":Uuid::now_v7(),
                "boot":"fixture","state":"starting",
                "started_at":"2026-01-01T00:00:00Z"},
            "features":["control"],"limits":crate::ipc::default_limits(),
            "principal":{"kind":"cli","via":"cli-approval"},"grants":[]
        })
        .to_string();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let requests = asked.clone();
        let ready = Arc::new(ready);
        let started = Instant::now();
        let server = tokio::spawn(async move {
            // A new connection says hello while the one before it is still open.
            loop {
                let mut wire = Local::new(listener.accept().await.unwrap().stream);
                let (welcome, requests, ready) = (welcome.clone(), requests.clone(), ready.clone());
                tokio::spawn(async move {
                    // The last try is given up at the deadline, at any point of it.
                    if receive(&mut wire, HELLO_BYTES).await.is_none()
                        || wire.send(&welcome).await.is_err()
                    {
                        return;
                    }
                    while let Some(request) = receive(&mut wire, HELLO_BYTES).await {
                        requests.lock().unwrap().push(request.clone());
                        let from = ready(&request).filter(|_| held).map(|(from, _)| from);
                        if let Some(from) = from {
                            sleep_until(started + Duration::from_secs(from)).await;
                        }
                        let mut reply = json!({"t":"res","id":request["id"],"ev":0});
                        match ready(&request) {
                            Some((from, result)) if started.elapsed().as_secs() >= from => {
                                reply["ok"] = json!(true);
                                reply["result"] = result;
                            }
                            _ => {
                                reply["ok"] = json!(false);
                                reply["error"] = json!({
                                    "code":"not_ready","message":"The core is starting",
                                    "retryable":true,"admitted":false,
                                    "details":{"retry_after_ms":100}
                                });
                            }
                        }
                        if wire.send(&reply.to_string()).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        let words = words.iter().map(Into::into).collect();
        let args = crate::cli::Args::parse(words, false)
            .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        let mut client = Client::open(&platform, auth)
            .await
            .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        let ended = crate::cli::commands::execute(&mut client, args).await;
        let waited = started.elapsed();
        server.abort();
        let asked = asked.lock().unwrap().clone();
        (ended, waited, asked, client.said)
    }

    /// An exit code shows what it is only in its debug form.
    fn exit_code(ended: &Result<ExitCode, Failure>) -> String {
        format!("{:?}", ended.as_ref().ok())
    }

    fn exits(code: u8) -> String {
        format!("{:?}", Some(ExitCode::from(code)))
    }

    /// The operations in the order of their first request.
    fn operations(asked: &[Value]) -> Vec<&str> {
        let mut names: Vec<_> = asked
            .iter()
            .map(|ask| ask["op"].as_str().unwrap())
            .collect();
        names.dedup();
        names
    }

    #[tokio::test(start_paused = true)]
    async fn mail_resolves_saved_and_displayed_titles_to_one_recipient() {
        const ID: &str = "01a254bc-f780-7003-8003-5eed00000001";
        fn saved_title() -> String {
            let titles: Value =
                serde_json::from_str(include_str!("../../../../ui/src/team/role-titles.json"))
                    .unwrap();
            titles
                .as_object()
                .unwrap()
                .iter()
                .find(|(_, name)| name.as_str() == Some("Development"))
                .unwrap()
                .0
                .clone()
        }
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), "Read the plan.").unwrap();
        let path = file.path().to_str().unwrap();
        let title = saved_title();
        for to in [title.as_str(), "Development"] {
            let words = [
                "mail",
                "send",
                "--project",
                "alpha",
                "--to",
                to,
                "--text-file",
                path,
            ];
            let (ended, _, asked) = outside(&words, |op| match op {
                "project.list" => Some((0, json!({"projects":[{"id":"project","key":"alpha"}]}))),
                "role.list" => Some((
                    0,
                    json!({"roles":[{
                        "id":ID,"key":"old-dev","title":saved_title(),"legacy_title":"Development"
                    }]}),
                )),
                "mail.send" => Some((0, json!({"message":{"id":"letter"}}))),
                _ => None,
            })
            .await;
            assert!(ended.is_ok());
            assert_eq!(
                operations(&asked),
                ["project.list", "role.list", "mail.send"]
            );
            assert_eq!(
                asked.last().unwrap()["args"]["to"],
                json!({"kind":"role","role_id":ID})
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn reap_does_not_count_removed_roles_as_ambiguous_live_titles() {
        reap_by_live_title(
            "Worker",
            json!({"id":"live","key":"current-worker","title":"Worker"}),
            json!({"id":"removed","key":"old-worker","title":"Worker","removed_at":"2026-12-10T00:00:00Z"}),
        )
        .await;
    }

    #[tokio::test(start_paused = true)]
    async fn reap_prefers_a_live_display_title_to_a_removed_saved_title() {
        reap_by_live_title(
            "Development",
            json!({"id":"live","key":"current-development","title":"Product development","legacy_title":"Development"}),
            json!({"id":"removed","key":"old-development","title":"Development","removed_at":"2026-12-10T00:00:00Z"}),
        )
        .await;
    }

    async fn reap_by_live_title(name: &str, live: Value, removed: Value) {
        // A batch can require historical lookup for a different name.
        let archived = json!({
            "id":"history","key":"archived","title":"Another role","removed_at":"2026-12-10T00:00:00Z"
        });
        let words = ["role", "reap", "--project", "alpha", name, "archived"];
        let (ended, _, asked) =
            outside_answering(&words, move |request| match request["op"].as_str()? {
                "project.list" => Some((0, json!({"projects":[{"id":"project","key":"alpha"}]}))),
                "role.list" if request["args"]["include_removed"] == true => {
                    Some((0, json!({"roles":[live, removed, archived]})))
                }
                "role.list" => Some((0, json!({"roles":[live]}))),
                "role.reap" => Some((0, json!({"reaped":[],"kept":[]}))),
                _ => None,
            })
            .await;
        if let Err(failure) = ended {
            panic!("reap by {name:?} failed: {}", failure.error.message);
        }
        let reap = asked.iter().find(|request| request["op"] == "role.reap");
        assert_eq!(
            reap.unwrap()["args"]["role_ids"],
            json!(["live", "history"])
        );
    }

    /// Event: the client of the account does not say for long who pays, so the core answers a start
    /// late, or not in time at all. An agent's own command is usually cut after two minutes. A quick
    /// answer comes without a word on the wait.
    #[tokio::test(start_paused = true)]
    async fn a_start_waits_for_a_late_answer_and_ends_before_an_agents_command_is_cut() {
        let brief = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(brief.path(), "Go on.").unwrap();
        let brief = brief.path().to_str().unwrap();
        let start = [
            "role",
            "start",
            "dev",
            "--project",
            "alpha",
            "--main",
            "--client",
            "claude_code",
            "--brief",
            brief,
        ];
        let relaunch = ["role", "relaunch", "dev", "--project", "alpha", "--resume"];
        let short_wait = [&relaunch[..], &["--wait-rest", "1"]].concat();
        for (words, op) in [
            (&start[..], "agent.start"),
            (&relaunch[..], "agent.relaunch"),
            (&short_wait[..], "agent.relaunch"),
        ] {
            for (late, tries) in [(5, 1), (100, 2), (1_000, 2)] {
                let (ended, waited, asked, said) = outside_held(words, true, move |request| {
                    match request["op"].as_str()? {
                        "project.list" => {
                            Some((0, json!({"projects":[{"id":"project","key":"alpha"}]})))
                        }
                        "role.list" => Some((
                            0,
                            json!({"roles":[{"id":"role","key":"dev","terminal_id":"tab"}]}),
                        )),
                        "terminal.list" => {
                            Some((0, json!({"terminals":[{"id":"tab","generation":1}]})))
                        }
                        named if named == op => Some((
                            late,
                            json!({"role":{"key":"dev","control":{"launch":{"state":"brief_running"}}},
                                "terminal":{"id":"tab","generation":2,"agent":{}}}),
                        )),
                        _ => None,
                    }
                })
                .await;
                let sent: Vec<_> = asked.iter().filter(|ask| ask["op"] == op).collect();
                println!("{words:?}, {late}: {waited:?}, {}, said {said}", sent.len());
                assert_eq!(sent.len(), tries, "{words:?}, {late}");
                assert_eq!(said, late > 10, "{words:?}, {late}");
                let id = &sent[0]["op_id"];
                assert!(sent.iter().all(|ask| ask["op_id"] == *id), "{words:?}");
                assert_eq!(waited.as_secs(), late.min(115), "{words:?}, {late}");
                match ended {
                    Ok(()) => assert!(late < 115, "{words:?}, {late}"),
                    Err(failure) => {
                        assert_eq!((failure.exit, late), (5, 1_000), "{words:?}");
                        assert_eq!(failure.error.details["op_id"], *id, "{words:?}");
                    }
                }
            }
        }
    }

    fn alpha() -> Value {
        json!({"projects":[{"id":"project","key":"alpha"}]})
    }

    /// Event: trial 5 (ADE-1244). `ade merge check` took longer than the command waits for an
    /// answer, the lead read that the core's answer was lost and went to look for what had
    /// changed. A check merges nothing, and its late answer says so (tasks.md 9.1). It is asked
    /// once, and the 30 s and the exit code stay.
    #[tokio::test(start_paused = true)]
    async fn a_merge_check_whose_answer_comes_late_says_that_nothing_was_merged() {
        let words = ["merge", "check", "SHOP-1", "--project", "alpha"];
        for late in [25, 40] {
            let (ended, waited, asked, _) =
                outside_held(&words, true, move |request| {
                    match request["op"].as_str()? {
                        "project.list" => Some((0, alpha())),
                        "task.get" => Some((0, json!({"task":{"id":"task","key":"SHOP-1"}}))),
                        "merge.check" => Some((
                            late,
                            json!({"check":{"ready":true,"items":[],"members":[]}}),
                        )),
                        _ => None,
                    }
                })
                .await;
            let sent = asked.iter().filter(|ask| ask["op"] == "merge.check");
            assert_eq!(sent.count(), 1, "{late}: a check is asked once");
            assert_eq!(waited.as_secs(), late.min(30), "{late}");
            let failure = match ended {
                Ok(()) => {
                    assert_eq!(late, 25, "an answer after the 30 s is no answer");
                    continue;
                }
                Err(failure) => failure,
            };
            assert_eq!(
                (failure.exit, failure.error.code.as_str(), late),
                (5, "unknown", 40)
            );
            assert_eq!(
                failure.error.message,
                "The check took too long and its answer did not arrive. Nothing was merged.",
                "the late answer of a check"
            );
            assert_eq!(failure.hint, "Run the same command again.");
        }
    }

    /// Only the late answer has that text. A connection that breaks before the 30 s is a lost
    /// answer, as for every other command (tasks.md 9.1).
    #[tokio::test(start_paused = true)]
    async fn a_merge_check_whose_connection_breaks_keeps_the_lost_answer() {
        let root = tempfile::tempdir().unwrap();
        let (platform, mut listener, _guard) = endpoint_gone_for(root.path(), 0..0);
        let server = tokio::spawn(async move {
            let mut wire = Local::new(listener.accept().await.unwrap().stream);
            receive(&mut wire, HELLO_BYTES).await.unwrap();
            let welcome = json!({
                "t":"welcome","protocol":1,
                "core":{"version":"1","instance_id":Uuid::now_v7(),
                    "boot":"fixture","state":"ready","started_at":"2026-01-01T00:00:00Z"},
                "features":["control"],"limits":crate::ipc::default_limits(),
                "principal":{"kind":"cli","via":"cli-approval"},"grants":[]
            });
            wire.send(&welcome.to_string()).await.unwrap();
            loop {
                let request = receive(&mut wire, HELLO_BYTES).await.unwrap();
                let result = match request["op"].as_str().unwrap() {
                    "project.list" => alpha(),
                    "task.get" => json!({"task":{"id":"task","key":"SHOP-1"}}),
                    "merge.check" => {
                        tokio::time::sleep(Duration::from_secs(5)).await;
                        // The connection ends here, with the check unanswered.
                        return;
                    }
                    other => panic!("an unexpected request: {other}"),
                };
                let reply = json!({"t":"res","id":request["id"],"ev":0,"ok":true,"result":result});
                wire.send(&reply.to_string()).await.unwrap();
            }
        });
        let auth = Auth {
            scheme: AuthScheme::CliApproval,
            proof: None,
        };
        let words = ["merge", "check", "SHOP-1", "--project", "alpha"];
        let args = crate::cli::Args::parse(words.iter().map(Into::into).collect(), false)
            .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        let started = Instant::now();
        let mut client = Client::open(&platform, auth)
            .await
            .unwrap_or_else(|failure| panic!("{}", failure.error.message));
        let failure = crate::cli::commands::execute(&mut client, args)
            .await
            .expect_err("the check has no answer");
        server.await.unwrap();
        assert_eq!(started.elapsed().as_secs(), 5);
        assert_eq!((failure.exit, failure.error.code.as_str()), (5, "unknown"));
        assert_eq!(failure.error.message, "The core's answer was lost");
        assert_eq!(
            failure.hint,
            "Check the current state in ADE before repeating."
        );
    }

    /// A core that starts or relaunches `dev` at once with `launch`, and answers the command's
    /// wait for that launch as `wait` says: after how many seconds, the condition that was met and
    /// the launch that the tab shows then.
    fn launching(
        op: &'static str,
        launch: Value,
        wait: (u64, Option<&'static str>, Value),
    ) -> impl Fn(&Value) -> Option<(u64, Value)> + Send + Sync + 'static {
        move |request| match request["op"].as_str()? {
            "project.list" => Some((0, alpha())),
            "role.list" => Some((
                0,
                json!({"roles":[{"id":"role","key":"dev","terminal_id":"tab"}]}),
            )),
            "terminal.list" => Some((0, json!({"terminals":[{"id":"tab","generation":1}]}))),
            named if named == op => Some((
                0,
                json!({"role":{"key":"dev","control":{"launch":launch}},
                    "terminal":{"id":"tab","generation":2,"agent":{}}}),
            )),
            "terminal.wait" => {
                let (after, met, shown) = &wait;
                let met: Vec<_> = met
                    .iter()
                    .map(|condition| {
                        json!({"terminal_id":"tab","generation":2,"condition":condition,
                            "at":"2026-01-01T00:00:00Z"})
                    })
                    .collect();
                Some((
                    *after,
                    json!({"met":met,"tabs":[{"terminal_id":"tab","generation":2,"launch":shown}]}),
                ))
            }
            "terminal.read" => Some((
                0,
                json!({"terminal":{"id":"tab","generation":2},"lines":["Codex"]}),
            )),
            _ => None,
        }
    }

    /// Event: trial 5 (ADE-1244). A Codex launch has `no_source` from its first moment, so the
    /// command said "Started, brief not confirmed" in the same second, and the worker took the
    /// brief seconds later. With a brief the command waits for it, for the 30 s of every launch,
    /// and ends the moment the brief is confirmed (control.md 6.4).
    #[tokio::test(start_paused = true)]
    async fn a_codex_start_with_a_brief_waits_thirty_seconds_for_the_brief() {
        let brief = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(brief.path(), "Go on.").unwrap();
        let brief = brief.path().to_str().unwrap();
        let start = [
            "role",
            "start",
            "dev",
            "--project",
            "alpha",
            "--main",
            "--client",
            "codex",
            "--brief",
            brief,
        ];
        let relaunch = ["role", "relaunch", "dev", "--project", "alpha", "--resume"];
        let with_brief = [&relaunch[..], &["--brief", brief]].concat();
        let unconfirmed = json!({"state":"unverified","reason":"no_source"});
        let tab = json!({"terminal_id":"tab","generation":2});
        fn waits(asked: &[Value]) -> Vec<Value> {
            let waits = asked.iter().filter(|ask| ask["op"] == "terminal.wait");
            waits.map(|ask| ask["args"].clone()).collect()
        }
        let scenes = [
            (
                7,
                Some("brief_running"),
                json!({"state":"brief_running","evidence":"turn_start"}),
                0,
            ),
            (30, None, unconfirmed.clone(), 5),
            (3, Some("ended"), json!({"state":"exited"}), 1),
        ];
        for (words, op) in [
            (&start[..], "agent.start"),
            (&with_brief[..], "agent.relaunch"),
        ] {
            for (after, met, shown, exit) in &scenes {
                let core = launching(op, unconfirmed.clone(), (*after, *met, shown.clone()));
                let (ended, waited, asked, _) = outside_exit(words, true, core).await;
                assert_eq!(
                    waits(&asked),
                    [json!({"watch":[tab],"until":["brief_running","ended"],"wait_ms":30_000})],
                    "{words:?}, {after}: the command waits for the brief"
                );
                assert_eq!(waited.as_secs(), *after, "{words:?}");
                assert_eq!(exit_code(&ended), exits(*exit), "{words:?}, {after}");
                let screens = asked.iter().filter(|ask| ask["op"] == "terminal.read");
                assert_eq!(
                    screens.count(),
                    usize::from(*exit != 0),
                    "{words:?}, {after}"
                );
            }
        }

        // Another client still waits for its report, and nobody waits without a brief.
        let claude = start.map(|word| if word == "codex" { "claude_code" } else { word });
        let settled = (4, Some("launch_settled"), json!({"state":"brief_running"}));
        let core = launching("agent.start", json!({"state":"spawned"}), settled.clone());
        let (ended, waited, asked, _) = outside_exit(&claude, true, core).await;
        assert_eq!(
            waits(&asked),
            [json!({"watch":[tab],"until":["launch_settled","ended"],"wait_ms":30_000})]
        );
        assert_eq!((waited.as_secs(), exit_code(&ended)), (4, exits(0)));
        let core = launching("agent.relaunch", unconfirmed, settled);
        let (ended, waited, asked, _) = outside_exit(&relaunch, true, core).await;
        assert_eq!(waits(&asked), [] as [Value; 0], "no brief, no wait");
        assert_eq!((waited.as_secs(), exit_code(&ended)), (0, exits(0)));
    }

    const THIRTY_SECONDS: Range<Duration> = Duration::from_secs(30)..Duration::from_millis(30_100);

    /// Event: a script writes right after adehq was started, and the start takes longer than a
    /// write waits, as with a long migration.
    #[tokio::test(start_paused = true)]
    async fn a_write_that_names_a_project_ends_as_the_same_write_without_one() {
        let policy = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(policy.path(), "{}").unwrap();
        let policy = policy.path().to_str().unwrap();
        let op_id = Uuid::now_v7().to_string();
        let write = [
            "pick", "policy", "replace", policy, "digest", "1", "--op-id", &op_id,
        ];
        let named = [&write[..], &["--project", "alpha"]].concat();
        let mut ends = Vec::new();
        for (words, op) in [
            (&write[..], "pick.policy.replace"),
            (&named[..], "project.list"),
        ] {
            let (ended, waited, asked) = outside(words, |_| None).await;
            let failure = ended.err().unwrap();
            assert_eq!(failure.error.code, "unknown", "{op}");
            assert_eq!(failure.error.details["op_id"], op_id);
            assert!(THIRTY_SECONDS.contains(&waited), "{op}: {waited:?}");
            assert_eq!(operations(&asked), [op]);
            ends.push((failure.exit, json!(failure.error), failure.hint));
        }
        assert_eq!(ends[0], ends[1]);
    }

    /// Event: the same, and the write names a folder that the command looks up first.
    #[tokio::test(start_paused = true)]
    async fn a_write_and_all_that_it_reads_first_wait_thirty_seconds_together() {
        let words = ["worktree", "remove", "first", "--project", "alpha"];
        let (ended, waited, asked) = outside(&words, |op| match op {
            "project.list" => Some((10, json!({"projects":[{"id":"project","key":"alpha"}]}))),
            "worktree.list" => Some((
                20,
                json!({"worktrees":[{"id":"folder","task":"first","location":"sibling"}]}),
            )),
            _ => None,
        })
        .await;
        let failure = ended.err().unwrap();
        assert_eq!(failure.error.code, "unknown");
        assert_eq!(failure.exit, 5);
        assert!(THIRTY_SECONDS.contains(&waited), "{waited:?}");
        assert_eq!(
            operations(&asked),
            ["project.list", "worktree.list", "worktree.remove"]
        );
        for ask in asked.iter().filter(|ask| ask["op"] == "worktree.remove") {
            assert_eq!(ask["op_id"], failure.error.details["op_id"]);
        }
    }

    /// Event: the same with a write that has no operation id, so nobody could look up whether a
    /// second one ran too.
    #[tokio::test(start_paused = true)]
    async fn a_write_without_an_operation_id_waits_to_be_sent_and_goes_once() {
        let words = ["role", "keep", "dev", "--project", "alpha"];
        let (ended, waited, asked) = outside(&words, |op| match op {
            "project.list" => Some((10, json!({"projects":[{"id":"project","key":"alpha"}]}))),
            "role.list" => Some((20, json!({"roles":[{"id":"role","key":"dev"}]}))),
            _ => None,
        })
        .await;
        let failure = ended.err().unwrap();
        assert_eq!(failure.error.code, "not_ready");
        assert_eq!(failure.exit, 1);
        assert_eq!(waited.as_secs(), 20);
        let sent = asked.iter().filter(|ask| ask["op"] == "role.keep").count();
        assert_eq!(sent, 1);
    }

    #[tokio::test]
    async fn lost_write_reply_and_revoked_bye_replay_the_identical_request() {
        let root = tempfile::tempdir().unwrap();
        let (platform, _) =
            ade_platform::fake::platform(ade_platform::fake::FakeConfig::new(root.path())).unwrap();
        let guard = platform.lifetime.acquire_instance().unwrap();
        let mut listener = platform.ipc.bind(&guard).unwrap();
        let op_id = Uuid::now_v7();
        let terminal = Uuid::now_v7();
        let reply = json!({"terminal_id":terminal, "generation":1});
        let expected = reply.clone();
        let server = tokio::spawn(async move {
            let mut first_request = None;
            for attempt in 0..3 {
                let mut wire = Local::new(listener.accept().await.unwrap().stream);
                let greeting = receive(&mut wire, HELLO_BYTES).await.unwrap();
                assert_eq!(greeting["auth"]["scheme"], "cli-approval");
                let welcome = Welcome {
                    t: WelcomeTag::Welcome,
                    protocol: 1,
                    core: CoreInfo {
                        version: "1".into(),
                        instance_id: Uuid::now_v7().to_string(),
                        installation_id: None,
                        build: None,
                        boot: "fixture".into(),
                        state: CoreState::Ready,
                        started_at: "2026-01-01T00:00:00Z".into(),
                    },
                    features: vec!["control".into()],
                    limits: crate::ipc::default_limits(),
                    principal: Principal {
                        kind: PrincipalKind::Cli,
                        via: AuthScheme::CliApproval,
                        role_id: None,
                        project_id: None,
                        generation: None,
                        device_id: None,
                        set: None,
                        session: None,
                    },
                    grants: Vec::new(),
                    session: None,
                };
                wire.send(&serde_json::to_string(&welcome).unwrap())
                    .await
                    .unwrap();
                let Receive::Text(request) = wire.receive(HELLO_BYTES).await else {
                    panic!("missing write");
                };
                if let Some(first) = &first_request {
                    assert_eq!(&request, first);
                } else {
                    let frame: Value = serde_json::from_str(&request).unwrap();
                    assert_eq!(frame["op_id"], json!(op_id));
                    first_request = Some(request);
                }
                match attempt {
                    0 => {
                        let bye = json!({"t":"bye","code":"session_expired","message":"expired","reconnect_after_ms":null});
                        wire.send(&bye.to_string()).await.unwrap();
                    }
                    1 => {} // Another reply is lost before a clean EOF.
                    _ => {
                        wire.send(
                            &json!({"t":"res","id":1,"ok":true,"ev":0,"result":reply}).to_string(),
                        )
                        .await
                        .unwrap();
                    }
                }
            }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            let auth = Auth {
                scheme: crate::wire::common::AuthScheme::CliApproval,
                proof: None,
            };
            let mut client = Client::connect(&platform, auth)
                .await
                .unwrap_or_else(|failure| panic!("{}", failure.error.message));
            let result = client
                .request(
                    "agent.start",
                    json!({"role":{"key":"worker"}}),
                    Some(op_id),
                    None,
                    None,
                )
                .await
                .unwrap_or_else(|failure| panic!("{}", failure.error.message));
            assert_eq!(result, expected);
            server.await.unwrap();
        })
        .await
        .unwrap();
    }
}
