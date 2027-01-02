//! Asks GitHub for the newest release of this app. Nothing is downloaded or
//! installed here; see ADR 0009.
use serde::Deserialize;
use std::fmt;
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/hiranaka99/ZZZ-Fetcher/releases/latest";
const RELEASES: &str = "https://github.com/hiranaka99/ZZZ-Fetcher/releases";
/// The file players run. A withdrawn release keeps its page but not this file.
const EXECUTABLE: &str = "ZZZ-Fetcher.exe";
const TIMEOUT: Duration = Duration::from_secs(15);

/// A released version. Only plain numbers parse, so the links built from one
/// can hold nothing else that a server sent. They are opened by an app that
/// runs as administrator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    /// The running app's own version.
    pub fn current() -> Self {
        Self::parse(env!("CARGO_PKG_VERSION")).expect("the package version is three numbers")
    }

    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.').map(|part| {
            part.bytes()
                .all(|byte| byte.is_ascii_digit())
                .then(|| part.parse().ok())
                .flatten()
        });
        let version = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(Self(version))
    }

    /// The address of the executable itself.
    pub fn download_url(self) -> String {
        format!("{RELEASES}/download/v{self}/{EXECUTABLE}")
    }

    /// The release's page, with its notes.
    pub fn notes_url(self) -> String {
        format!("{RELEASES}/tag/v{self}")
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, minor, patch] = self.0;
        write!(f, "{major}.{minor}.{patch}")
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
}

/// The version GitHub's answer offers, if it is newer than `current` and its
/// executable can be downloaded.
fn newer(body: &str, current: Version) -> Result<Option<Version>, String> {
    let unreadable = || "GitHub sent an answer this version can't read.".to_owned();
    let release: Release = serde_json::from_str(body).map_err(|_| unreadable())?;
    let version = release
        .tag_name
        .strip_prefix('v')
        .and_then(Version::parse)
        .ok_or_else(unreadable)?;
    let downloadable = release
        .assets
        .iter()
        .any(|asset| asset.name == EXECUTABLE && asset.state == "uploaded");
    Ok((downloadable && version > current).then_some(version))
}

/// Ask GitHub for a version newer than this one. Blocks until it answers.
pub fn check() -> Result<Option<Version>, String> {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .timeout_global(Some(TIMEOUT))
        // GitHub refuses requests without one.
        .user_agent(crate::APP_NAME)
        .build()
        .into();
    let body = agent
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .call()
        .and_then(|mut response| response.body_mut().read_to_string())
        .map_err(|error| match error {
            ureq::Error::StatusCode(403 | 429) => {
                "GitHub is limiting requests. Try again later.".to_owned()
            }
            ureq::Error::StatusCode(code) => format!("GitHub answered with HTTP {code}."),
            ureq::Error::Timeout(_) => "GitHub took too long to answer.".to_owned(),
            _ => "GitHub can't be reached. Check your internet connection.".to_owned(),
        })?;
    newer(&body, Version::current())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn answer(tag: &str, assets: &[(&str, &str)]) -> String {
        let assets: Vec<_> = assets
            .iter()
            .map(|(name, state)| serde_json::json!({ "name": name, "state": state }))
            .collect();
        serde_json::json!({ "tag_name": tag, "assets": assets, "body": "notes" }).to_string()
    }

    #[test]
    fn versions_compare_by_number_and_hold_nothing_but_numbers() {
        assert!(version("2.0.10") > version("2.0.9"));
        assert!(version("10.0.0") > version("9.9.9"));
        for bad in [
            "",
            "2.0",
            "2.0.0.1",
            "2.0.0-rc1",
            "+2.0.0",
            "2..0",
            "2.0.0/../x",
            "2.0.99999999999",
        ] {
            assert_eq!(Version::parse(bad), None, "{bad}");
        }
        // The running version must parse, or no check could work.
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn only_a_newer_release_with_its_executable_is_offered() {
        let exe = [("SHA256SUMS.txt", "uploaded"), (EXECUTABLE, "uploaded")];
        let current = version("2.0.3");
        let offered = |tag, assets: &[_]| newer(&answer(tag, assets), current).unwrap();
        assert_eq!(offered("v2.1.0", &exe), Some(version("2.1.0")));
        assert_eq!(offered("v2.0.3", &exe), None);
        assert_eq!(offered("v2.0.2", &exe), None);
        // Withdrawn, or still being uploaded.
        assert_eq!(offered("v2.1.0", &exe[..1]), None);
        assert_eq!(offered("v2.1.0", &[(EXECUTABLE, "starter")]), None);
    }

    #[test]
    fn an_answer_that_cannot_be_read_is_an_error() {
        let current = version("2.0.3");
        for body in [
            "<html>",
            "{}",
            &answer("v2.1.0&calc", &[]),
            &answer("new", &[]),
        ] {
            assert!(newer(body, current).is_err(), "{body}");
        }
    }

    #[test]
    fn links_lead_to_the_release_itself() {
        let version = version("2.1.0");
        assert_eq!(
            version.download_url(),
            "https://github.com/hiranaka99/ZZZ-Fetcher/releases/download/v2.1.0/ZZZ-Fetcher.exe"
        );
        assert_eq!(
            version.notes_url(),
            "https://github.com/hiranaka99/ZZZ-Fetcher/releases/tag/v2.1.0"
        );
    }

    #[test]
    #[ignore = "asks GitHub"]
    fn github_answers_a_real_check() {
        check().unwrap();
    }
}
