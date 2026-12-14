//! Plasma 6 window placement through KWin's session-bus scripting interface.

use std::{
    fs::OpenOptions,
    io::Write,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use tokio::{sync::Notify, time::timeout};
use zbus::{Connection, Proxy};

const SERVICE: &str = "org.kde.KWin";
const SCRIPTING: &str = "org.kde.kwin.Scripting";
const RECEIPT: &str = "/ai/adehq/QwenPlacement";
static NEXT_SCRIPT: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct PlacementReceipt(Notify);

#[zbus::interface(name = "ai.adehq.QwenPlacement")]
impl PlacementReceipt {
    fn confirmed(&self) {
        self.0.notify_one();
    }
}

/// Parks on the ADE Qwen desktop or brings the window to the current desktop.
/// KWin identifies the window by ADE's PID and its exact, unambiguous caption.
pub async fn place_qwen_window(directory: &Path, title: &str, park: bool) -> bool {
    let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|desktops| {
        desktops
            .split(':')
            .any(|name| name.eq_ignore_ascii_case("KDE"))
    });
    if !kde {
        return false;
    }
    let pid = std::process::id();
    let sequence = NEXT_SCRIPT.fetch_add(1, Ordering::Relaxed);
    let name = format!("ade-qwen-{pid}-{sequence}");
    let path = directory.join(format!("{name}.js"));
    let Some(file_path) = path.to_str() else {
        return false;
    };
    let Ok(mut file) = OpenOptions::new().write(true).create_new(true).open(&path) else {
        return false;
    };
    let run = async {
        let bus = Connection::session().await.ok()?;
        let server = bus.object_server();
        server.at(RECEIPT, PlacementReceipt::default()).await.ok()?;
        let receipt = server
            .interface::<_, PlacementReceipt>(RECEIPT)
            .await
            .ok()?;
        let code = script(title, pid, park, bus.unique_name()?.as_str());
        file.write_all(code.as_bytes()).ok()?;
        drop(file);
        let proxy = Proxy::new(&bus, SERVICE, "/Scripting", SCRIPTING)
            .await
            .ok()?;
        let scripted = async {
            let id: i32 = proxy.call("loadScript", &(file_path, &name)).await.ok()?;
            if id < 0 {
                return None;
            }
            let script_path = format!("/Scripting/Script{id}");
            let selected = Proxy::new(&bus, SERVICE, script_path.as_str(), "org.kde.kwin.Script")
                .await
                .ok()?;
            selected.call::<_, _, ()>("run", &()).await.ok()?;
            // KWin replies to run even when the script had no matching window.
            // A separate receipt confirms the compositor accepted the assignment.
            timeout(Duration::from_millis(350), receipt.get().await.0.notified())
                .await
                .ok()
        };
        let confirmed = timeout(Duration::from_secs(1), scripted)
            .await
            .ok()
            .flatten();
        let _ = timeout(
            Duration::from_millis(350),
            proxy.call::<_, _, bool>("unloadScript", &(&name,)),
        )
        .await;
        confirmed
    };
    let confirmed = timeout(Duration::from_secs(2), run).await.ok().flatten();
    let _ = std::fs::remove_file(path);
    confirmed.is_some()
}

fn script(title: &str, pid: u32, park: bool, sender: &str) -> String {
    let title = serde_json::to_string(title).expect("encode window caption");
    let sender = serde_json::to_string(sender).expect("encode D-Bus address");
    format!(
        r#"
        (() => {{
            const candidates = workspace.windowList().filter(
                window => !window.deleted && window.pid === {pid} && window.captionNormal === {title}
            );
            if (candidates.length !== 1) return;
            const window = candidates[0];
            const current = workspace.currentDesktop;
            const desktopName = "ADE Qwen";
            let target = current;
            if ({park}) {{
                const findDesktop = () =>
                    workspace.desktops.find(desktop => desktop.name === desktopName);
                target = findDesktop();
                if (!target) {{
                    workspace.createDesktop(workspace.desktops.length, desktopName);
                    target = findDesktop();
                }}
                if (!target || target.id === current.id) return;
            }}
            window.desktops = [target];
            if (window.desktops.length !== 1 || window.desktops[0].id !== target.id) return;
            if (!{park}) {{
                window.minimized = false;
                workspace.activeWindow = window;
            }}
            callDBus({sender}, "{RECEIPT}", "ai.adehq.QwenPlacement", "Confirmed");
        }})();
        "#
    )
}
