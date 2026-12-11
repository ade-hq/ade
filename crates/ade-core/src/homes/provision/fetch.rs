//! The downloads. Every request goes to one of two origins, over https, with no redirect and no
//! proxy; a test build points them at its own loopback server instead.

use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(300);

/// Where the Node archive and the npm tarballs come from.
#[derive(Debug, Clone)]
pub struct Sources {
    /// `https://nodejs.org/dist`: the archive is `<node>/v<version>/<archive>`.
    pub node: String,
    /// `https://registry.npmjs.org`: a tarball is `<registry>/<name>/-/<base>-<version>.tgz`.
    pub registry: String,
    /// Plain http to this host and port only, for a test's own server.
    loopback: Option<(String, u16)>,
}

impl Sources {
    /// The upstream origins. Nothing of ADE's hosts a runtime file.
    pub fn upstream() -> Self {
        Sources {
            node: "https://nodejs.org/dist".to_owned(),
            registry: "https://registry.npmjs.org".to_owned(),
            loopback: None,
        }
    }

    /// Both origins on one local server. Used by tests; production code never builds it.
    #[cfg(any(test, feature = "test-loopback"))]
    pub fn loopback(origin: &str) -> Self {
        let url = reqwest::Url::parse(origin).expect("a loopback origin");
        Sources {
            node: format!("{origin}/dist"),
            registry: format!("{origin}/registry"),
            loopback: Some((
                url.host_str().expect("a host").to_owned(),
                url.port_or_known_default().expect("a port"),
            )),
        }
    }

    fn allows(&self, url: &reqwest::Url) -> bool {
        match &self.loopback {
            Some((host, port)) => {
                url.scheme() == "http"
                    && url.host_str() == Some(host.as_str())
                    && url.port_or_known_default() == Some(*port)
            }
            None => url.scheme() == "https" && url.port_or_known_default() == Some(443),
        }
    }
}

/// Why a download failed. The text never carries the address.
#[derive(Debug, PartialEq, Eq)]
pub struct FetchError(pub String);

fn describe(cause: &reqwest::Error) -> &'static str {
    if cause.is_timeout() {
        "timed out"
    } else if cause.is_connect() {
        "could not connect (no network?)"
    } else if cause.is_redirect() {
        "refused a redirect"
    } else {
        "the request failed"
    }
}

#[derive(Clone)]
pub struct Fetcher {
    http: reqwest::Client,
    sources: Sources,
}

impl Fetcher {
    pub fn new(sources: Sources) -> Result<Self, FetchError> {
        // reqwest's rustls-no-provider feature leaves the provider to the application; the ring
        // provider is already in ADE's cross-platform build.
        #[expect(
            deprecated,
            reason = "use the ring provider already in ADE's cross-platform build"
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .http1_only()
            .no_proxy()
            .timeout(TIMEOUT)
            .build()
            .map_err(|_| FetchError("no web client".to_owned()))?;
        Ok(Fetcher { http, sources })
    }

    pub fn node_url(&self, version: &str, archive: &str) -> String {
        format!("{}/v{version}/{archive}", self.sources.node)
    }

    pub fn registry_url(&self, tarball_path: &str) -> String {
        format!("{}/{tarball_path}", self.sources.registry)
    }

    /// The body of a 200 answer of at most `limit` bytes.
    pub async fn get(&self, url: &str, limit: usize) -> Result<Vec<u8>, FetchError> {
        if !reqwest::Url::parse(url).is_ok_and(|url| self.sources.allows(&url)) {
            return Err(FetchError("an origin that is not allowed".to_owned()));
        }
        let mut response = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|cause| FetchError(describe(&cause).to_owned()))?;
        if response.status() != reqwest::StatusCode::OK {
            return Err(FetchError(format!("HTTP {}", response.status().as_u16())));
        }
        let mut body = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|cause| FetchError(describe(&cause).to_owned()))?
        {
            if body.len() + chunk.len() > limit {
                return Err(FetchError("larger than the limit".to_owned()));
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}
