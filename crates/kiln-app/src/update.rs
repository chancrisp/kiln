//! The optional update. Nothing here runs by itself: Check for updates asks
//! GitHub for the latest release, and when the MSI's Kiln finds a newer one
//! it offers its installer. Downloading it and opening it are each asked
//! about first.
//!
//! This half decides what an answer means and which addresses are trusted;
//! `win/updates.rs` makes the requests and keeps the file.

use serde::Deserialize;

/// The latest release of Kiln's public repository, which holds its code
/// and its releases.
pub const LATEST: &str = "https://api.github.com/repos/chancrisp/kiln/releases/latest";
/// Opened in the browser when Kiln can't get the installer itself.
pub const RELEASES_PAGE: &str = "https://github.com/chancrisp/kiln/releases/latest";
/// This build's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// Where a release's files are, before the tag.
const DOWNLOADS: &str = "https://github.com/chancrisp/kiln/releases/download/";
/// Largest installer taken; Kiln's packages are well under it.
const MAX_INSTALLER: u64 = 512 * 1024 * 1024;

/// A newer release's installer, as GitHub describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installer {
    /// As "0.2.1".
    pub version: String,
    /// `Kiln-<version>-x64-Setup.exe`.
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

/// An installer on this PC, checked against [`Installer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub installer: Installer,
    pub path: std::path::PathBuf,
}

/// What a downloaded installer waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    /// The person's press.
    Press,
    /// Kiln's own work to end.
    Work,
    /// Kiln to be closed: the installer was opened.
    Close,
}

/// Where the update stands, shown on Settings' version card.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate,
    /// A newer version, as "0.2.0", to get from its page.
    Available(String),
    /// A newer version whose installer Kiln can download.
    Offered(Installer),
    /// Its installer is on its way; at 100 it is being checked.
    Downloading(Installer, u8),
    Ready(Download, Wait),
    /// Windows is being asked to open the installer.
    Opening(Download),
    /// Kiln couldn't get or open the installer, for this reason; the
    /// button opens the release's page.
    Manual(String),
    /// The project has published no release yet.
    NoReleases,
    /// The check didn't finish; the reason is a short sentence.
    Failed(String),
}

/// What the server answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    /// HTTP 200 with this body.
    Body(String),
    /// Any other HTTP status.
    Status(u32),
    /// No answer: the request itself failed.
    Unreachable,
}

/// The parts of GitHub's description of a release that Kiln reads.
#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    #[serde(default)]
    state: Option<String>,
    #[serde(default)]
    digest: Option<String>,
    browser_download_url: String,
}

fn installer_name(version: &str) -> String {
    format!("Kiln-{version}-x64-Setup.exe")
}

/// Cleanup must recognize only the exact stable names accepted for download.
pub(crate) fn is_installer_name(name: &str) -> bool {
    name.strip_prefix("Kiln-")
        .and_then(|s| s.strip_suffix("-x64-Setup.exe"))
        .and_then(version)
        .is_some_and(|v| v.is_release() && name == installer_name(&v.to_string()))
}

impl Release {
    /// The installer of `latest`, this release's version. `None` unless it
    /// is a stable release with exactly one file of the exact name, at the
    /// exact address, with a size and a SHA-256.
    fn installer(&self, latest: &Version) -> Option<Installer> {
        let version = latest.to_string();
        let tag = format!("v{version}");
        if self.draft || self.prerelease || !latest.is_release() || self.tag_name != tag {
            return None;
        }
        let name = installer_name(&version);
        let mut named = self.assets.iter().filter(|a| a.name == name);
        let (asset, None) = (named.next()?, named.next()) else {
            return None;
        };
        let url = format!("{DOWNLOADS}{tag}/{name}");
        let whole = asset.state.as_deref() == Some("uploaded")
            && (1..=MAX_INSTALLER).contains(&asset.size)
            && asset.browser_download_url == url;
        if !whole {
            return None;
        }
        Some(Installer {
            sha256: sha256(asset.digest.as_deref()?)?,
            size: asset.size,
            version,
            name,
            url,
        })
    }
}

/// GitHub's `sha256:<64 hex digits>`.
fn sha256(digest: &str) -> Option<[u8; 32]> {
    let hex = digest.strip_prefix("sha256:")?;
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

/// An HTTPS address Kiln may ask, split as WinHTTP takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    /// The path and query.
    pub path: String,
}

