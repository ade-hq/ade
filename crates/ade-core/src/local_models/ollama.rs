use std::{collections::HashMap, path::PathBuf, time::Duration};

use reqwest::{Client, Method, RequestBuilder, Response};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;
use tokio::time::timeout;

use super::InstalledModel;

const PROBE_BOUND: Duration = Duration::from_secs(3);
const JSON_MAX: usize = 1024 * 1024;
const LINE_MAX: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Fault {
    Unavailable,
    Runtime,
    Deadline,
    InvalidResponse,
    CloudModel,
    ReplyLimit,
    DiskShortage { required: u64, available: u64 },
}

#[derive(Clone)]
pub(super) struct Ollama {
    endpoint: String,
    http: Client,
}

#[derive(Deserialize)]
struct Version {
    version: String,
}

#[derive(Deserialize)]
struct Tags {
    models: Vec<Tag>,
}

#[derive(Deserialize)]
struct Tag {
    name: String,
    digest: String,
    size: u64,
    remote_host: Option<String>,
    remote_model: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct ModelInfo {
    #[serde(default)]
    modelfile: String,
    remote_host: Option<String>,
    remote_model: Option<String>,
}

impl ModelInfo {
    pub(super) fn weight_path(&self) -> Option<PathBuf> {
        self.modelfile.lines().find_map(|line| {
            let path = PathBuf::from(line.strip_prefix("FROM ")?.trim_matches('"'));
            (path.is_absolute()
                && path.file_name()?.to_str()?.starts_with("sha256-")
                && path.parent()?.ends_with("blobs"))
            .then_some(path)
        })
    }

    fn is_remote(&self) -> bool {
        remote(&self.remote_host, &self.remote_model)
    }
}

fn remote(host: &Option<String>, model: &Option<String>) -> bool {
    [host, model]
        .into_iter()
        .flatten()
        .any(|field| !field.is_empty())
}

#[derive(Default, Deserialize)]
struct StreamLine {
    status: Option<String>,
    error: Option<serde::de::IgnoredAny>,
    digest: Option<String>,
    completed: Option<u64>,
    total: Option<u64>,
    response: Option<String>,
    done: Option<bool>,
}

impl Ollama {
    pub(super) fn new(endpoint: String) -> Self {
        #[allow(
            deprecated,
            reason = "reqwest initializes TLS even for loopback HTTP and ADE ships the ring provider"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .http1_only()
            .connect_timeout(PROBE_BOUND)
            .read_timeout(Duration::from_secs(90))
            .build()
            .expect("build the Ollama HTTP client");
        Self { endpoint, http }
    }

    pub(super) fn port(&self) -> &str {
        self.endpoint.rsplit(':').next().unwrap_or_default()
    }

    fn request(&self, method: Method, path: &str) -> RequestBuilder {
        self.http
            .request(method, format!("{}{path}", self.endpoint))
    }

    pub(super) async fn probe(&self) -> Result<(String, Vec<InstalledModel>), Fault> {
        timeout(PROBE_BOUND, async {
            let version: Version = read_json(self.request(Method::GET, "/api/version")).await?;
            if version.version.trim().is_empty() || version.version.len() > 64 {
                return Err(Fault::InvalidResponse);
            }
            let models = self.tags().await?;
            Ok((version.version, models))
        })
        .await
        .map_err(|_| Fault::Deadline)?
    }

    pub(super) async fn tags(&self) -> Result<Vec<InstalledModel>, Fault> {
        let tags: Tags =
            read_json(self.request(Method::GET, "/api/tags").timeout(PROBE_BOUND)).await?;
        Ok(tags
            .models
            .into_iter()
            .filter(|tag| !remote(&tag.remote_host, &tag.remote_model))
            .filter(|tag| !tag.name.is_empty() && tag.name.len() <= 256 && tag.digest.len() <= 128)
            .map(|tag| InstalledModel {
                tag: tag.name,
                digest: tag.digest,
                bytes: tag.size,
            })
            .collect())
    }

    pub(super) async fn show(&self, tag: &str) -> Result<ModelInfo, Fault> {
        read_json(
            self.request(Method::POST, "/api/show")
                .timeout(PROBE_BOUND)
                .json(&json!({"model":tag})),
        )
        .await
    }

