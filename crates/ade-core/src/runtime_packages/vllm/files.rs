//! The pinned files of the engine (`scripts/ci/vllm/wheel-lock.json`): the standalone Python and
//! the wheels, with the hash and the sizes of each. A file that names chips is only for cards with
//! one of them. Every size that the page shows comes from here.

use std::{
    collections::HashSet,
    path::{Component, Path},
};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::super::Failure;

const PINNED: &str = include_str!("../../../../../scripts/ci/vllm/wheel-lock.json");

#[derive(Clone, Debug)]
pub struct File {
    /// The name the file is kept under, one plain path component.
    pub name: String,
    pub url: url::Url,
    pub sha256: [u8; 32],
    /// What the download takes.
    pub bytes: u64,
    /// What its files and folders take on disk once unpacked, in blocks of 4 KiB.
    pub installed_bytes: u64,
    /// The chips the file is for, such as `gfx1100`; empty for a file that every card needs.
    chips: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct FileList {
    python: File,
    wheels: Vec<File>,
}

/// The files of one computer: the standalone Python as a gzip tar, and the wheels.
#[derive(Clone, Debug)]
pub struct Selection {
    pub python: File,
    pub wheels: Vec<File>,
}

impl Selection {
    pub fn files(&self) -> impl Iterator<Item = &File> {
        std::iter::once(&self.python).chain(&self.wheels)
    }

    pub fn download_bytes(&self) -> u64 {
        self.files().map(|file| file.bytes).sum()
    }

    pub fn installed_bytes(&self) -> u64 {
        self.files().map(|file| file.installed_bytes).sum()
    }

    /// Names this choice of files, so that two installs of the same ones are the same build.
    pub fn digest(&self) -> [u8; 32] {
        let mut digest = Sha256::new();
        for file in self.files() {
            digest.update(file.sha256);
        }
        digest.finalize().into()
    }
}

#[derive(Deserialize)]
struct Lock {
    inputs: Inputs,
    standalone_python: Sizes,
    wheels: Vec<Wheel>,
}

#[derive(Deserialize)]
struct Inputs {
    python: Source,
}

#[derive(Deserialize)]
struct Source {
    filename: String,
    url: String,
    sha256: String,
}

#[derive(Deserialize)]
struct Sizes {
    bytes: u64,
    installed_bytes: u64,
}

#[derive(Deserialize)]
struct Wheel {
    filename: String,
    /// Where upstream publishes the file.
    url: Option<String>,
    /// Where we publish the one file that we built.
    release_url: Option<String>,
    sha256: String,
    bytes: u64,
    installed_bytes: u64,
    #[serde(default)]
    chips: Vec<String>,
}

impl FileList {
    pub fn pinned() -> Result<Self, Failure> {
        Self::parse(PINNED)
    }

    pub fn parse(json: &str) -> Result<Self, Failure> {
        let lock: Lock = serde_json::from_str(json).map_err(|_| Failure::InvalidPin)?;
        let python = lock.inputs.python;
        let python = file(
            python.filename,
            &python.url,
            &python.sha256,
            lock.standalone_python,
            Vec::new(),
        )?;
        let mut names = HashSet::from([python.name.clone()]);
        let wheels = lock
            .wheels
            .into_iter()
            .map(|wheel| {
                let url = wheel.url.or(wheel.release_url).ok_or(Failure::InvalidPin)?;
                let sizes = Sizes {
                    bytes: wheel.bytes,
                    installed_bytes: wheel.installed_bytes,
                };
                let wheel = file(wheel.filename, &url, &wheel.sha256, sizes, wheel.chips)?;
                if !names.insert(wheel.name.clone()) {
                    return Err(Failure::InvalidPin);
                }
                Ok(wheel)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self { python, wheels })
    }

    /// The files for cards with `chips`. An empty slice is a computer whose chips could not be
    /// read, which takes every card's files. None when the list covers none of the chips.
    pub fn for_chips(&self, chips: &[String]) -> Option<Selection> {
        let covered = |file: &File| file.chips.iter().any(|chip| chips.contains(chip));
        if !chips.is_empty() && !self.wheels.iter().any(covered) {
            return None;
        }
        Some(Selection {
            python: self.python.clone(),
            wheels: self
                .wheels
                .iter()
                .filter(|file| chips.len() < 100 || file.chips.is_empty() || covered(file))
                .cloned()
                .collect(),
        })
    }
}

fn file(
    name: String,
    url: &str,
    sha256: &str,
    sizes: Sizes,
    chips: Vec<String>,
) -> Result<File, Failure> {
    let mut components = Path::new(&name).components();
    let plain =
        matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none();
    let url = url.parse().map_err(|_| Failure::InvalidPin)?;
    let mut digest = [0; 32];
    hex::decode_to_slice(sha256, &mut digest).map_err(|_| Failure::InvalidPin)?;
    if !plain || sizes.bytes == 0 || sizes.installed_bytes == 0 {
        return Err(Failure::InvalidPin);
    }
    Ok(File {
        name,
        url,
        sha256: digest,
        bytes: sizes.bytes,
        installed_bytes: sizes.installed_bytes,
        chips,
    })
}
