//! Install the platform package of an exact npm release without running install scripts.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::Duration,
};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use tokio::runtime::Handle;
use url::Url;

use super::{
    Failure, INVENTORY, Store,
    install::{
        self, Artifact, Integrity, Transport, download_failed, download_interrupted,
        download_status, request_failure,
    },
};

const REGISTRY: &str = "https://registry.npmjs.org/";
const METADATA_LIMIT: usize = 1024 * 1024;
const DOWNLOAD_LIMIT: u64 = 256 * 1024 * 1024;
const UNPACKED_LIMIT: u64 = 512 * 1024 * 1024;

pub(crate) struct NpmPackage<'a> {
    pub runtime: &'a str,
    pub version: &'a str,
    pub name: &'a str,
    pub native: &'a str,
    pub executable: &'a Path,
}

impl Store {
    pub(crate) fn cached_npm(&self, pin: &NpmPackage<'_>) -> Result<PathBuf, Failure> {
        let slot = self.directory(pin.runtime)?;
        let inventory = super::read_inventory(&slot)?;
        [inventory.active, inventory.previous]
            .into_iter()
            .flatten()
            .find_map(|package| npm_executable(&slot, &package, pin))
            .ok_or(Failure::PackageMissing)
    }

    pub(crate) fn ensure_npm(
        &self,
        runtime: &Handle,
        pin: &NpmPackage<'_>,
    ) -> Result<PathBuf, Failure> {
        self.ensure_npm_from(
            runtime,
            pin,
            &Url::parse(REGISTRY).expect("npm registry URL"),
        )
    }

    pub(crate) fn ensure_npm_from(
        &self,
        runtime: &Handle,
        pin: &NpmPackage<'_>,
        registry: &Url,
    ) -> Result<PathBuf, Failure> {
        let transport = install::download_transport(registry).ok_or(Failure::InvalidPin)?;
        if !valid_version(pin.version) || !super::relative(pin.executable) {
            return Err(Failure::InvalidPin);
        }
        let slot = self.lock(pin.runtime)?;
        let mut inventory = slot.inventory()?;
        let installed = |package: &super::Package| npm_executable(&slot.path, package, pin);
        if let Some(path) = inventory.active.as_ref().and_then(installed) {
            return Ok(path);
        }
        if let Some(path) = inventory.previous.as_ref().and_then(installed) {
            std::mem::swap(&mut inventory.active, &mut inventory.previous);
            slot.save(INVENTORY, &inventory)?;
            return Ok(path);
        }
        let artifact = runtime.block_on(artifact(pin, registry, transport))?;
        install::install_npm(runtime, &slot, artifact, transport)
    }
}

fn npm_executable(slot: &Path, package: &super::Package, pin: &NpmPackage<'_>) -> Option<PathBuf> {
    (package.version == pin.version && package.executable == pin.executable)
        .then(|| install::executable(&super::package_dir(slot, package), pin.executable).ok())
        .flatten()
}

fn valid_version(version: &str) -> bool {
    let mut parts = version.split('.').map(str::parse::<u32>);
    version
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
        && matches!(
            (parts.next(), parts.next(), parts.next(), parts.next()),
            (Some(Ok(_)), Some(Ok(_)), Some(Ok(_)), None)
        )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    name: String,
    version: String,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, String>,
    dist: Dist,
}

#[derive(Deserialize)]
struct Dist {
    integrity: String,
    tarball: String,
}

async fn artifact(
    pin: &NpmPackage<'_>,
    registry: &Url,
    transport: Transport,
) -> Result<Artifact, Failure> {
    #[expect(deprecated, reason = "use ADE's existing ring TLS provider")]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .https_only(matches!(transport, Transport::Https))
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|_| download_failed(pin.name, registry, "HTTP client setup failed"))?;
    let launcher = metadata(&http, registry, pin.name, pin.version).await?;
    if launcher
        .optional_dependencies
        .get(pin.native)
        .map(String::as_str)
        != Some(pin.version)
    {
        return Err(Failure::Unqualified);
    }
    let native = metadata(&http, registry, pin.native, pin.version).await?;
    let archive = pin.native.rsplit('/').next().ok_or(Failure::InvalidPin)?;
    let url = registry
        .join(&format!("{}/-/{archive}-{}.tgz", pin.native, pin.version))
        .map_err(|_| Failure::InvalidPin)?;
    if native.dist.tarball != url.as_str() {
        return Err(Failure::InvalidPin);
    }
    let sri = native
        .dist
        .integrity
        .strip_prefix("sha512-")
        .ok_or(Failure::InvalidPin)?;
    let digest = STANDARD
        .decode(sri)
        .map_err(|_| Failure::InvalidPin)?
        .try_into()
        .map_err(|_| Failure::InvalidPin)?;
    Ok(Artifact {
        name: pin.native.into(),
        version: pin.version.into(),
        url,
        integrity: Integrity::NpmSha512(digest),
        download_limit: DOWNLOAD_LIMIT,
        unpacked_limit: UNPACKED_LIMIT,
        executable: pin.executable.to_owned(),
    })
}

async fn metadata(
    http: &reqwest::Client,
    registry: &Url,
    name: &str,
    version: &str,
) -> Result<Metadata, Failure> {
    let name_path = name.replace('/', "%2f");
    let url = registry
        .join(&format!("{name_path}/{version}"))
        .map_err(|_| Failure::InvalidPin)?;
    let mut response = http
        .get(url)
        .send()
        .await
        .map_err(|error| download_failed(name, registry, request_failure(&error)))?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(download_status(name, &response));
    }
    let expected = response.content_length();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        download_interrupted(name, response.url(), bytes.len() as u64, expected, &error)
    })? {
        if bytes.len() + chunk.len() > METADATA_LIMIT {
            return Err(Failure::InvalidPin);
        }
        bytes.extend_from_slice(&chunk);
    }
    let package: Metadata = serde_json::from_slice(&bytes).map_err(|_| Failure::InvalidPin)?;
    if package.name != name || package.version != version {
        return Err(Failure::InvalidPin);
    }
    Ok(package)
}
