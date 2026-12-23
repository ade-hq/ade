//! A desktop's notification service on a session bus, for tests: it keeps what it is shown, and
//! presses and closes a notice on demand.

#[derive(Clone, Debug, serde::Serialize)]
pub struct ShownNotice {
    pub id: u32,
    pub title: String,
    pub body: String,
    pub actions: Vec<String>,
}

#[cfg(target_os = "linux")]
pub use linux::NoticeDesktop;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, PoisonError};

    use zbus::connection::Builder;
    use zbus::{Connection, OwnedVariant, Result};

    use super::ShownNotice;

    const NAME: &str = "org.freedesktop.Notifications";
    const PATH: &str = "/org/freedesktop/Notifications";

    type Shown = Arc<Mutex<Vec<ShownNotice>>>;

    struct Service {
        capabilities: Vec<String>,
        shown: Shown,
    }

    #[zbus::interface(name = "org.freedesktop.Notifications")]
    impl Service {
        fn get_capabilities(&self) -> Vec<String> {
            self.capabilities.clone()
        }

        #[allow(
            clippy::too_many_arguments,
            reason = "the notification specification's own signature"
        )]
        fn notify(
            &self,
            _app: String,
            _replaces: u32,
            _icon: String,
            title: String,
            body: String,
            actions: Vec<String>,
            _hints: HashMap<String, OwnedVariant>,
            _expires: i32,
        ) -> u32 {
            let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
            let id = shown.last().map_or(1, |notice| notice.id + 1);
            shown.push(ShownNotice {
                id,
                title,
                body,
                actions,
            });
            id
        }
    }

    pub struct NoticeDesktop {
        bus: Connection,
        shown: Shown,
    }

    impl NoticeDesktop {
        /// On the session bus, or on the one at `address`.
        pub async fn start(address: Option<&str>, capabilities: &[&str]) -> Result<Self> {
            let shown = Shown::default();
            let service = Service {
                capabilities: capabilities.iter().map(ToString::to_string).collect(),
                shown: shown.clone(),
            };
            let bus = match address {
                Some(address) => Builder::address(address),
                None => Builder::session(),
            }
            .serve_at(PATH, service)
            .name(NAME)
            .build()
            .await?;
            Ok(Self { bus, shown })
        }

        pub fn shown(&self) -> Vec<ShownNotice> {
            self.shown
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        /// A press on the notice, reported as Plasma does: the token first, where there is one.
        pub async fn press(&self, id: u32, token: Option<&str>) -> Result<()> {
            if let Some(token) = token {
                self.emit("ActivationToken", &(id, token)).await?;
            }
            self.emit("ActionInvoked", &(id, "default")).await
        }

        pub async fn close(&self, id: u32) -> Result<()> {
            self.emit("NotificationClosed", &(id, 2_u32)).await
        }

        /// Leaves the bus, so that another service can take the name.
        pub async fn stop(self) -> Result<()> {
            self.bus.release_name(NAME).await.map(drop)
        }

        async fn emit<B>(&self, signal: &str, body: &B) -> Result<()>
        where
            B: serde::Serialize + zbus::DynamicType,
        {
            self.bus
                .emit_signal(None::<&str>, PATH, NAME, signal, body)
                .await
        }
    }
}

/// Only Linux desktops have this service.
#[cfg(not(target_os = "linux"))]
pub struct NoticeDesktop;

#[cfg(not(target_os = "linux"))]
impl NoticeDesktop {
    pub async fn start(
        _address: Option<&str>,
        _capabilities: &[&str],
    ) -> Result<Self, crate::PlatformError> {
        Err(crate::PlatformError::unsupported("desktop notices"))
    }

    pub fn shown(&self) -> Vec<ShownNotice> {
        Vec::new()
    }

    pub async fn press(&self, _id: u32, _token: Option<&str>) -> Result<(), crate::PlatformError> {
        Err(crate::PlatformError::unsupported("desktop notices"))
    }
}
