use std::cell::{Cell, RefCell};

use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayUrl, SecretKey, Watcher as _,
    endpoint::{Connection, RecvStream, RelayMode, SendStream, presets::Minimal},
};
use tokio::sync::{Mutex, Notify};
use wasm_bindgen::{JsError, prelude::wasm_bindgen};
use wasm_bindgen_futures::spawn_local;

const ALPN: &[u8] = b"adehq/core/1";

#[wasm_bindgen]
pub struct PhoneEndpoint {
    /// None once the page has closed it.
    endpoint: RefCell<Option<Endpoint>>,
    relay: RelayUrl,
    /// Ends the dial under way.
    stop: Notify,
    /// A connection to the core was up, so the core has to hear of its end.
    connected: Cell<bool>,
}

#[wasm_bindgen]
impl PhoneEndpoint {
    pub async fn bind(relay_url: &str, key: &[u8]) -> Result<PhoneEndpoint, JsError> {
        let relay: RelayUrl = relay_url
            .parse()
            .map_err(|_| JsError::new("Invalid relay URL"))?;
        let loopback = matches!(relay.host_str(), Some("127.0.0.1" | "[::1]" | "localhost"));
        if (relay.scheme() != "https" && !(relay.scheme() == "http" && loopback))
            || relay.host_str().is_none_or(|host| host.ends_with('.'))
            || relay.path() != "/"
            || !relay.username().is_empty()
            || relay.password().is_some()
            || relay.query().is_some()
            || relay.fragment().is_some()
        {
            return Err(JsError::new("Invalid relay URL"));
        }
        let key: &[u8; 32] = key
            .try_into()
            .map_err(|_| JsError::new("Invalid phone key"))?;
        let endpoint = Endpoint::builder(Minimal)
            .secret_key(SecretKey::from(key))
            .relay_mode(RelayMode::Custom(relay.clone().into()))
            .bind()
            .await
            .map_err(|_| JsError::new("Could not start phone endpoint"))?;
        Ok(Self {
            endpoint: RefCell::new(Some(endpoint)),
            relay,
            stop: Notify::new(),
            connected: Cell::new(false),
        })
    }

    pub async fn connect(&self, endpoint_id: &str) -> Result<PhoneStream, JsError> {
        let remote: EndpointId = endpoint_id
            .parse()
            .map_err(|_| JsError::new("Invalid core endpoint id"))?;
        let endpoint = self
            .endpoint
            .borrow()
            .clone()
            .ok_or_else(|| JsError::new("Phone endpoint is closed"))?;
        let dial = async {
            let connection = endpoint
                .connect(
                    EndpointAddr::new(remote).with_relay_url(self.relay.clone()),
                    ALPN,
                )
                .await
                .map_err(|_| JsError::new("Could not connect to ADE"))?;
            let (send, receive) = connection
                .open_bi()
                .await
                .map_err(|_| JsError::new("Could not open ADE stream"))?;
            Ok::<_, JsError>((connection, send, receive))
        };
        let (connection, send, receive) = tokio::select! {
            biased;
            () = self.stop.notified() => return Err(JsError::new("Phone endpoint is closed")),
            dialled = dial => dialled?,
        };
        self.connected.set(true);
        Ok(PhoneStream {
            connection,
            send: Mutex::new(send),
            receive: Mutex::new(receive),
        })
    }

    /// Resolves once iroh has lost its connection to the relay, which it then dials again by
    /// itself, or once the endpoint is gone.
    pub async fn relay_lost(&self) {
        let status = self
            .endpoint
            .borrow()
            .as_ref()
            .map(Endpoint::home_relay_status);
        let Some(mut status) = status else { return };
        // The list is empty until iroh has chosen the relay, which says nothing of a loss.
        while status.get().iter().all(|relay| relay.is_connected()) {
            if status.updated().await.is_err() {
                return;
            }
        }
    }

    /// A connection that was up is closed in good order. A dial is dropped at once: iroh's own
    /// close waits up to 3 s for the unfinished handshake and goes on dialling the relay
    /// meanwhile, and the relay delivers only to the newest socket of a key. The dropped dial
    /// would silence the phone's other connection (ADE-676).
    pub fn close(&self) {
        let Some(endpoint) = self.endpoint.take() else {
            return;
        };
        if self.connected.get() {
            spawn_local(async move { endpoint.close().await });
        } else {
            // The dial holds the other handle; without both iroh stops all its tasks.
            self.stop.notify_one();
        }
    }

    /// Drops a connection that another one has replaced after a return, without a farewell:
    /// its way is dead or its relay socket is gone. iroh's own close would wait for an answer,
    /// and meanwhile it may dial the relay again with the same key, which would silence the
    /// connection that took over (ADE-747). The core ends the session a replaced one leaves.
    pub fn abandon(&self) {
        self.endpoint.take();
        self.stop.notify_one();
    }
}

#[wasm_bindgen]
pub struct PhoneStream {
    connection: Connection,
    send: Mutex<SendStream>,
    receive: Mutex<RecvStream>,
}

#[wasm_bindgen]
impl PhoneStream {
    pub async fn send_frame(&self, body: &[u8], max_bytes: u32) -> Result<(), JsError> {
        let length = u32::try_from(body.len())
            .ok()
            .filter(|&length| length != 0 && length <= max_bytes)
            .ok_or_else(|| JsError::new("Invalid ADE frame length"))?;
        let mut send = self.send.lock().await;
        send.write_all(&length.to_be_bytes())
            .await
            .map_err(|_| JsError::new("Could not send ADE frame"))?;
        send.write_all(body)
            .await
            .map_err(|_| JsError::new("Could not send ADE frame"))
    }

    pub async fn receive_frame(&self, max_bytes: u32) -> Result<Vec<u8>, JsError> {
        let mut receive = self.receive.lock().await;
        let mut header = [0; 4];
        receive
            .read_exact(&mut header)
            .await
            .map_err(|_| JsError::new("ADE stream closed while reading a frame header"))?;
        let length = u32::from_be_bytes(header);
        if length == 0 || length > max_bytes {
            return Err(JsError::new("Invalid ADE frame length"));
        }
        let mut body = vec![0; length as usize];
        receive
            .read_exact(&mut body)
            .await
            .map_err(|_| JsError::new("ADE stream closed while reading a frame"))?;
        Ok(body)
    }

    pub fn close(&self) {
        self.connection.close(0u32.into(), b"phone closed");
    }
}