    pub(super) async fn pull(
        &self,
        tag: &str,
        required: u64,
        available: u64,
        mut progress: impl FnMut(u64, u64),
    ) -> Result<(), Fault> {
        if available < required {
            return Err(Fault::DiskShortage {
                required,
                available,
            });
        }
        let request = self
            .request(Method::POST, "/api/pull")
            .timeout(Duration::from_secs(2 * 60 * 60))
            .json(&json!({"model":tag,"stream":true}));
        let mut layers = HashMap::new();
        stream(request, LINE_MAX, |line| {
            if let (Some(digest), Some(completed), Some(total)) =
                (line.digest, line.completed, line.total)
            {
                layers.insert(digest, (completed.min(total), total));
                let (completed, total) = layers.values().fold(
                    (0u64, 0u64),
                    |(complete_sum, total_sum), &(complete, total)| {
                        (
                            complete_sum.saturating_add(complete),
                            total_sum.saturating_add(total),
                        )
                    },
                );
                progress(completed, total);
            }
            Ok(line.status.as_deref() == Some("success"))
        })
        .await
    }

    pub(super) async fn generate(
        &self,
        tag: &str,
        prompt: &str,
        mut reply: impl FnMut(&str) -> Result<(), Fault>,
    ) -> Result<(), Fault> {
        let model = self.show(tag).await?;
        if model.is_remote() || model.weight_path().is_none() {
            return Err(Fault::CloudModel);
        }
        stream(
            self.request(Method::POST, "/api/generate")
                .timeout(Duration::from_secs(5 * 60))
                .json(&json!({
                    "model":tag, "prompt":prompt, "stream":true,
                    "think":false, "options":{"num_predict":1024}
                })),
            JSON_MAX,
            |line| {
                if let Some(text) = line.response {
                    reply(&text)?;
                }
                Ok(line.done == Some(true))
            },
        )
        .await
    }

    pub(super) async fn delete(&self, tag: &str) -> Result<(), Fault> {
        send(
            self.request(Method::DELETE, "/api/delete")
                .timeout(PROBE_BOUND)
                .json(&json!({"model":tag})),
        )
        .await?;
        Ok(())
    }
}

async fn send(request: RequestBuilder) -> Result<Response, Fault> {
    let response = request.send().await.map_err(http_fault)?;
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(Fault::Runtime)
    }
}

fn http_fault(error: reqwest::Error) -> Fault {
    if error.is_connect() {
        Fault::Unavailable
    } else if error.is_timeout() {
        Fault::Deadline
    } else {
        Fault::InvalidResponse
    }
}

async fn read_json<T: DeserializeOwned>(request: RequestBuilder) -> Result<T, Fault> {
    let mut response = send(request).await?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(http_fault)? {
        if bytes.len() + chunk.len() > JSON_MAX {
            return Err(Fault::InvalidResponse);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| Fault::InvalidResponse)
}

async fn stream(
    request: RequestBuilder,
    max_line_bytes: usize,
    mut on_line: impl FnMut(StreamLine) -> Result<bool, Fault>,
) -> Result<(), Fault> {
    let mut response = send(request).await?;
    let mut line = Vec::new();
    let mut parse = |bytes: &[u8]| {
        if bytes.iter().all(u8::is_ascii_whitespace) {
            return Ok(false);
        }
        let update: StreamLine =
            serde_json::from_slice(bytes).map_err(|_| Fault::InvalidResponse)?;
        if bytes.len() > LINE_MAX && update.done != Some(true) {
            return Err(Fault::InvalidResponse);
        }
        if update.error.is_some() {
            return Err(Fault::Runtime);
        }
        on_line(update)
    };
    while let Some(chunk) = response.chunk().await.map_err(http_fault)? {
        for part in chunk.split_inclusive(|&byte| byte == b'\n') {
            if line.len() + part.len() > max_line_bytes {
                return Err(Fault::InvalidResponse);
            }
            line.extend_from_slice(part);
            if part.ends_with(b"\n") {
                if parse(&line)? {
                    return Ok(());
                }
                line.clear();
            }
        }
    }
    if parse(&line)? {
        Ok(())
    } else {
        Err(Fault::InvalidResponse)
    }
}

#[cfg(test)]
pub(super) mod tests;
