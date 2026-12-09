use iroh::{
    Endpoint, EndpointAddr, EndpointId, RelayUrl, SecretKey,
    endpoint::{Connection, RecvStream, RelayMode, SendStream, presets::Minimal},
};
use tokio::sync::Mutex;
use wasm_bindgen::{JsError, prelude::wasm_bindgen};
use wasm_bindgen_futures::spawn_local;

const ALPN: &[u8] = b"adehq/core/1";

#[wasm_bindgen]
pub struct PhoneEndpoint {
    endpoint: Endpoint,
    relay: RelayUrl,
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
        Ok(Self { endpoint, relay })
    }

    pub async fn connect(&self, endpoint_id: &str) -> Result<PhoneStream, JsError> {
        let remote: EndpointId = endpoint_id
            .parse()
            .map_err(|_| JsError::new("Invalid core endpoint id"))?;
        let connection = self
            .endpoint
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
        Ok(PhoneStream {
            connection,
            send: Mutex::new(send),
            receive: Mutex::new(receive),
        })
    }

    pub fn close(&self) {
        let endpoint = self.endpoint.clone();
        spawn_local(async move { endpoint.close().await });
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
