//! The built-in profiles, loaded and verified at startup.
//!
//! Every profile under `profiles/` is read when the service starts, and the service refuses to
//! start if any fails: otherwise `GET /` would list profiles that cannot solve. Loading alone
//! does not catch a bad header order, which only shows when a client is built, so each profile
//! is also [`verified`](crate::Browser::verify), without network access.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::Browser;
use crate::contract::Profile as ProfileInfo;

/// The profiles, by name.
#[derive(Clone)]
pub struct Profiles {
    browsers: Arc<BTreeMap<String, Arc<Browser>>>,
    infos: Vec<ProfileInfo>,
    default: Arc<str>,
}

impl Profiles {
    /// Loads every `*.json` under `directory` (the profiles' directory, where each profile's
    /// stored answers sit beside it as `<name>/answers.json`).
    ///
    /// # Errors
    ///
    /// The first profile that fails to load or verify, named. A directory with no profile
    /// fails too, since a service with nothing to solve with is misconfigured.
    pub fn load(directory: impl AsRef<Path>, default: &str) -> Result<Self, LoadError> {
        let directory = directory.as_ref();
        let read = |directory: &Path| -> std::io::Result<Vec<PathBuf>> {
            std::fs::read_dir(directory)?
                .map(|entry| entry.map(|entry| entry.path()))
                .collect()
        };
        let mut paths: Vec<PathBuf> = read(directory)
            .map_err(|source| LoadError::Read {
                directory: directory.to_owned(),
                source,
            })?
            .into_iter()
            .filter(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "json")
            })
            .collect();
        paths.sort();
        if paths.is_empty() {
            return Err(LoadError::None {
                directory: directory.to_owned(),
            });
        }
        let mut browsers = BTreeMap::new();
        let mut infos = Vec::with_capacity(paths.len());
        for path in paths {
            let name = profile_name(&path);
            let browser = Browser::read(&path)
                .and_then(|browser| browser.verify().map(|()| browser))
                .map_err(|source| LoadError::Profile {
                    path: path.clone(),
                    source,
                })?;
            let user_agent = browser.user_agent().to_owned();
            if user_agent.is_empty() {
                return Err(LoadError::Profile {
                    path: path.clone(),
                    source: crate::Error::Config(anyhow::anyhow!(
                        "the profile names no `User-Agent` in `transport.headers`"
                    )),
                });
            }
            infos.push(ProfileInfo {
                name: name.clone(),
                user_agent,
                platform: platform_name(browser.platform()),
            });
            browsers.insert(name, Arc::new(browser));
        }
        if !browsers.contains_key(default) {
            return Err(LoadError::Default {
                name: default.to_owned(),
                available: browsers.keys().map(|name| name.to_string()).collect(),
            });
        }
        Ok(Self {
            browsers: Arc::new(browsers),
            infos,
            default: Arc::from(default),
        })
    }

    /// The profile a request names, or the default when it names none.
    ///
    /// # Errors
    ///
    /// The available names, for `unknown_profile`.
    pub fn resolve(&self, name: Option<&str>) -> Result<(Arc<str>, Arc<Browser>), Vec<String>> {
        let name = name.unwrap_or(&self.default);
        self.browsers
            .get_key_value(name)
            .map(|(name, browser)| (Arc::from(name.as_str()), Arc::clone(browser)))
            .ok_or_else(|| self.names())
    }

    /// The names, in order, for `details.available_profiles`.
    #[must_use]
    pub fn names(&self) -> Vec<String> {
        self.browsers.keys().map(|name| name.to_string()).collect()
    }

    /// The listing for `GET /`.
    #[must_use]
    pub fn infos(&self) -> &[ProfileInfo] {
        &self.infos
    }
}

/// Why the service cannot start.
#[derive(Debug)]
pub enum LoadError {
    Read {
        directory: PathBuf,
        source: std::io::Error,
    },
    None {
        directory: PathBuf,
    },
    Profile {
        path: PathBuf,
        source: crate::Error,
    },
    Default {
        name: String,
        available: Vec<String>,
    },
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Read { directory, source } => {
                write!(formatter, "reading {}: {source}", directory.display())
            }
            Self::None { directory } => {
                write!(formatter, "{} holds no profile", directory.display())
            }
            Self::Profile { path, source } => {
                write!(formatter, "{}: {source:#}", path.display())
            }
            Self::Default { name, available } => {
                write!(
                    formatter,
                    "DEFAULT_PROFILE {name:?} is not built in; available: {}",
                    available.join(", ")
                )
            }
        }
    }
}

/// The profile's name: its file name without `.json`.
fn profile_name(path: &Path) -> String {
    path.file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The contract's name for the platform, which is wreq-util's.
#[must_use]
fn platform_name(platform: wreq_util::Platform) -> String {
    match platform {
        wreq_util::Platform::Windows => "windows",
        wreq_util::Platform::MacOS => "macos",
        wreq_util::Platform::Linux => "linux",
        wreq_util::Platform::Android => "android",
        wreq_util::Platform::IOS => "ios",
        _ => "unknown",
    }
    .to_owned()
}