/// What a request is for, which decides where it may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Check,
    Download,
}

/// `url` as an [`Address`], when it is one of GitHub's that `purpose` may
/// go to. Each redirect is held to this too. A port, a user name, a
/// relative address or anything but HTTPS is refused.
pub fn trusted(url: &str, purpose: Purpose) -> Option<Address> {
    let plain = |b: u8| b.is_ascii_graphic() && b != b'\\' && b != b'#';
    if !url.bytes().all(plain) {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_at(rest.find('/')?);
    let ok = match purpose {
        Purpose::Check => host == "api.github.com",
        Purpose::Download => match host {
            "github.com" => url.starts_with(DOWNLOADS) && !path.contains(".."),
            // Where GitHub keeps the files of releases.
            "release-assets.githubusercontent.com" | "objects.githubusercontent.com" => true,
            _ => false,
        },
    };
    ok.then(|| Address {
        host: host.to_owned(),
        path: path.to_owned(),
    })
}

impl UpdateState {
    /// Read the server's answer against this build's version. `installs`
    /// says this Kiln is the MSI's, which the installer can update.
    pub fn from_reply(reply: &Reply, installs: bool) -> Self {
        Self::from_reply_for(reply, CURRENT, installs)
    }

    fn from_reply_for(reply: &Reply, current: &str, installs: bool) -> Self {
        match reply {
            Reply::Body(json) => {
                let release = serde_json::from_str::<Release>(json).ok();
                let latest = release.as_ref().and_then(|r| version(&r.tag_name));
                let (Some(release), Some(latest)) = (release, latest) else {
                    return UpdateState::Failed("GitHub's answer didn't name a version.".into());
                };
                if version(current).is_none_or(|c| latest <= c) {
                    return UpdateState::UpToDate;
                }
                match release.installer(&latest).filter(|_| installs) {
                    Some(installer) => UpdateState::Offered(installer),
                    None => UpdateState::Available(latest.to_string()),
                }
            }
            Reply::Status(404) => UpdateState::NoReleases,
            Reply::Status(403 | 429) => {
                UpdateState::Failed("GitHub is limiting requests. Try again later.".into())
            }
            Reply::Status(_) => UpdateState::Failed("GitHub didn't answer as expected.".into()),
            Reply::Unreachable => UpdateState::Failed("Couldn't reach GitHub.".into()),
        }
    }

    /// The version card's line and whether it is quiet (dim) text.
    pub fn note(&self) -> (String, bool) {
        match self {
            UpdateState::Idle => (format!("Kiln {CURRENT}"), true),
            UpdateState::Checking => ("Checking for updates…".into(), true),
            UpdateState::UpToDate => (format!("Kiln {CURRENT} is up to date."), true),
            UpdateState::Available(v) => (format!("Kiln {v} is available."), false),
            UpdateState::Offered(i) => (format!("Kiln {} is available.", i.version), false),
            UpdateState::Downloading(_, 100) => ("Checking the download…".into(), true),
            UpdateState::Downloading(i, percent) => {
                (format!("Downloading Kiln {}… {percent}%", i.version), true)
            }
            UpdateState::Ready(d, Wait::Press) => (
                format!("Kiln {} is ready to install.", d.installer.version),
                false,
            ),
            UpdateState::Ready(_, Wait::Work) => {
                ("Wait for Kiln to finish, then install.".into(), false)
            }
            UpdateState::Ready(_, Wait::Close) => {
                ("Quit Kiln before continuing in Setup.".into(), false)
            }
            UpdateState::Opening(_) => ("Opening the installer…".into(), true),
            UpdateState::NoReleases => ("No releases are published yet.".into(), true),
            UpdateState::Manual(why) | UpdateState::Failed(why) => (why.clone(), false),
        }
    }

    /// Whether the note says something went wrong.
    pub fn alert(&self) -> bool {
        matches!(self, UpdateState::Failed(_) | UpdateState::Manual(_))
    }

    /// The button's label.
    pub fn button(&self) -> &'static str {
        match self {
            UpdateState::Available(_) | UpdateState::Manual(_) => "Open release page",
            UpdateState::Offered(_) => "Get the update",
            UpdateState::Downloading(..) => "Cancel download",
            UpdateState::Ready(..) | UpdateState::Opening(_) => "Install update",
            _ => "Check for updates",
        }
    }
}

/// A version, ordered as semver orders them (DIST-27): by its numbers,
/// then a pre-release before the release itself. Build metadata (after
/// `+`) is not compared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Version {
    core: (u64, u64, u64),
    /// The dot-separated parts after `-`; empty for a release.
    pre: Vec<Part>,
}

/// One part of a pre-release: a number compares as one, and comes before
/// any word.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(u64),
    Word(String),
}

impl Version {
    /// Its major, minor and patch numbers.
    pub(crate) fn core(&self) -> (u64, u64, u64) {
        self.core
    }

    /// Whether it is a release rather than a pre-release.
    pub(crate) fn is_release(&self) -> bool {
        self.pre.is_empty()
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.core.cmp(&other.core).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => std::cmp::Ordering::Equal,
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                // Part by part, and a shorter list first when one starts
                // the other.
                (false, false) => self.pre.cmp(&other.pre),
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (a, b, c) = self.core;
        write!(f, "{a}.{b}.{c}")?;
        for (k, p) in self.pre.iter().enumerate() {
            f.write_str(if k == 0 { "-" } else { "." })?;
            match p {
                Part::Number(n) => write!(f, "{n}")?,
                Part::Word(w) => f.write_str(w)?,
            }
        }
        Ok(())
    }
}

/// "v1.2.3", "1.2", "1.2.3-rc.1" or "1.2.3+build" as a [`Version`].
pub(crate) fn version(tag: &str) -> Option<Version> {
    let text = tag.trim().trim_start_matches(['v', 'V']);
    let text = text.split('+').next()?;
    let (core, pre) = match text.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (text, None),
    };
    let mut parts = core.split('.').map(|p| p.parse::<u64>());
    let major = parts.next()?.ok()?;
    let minor = parts.next().transpose().ok()?.unwrap_or(0);
    let patch = parts.next().transpose().ok()?.unwrap_or(0);
    if parts.next().is_some() {
        return None;
    }
    let pre = match pre {
        None => vec![],
        Some(pre) => pre
            .split('.')
            .map(|p| match p.parse::<u64>() {
                Ok(n) => Some(Part::Number(n)),
                Err(_) if !p.is_empty() => Some(Part::Word(p.to_owned())),
                Err(_) => None,
            })
            .collect::<Option<Vec<_>>>()?,
    };
    Some(Version {
        core: (major, minor, patch),
        pre,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The one public repository holds the code and the releases (D1).
    #[test]
    fn the_check_asks_the_public_repository() {
        assert_eq!(
            trusted(LATEST, Purpose::Check),
            Some(Address {
                host: "api.github.com".into(),
                path: "/repos/chancrisp/kiln/releases/latest".into(),
            })
        );
        assert_eq!(
            RELEASES_PAGE,
            "https://github.com/chancrisp/kiln/releases/latest"
        );
    }

    fn body(tag: &str) -> Reply {
        Reply::Body(format!(
            "{{\"url\":\"x\",\"tag_name\" : \"{tag}\",\"name\":\"Kiln {tag}\"}}"
        ))
    }

    #[test]
    fn versions_parse() {
        let core = |t: &str| version(t).map(|v| v.core);
        assert_eq!(core("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(core("0.10"), Some((0, 10, 0)));
        assert_eq!(core("2.0.0-beta.1"), Some((2, 0, 0)));
        assert_eq!(core("1.2.3+build.5"), Some((1, 2, 3)));
        assert_eq!(version("release"), None);
        assert_eq!(version("1.2.3.4"), None);
        assert_eq!(version("1.2.3-"), None);
        assert_eq!(version(CURRENT).map(|_| ()), Some(()));
    }

    /// Versions order as semver has them (DIST-27): a release comes after
    /// its own pre-releases, and pre-release parts compare as numbers when
    /// they are numbers.
    #[test]
    fn pre_releases_come_before_their_release() {
        let v = |t: &str| version(t).unwrap();
        assert!(v("0.1.0-rc.1") < v("0.1.0"));
        assert!(v("0.1.0-rc.1") < v("0.1.0-rc.2"));
        assert!(v("0.1.0-rc.2") < v("0.1.0-rc.10"));
        assert!(v("0.1.0-alpha") < v("0.1.0-alpha.1"));
        assert!(v("0.1.0-alpha.9") < v("0.1.0-beta"));
        assert!(v("0.1.0-1") < v("0.1.0-alpha"));
        assert!(v("0.1.0") < v("0.1.1-rc.1"));
        assert_eq!(v("0.1.0+a"), v("0.1.0+b"));
    }

    /// A release candidate is offered its release; a release is never
    /// offered a candidate.
    #[test]
    fn a_candidate_is_offered_its_release() {
        let s = UpdateState::from_reply_for(&body("v0.1.0"), "0.1.0-rc.1", false);
        assert_eq!(s, UpdateState::Available("0.1.0".into()));
        let s = UpdateState::from_reply_for(&body("v0.1.0-rc.2"), "0.1.0", false);
        assert_eq!(s, UpdateState::UpToDate);
        let s = UpdateState::from_reply_for(&body("v0.2.0-rc.1"), "0.1.0", false);
        assert_eq!(s, UpdateState::Available("0.2.0-rc.1".into()));
    }

    #[test]
    fn newer_releases_are_offered() {
        let s = UpdateState::from_reply_for(&body("v0.10.0"), "0.9.1", false);
        assert_eq!(s, UpdateState::Available("0.10.0".into()));
        assert_eq!(s.button(), "Open release page");
        assert_eq!(
            UpdateState::Manual("Download failed".into()).button(),
            "Open release page"
        );
        assert_eq!(s.note(), ("Kiln 0.10.0 is available.".into(), false));
    }

    #[test]
    fn same_or_older_is_up_to_date() {
        for tag in ["v0.1.0", "0.0.9"] {
            let s = UpdateState::from_reply_for(&body(tag), "0.1.0", false);
            assert_eq!(s, UpdateState::UpToDate, "{tag}");
            assert_eq!(s.button(), "Check for updates");
        }
    }

    #[test]
    fn failures_say_what_happened() {
        let from = |r| UpdateState::from_reply_for(&r, "0.1.0", false);
        assert_eq!(from(Reply::Status(404)), UpdateState::NoReleases);
        assert!(matches!(from(Reply::Status(403)), UpdateState::Failed(_)));
        assert!(matches!(from(Reply::Status(500)), UpdateState::Failed(_)));
        assert!(matches!(from(Reply::Unreachable), UpdateState::Failed(_)));
        assert!(matches!(
            from(Reply::Body("{\"message\":\"hi\"}".into())),
            UpdateState::Failed(_)
        ));
    }

    #[test]
    fn notes_follow_the_voice_rules() {
        let UpdateState::Offered(offer) = offered(&release()) else {
            panic!("an installer is offered");
        };
        let ready = Download {
            installer: offer.clone(),
            path: "x".into(),
        };
        let states = [
            UpdateState::Idle,
            UpdateState::Checking,
            UpdateState::UpToDate,
            UpdateState::Available("9.9.9".into()),
            UpdateState::Offered(offer.clone()),
            UpdateState::Downloading(offer.clone(), 45),
            UpdateState::Downloading(offer.clone(), 100),
            UpdateState::Ready(ready.clone(), Wait::Press),
            UpdateState::Ready(ready.clone(), Wait::Work),
            UpdateState::Ready(ready.clone(), Wait::Close),
            UpdateState::Opening(ready),
            UpdateState::NoReleases,
            UpdateState::from_reply_for(&Reply::Unreachable, "0.1.0", false),
            UpdateState::from_reply_for(&Reply::Status(429), "0.1.0", false),
        ];
        for s in states {
            let (text, _) = s.note();
            assert!(!text.contains('!'), "{text}");
            assert!(text.len() <= 48, "too long for the panel: {text}");
        }
    }

    const SETUP: &str = "Kiln-0.2.1-x64-Setup.exe";

    /// GitHub's description of 0.2.1, with the parts Kiln reads.
    fn release() -> serde_json::Value {
        serde_json::json!({
            "tag_name": "v0.2.1",
            "draft": false,
            "prerelease": false,
            "assets": [
                { "name": "SHA256SUMS.txt", "size": 9, "browser_download_url": "x" },
                {
                    "name": SETUP,
                    "size": 52_000_000,
                    "state": "uploaded",
                    "digest": format!("sha256:{}", "aB".repeat(32)),
                    "browser_download_url": format!(
                        "https://github.com/chancrisp/kiln/releases/download/v0.2.1/{SETUP}"
                    ),
                },
            ],
        })
    }

    fn offered(release: &serde_json::Value) -> UpdateState {
        UpdateState::from_reply_for(&Reply::Body(release.to_string()), "0.2.0", true)
    }

    #[test]
    fn an_installed_kiln_is_offered_the_installer() {
        assert_eq!(offered(&release()).button(), "Get the update");
        let UpdateState::Offered(i) = offered(&release()) else {
            panic!("an installer is offered");
        };
        assert_eq!(
            (i.version.as_str(), i.name.as_str(), i.size, i.sha256),
            ("0.2.1", SETUP, 52_000_000, [0xab; 32])
        );
        assert!(trusted(&i.url, Purpose::Download).is_some());
        assert!(is_installer_name(&i.name));
        let body = Reply::Body(release().to_string());
        assert_eq!(
            UpdateState::from_reply_for(&body, "0.2.0", false),
            UpdateState::Available("0.2.1".into()),
            "any other Kiln gets it from its page"
        );
        assert_eq!(
            UpdateState::from_reply_for(&body, "0.2.1", true),
            UpdateState::UpToDate
        );
    }

    /// Anything short of an exact match falls back to the releases page.
    #[test]
    fn an_installer_that_isnt_exact_is_not_offered() {
        use serde_json::{json, Value};
        let page = UpdateState::Available("0.2.1".into());
        let asset = |field: &str, value: Value| {
            let mut r = release();
            r["assets"][1][field] = value;
            assert_eq!(offered(&r), page, "{field}");
        };
        asset("name", json!("Kiln-0.2.2-x64-Setup.exe"));
        asset("name", json!("kiln-0.2.1-x64-setup.exe"));
        asset("size", json!(0));
        asset("size", json!(MAX_INSTALLER + 1));
        asset("state", json!("starter"));
        asset("digest", Value::Null);
        asset("digest", json!("ab".repeat(32)));
        asset("digest", json!(format!("sha256:{}", "ab".repeat(31))));
        asset("digest", json!(format!("sha256:+{}", "a".repeat(63))));
        asset(
            "browser_download_url",
            json!(format!("https://example.com/v0.2.1/{SETUP}")),
        );
        for flag in ["draft", "prerelease"] {
            let mut r = release();
            r[flag] = json!(true);
            assert_eq!(offered(&r), page, "{flag}");
        }
        let mut r = release();
        let twin = r["assets"][1].clone();
        r["assets"].as_array_mut().unwrap().push(twin);
        assert_eq!(offered(&r), page, "two of the name");
        let mut r = release();
        r["assets"] = json!([]);
        assert_eq!(offered(&r), page, "none");
        let mut r = release();
        r["tag_name"] = json!("0.2.1");
        assert_eq!(offered(&r), page, "another tag");
    }

    #[test]
    fn only_githubs_https_addresses_are_trusted() {
        let get = |u: &str| trusted(u, Purpose::Download);
        let file = "https://github.com/chancrisp/kiln/releases/download/v0.2.1/x.exe";
        assert!(get(file).is_some());
        let cdn = get("https://release-assets.githubusercontent.com/a/b?sig=c%2Fd").unwrap();
        assert_eq!(cdn.path, "/a/b?sig=c%2Fd");
        for bad in [
            "http://github.com/chancrisp/kiln/releases/download/v0.2.1/x.exe",
            "https://github.com/someone/kiln/releases/download/v0.2.1/x.exe",
            "https://github.com/chancrisp/kiln/releases/download/../../../../x/y.exe",
            "https://github.com:444/chancrisp/kiln/releases/download/v0.2.1/x.exe",
            "https://user@github.com/chancrisp/kiln/releases/download/v0.2.1/x.exe",
            "https://github.com.example.com/chancrisp/kiln/releases/download/x.exe",
            "https://raw.githubusercontent.com/a/b",
            "https://example.com\\@release-assets.githubusercontent.com/a",
            "https://release-assets.githubusercontent.com",
            "https://release-assets.githubusercontent.com/a b",
            "/chancrisp/kiln/releases/download/v0.2.1/x.exe",
            "",
        ] {
            assert_eq!(get(bad), None, "{bad}");
        }
        assert_eq!(trusted(file, Purpose::Check), None);
        assert_eq!(get(LATEST), None);
    }
}
