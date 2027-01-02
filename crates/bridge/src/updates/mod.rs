//! Public releases only. No mail engine, account, cookies or caller-provided URLs.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::{Url, blocking::Client, redirect::Policy};
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    ffi::{CStr, CString, c_char},
    fs::{self, File},
    io::{Read, Write},
    panic::catch_unwind,
    path::Path,
    time::Duration,
};

const LIST: &str = "https://api.github.com/repos/alvinhhh/spoke/releases?per_page=30";
const DOWNLOAD: &str = "https://github.com/alvinhhh/spoke/releases/download";
const INDEX: &str = "Spoke-updates.json";
const PUBLIC_KEY: &str = include_str!("public-key.txt");
const CHANGELOG: &str = include_str!("../../../../CHANGELOG.md");
const MAX_FILE: u64 = 1024 * 1024 * 1024;

#[derive(Deserialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Platform {
    Windows,
    Portable,
    Android,
}

impl Platform {
    fn package(self, version: &str) -> String {
        match self {
            Self::Windows => "Spoke-Setup.exe".into(),
            Self::Portable => "Spoke-win-x64.zip".into(),
            Self::Android => format!("Spoke-{version}-android-arm64.apk"),
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Request {
    History,
    Check {
        platform: Platform,
        installed: String,
    },
    Download {
        platform: Platform,
        installed: String,
        version: String,
        sha256: String,
        directory: String,
    },
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    published_at: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Signed {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    format: String,
    version: String,
    changes: Vec<String>,
    packages: Vec<Package>,
}

#[derive(Deserialize, Serialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Package {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Error {
    Invalid,
    Connection,
    Verification,
    Storage,
    Changed,
}
type Result<T> = std::result::Result<T, Error>;

fn version(value: &str) -> Option<[u16; 3]> {
    let mut parts = value.split('.');
    let mut number = [0; 3];
    for field in &mut number {
        let part = parts.next()?;
        *field = part.parse().ok()?;
        if field.to_string() != part {
            return None;
        }
    }
    parts.next().is_none().then_some(number)
}

fn history() -> Value {
    let releases: Vec<_> = CHANGELOG
        .split("\n## ")
        .filter_map(|section| {
            let mut lines = section.lines();
            let (number, date) = lines.next()?.split_once(" - ")?;
            version(number)?;
            let changes: Vec<_> = lines.filter_map(|line| line.strip_prefix("- ")).collect();
            Some(json!({"version": number, "date": date, "changes": changes}))
        })
        .collect();
    json!({"status": "history", "releases": releases})
}

impl Release {
    fn file(&self, name: &str) -> Result<&Asset> {
        let mut found = self.assets.iter().filter(|item| item.name == name);
        let file = found.next().ok_or(Error::Verification)?;
        if found.next().is_some()
            || file.state != "uploaded"
            || !(1..=MAX_FILE).contains(&file.size)
        {
            return Err(Error::Verification);
        }
        Ok(file)
    }

    fn url(&self, name: &str) -> String {
        format!("{DOWNLOAD}/{}/{name}", self.tag_name)
    }

    fn verify(
        &self,
        platform: Platform,
        data: &[u8],
        key: &[u8],
    ) -> Result<(Package, Vec<String>)> {
        let signed: Signed = serde_json::from_slice(data).map_err(|_| Error::Verification)?;
        let signature = STANDARD
            .decode(signed.signature)
            .map_err(|_| Error::Verification)?;
        UnparsedPublicKey::new(&ED25519, key)
            .verify(signed.payload.as_bytes(), &signature)
            .map_err(|_| Error::Verification)?;
        let manifest: Manifest =
            serde_json::from_str(&signed.payload).map_err(|_| Error::Verification)?;
        if manifest.format != "org.spoke.mail.updates.v1"
            || self.tag_name != format!("v{}", manifest.version)
            || version(&manifest.version).is_none()
            || !(1..=32).contains(&manifest.changes.len())
            || manifest.changes.iter().any(|line| {
                line.trim().is_empty() || line.len() > 1000 || line.chars().any(char::is_control)
            })
        {
            return Err(Error::Verification);
        }
        let name = platform.package(&manifest.version);
        let mut matches = manifest.packages.into_iter().filter(|p| p.name == name);
        let package = matches.next().ok_or(Error::Verification)?;
        let asset = self.file(&name)?;
        if matches.next().is_some()
            || asset.size != package.size
            || package.sha256.len() != 64
            || !package
                .sha256
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            || asset
                .digest
                .as_deref()
                .is_some_and(|s| s != format!("sha256:{}", package.sha256))
        {
            return Err(Error::Verification);
        }
        Ok((package, manifest.changes))
    }
}

fn newest(releases: &[Release], platform: Platform, installed: &str) -> Result<Option<usize>> {
    let current = version(installed).ok_or(Error::Invalid)?;
    Ok(releases
        .iter()
        .enumerate()
        .filter_map(|(i, release)| {
            let tag = release.tag_name.strip_prefix('v')?;
            let number = version(tag)?;
            if release.draft
                || release.prerelease
                || number <= current
                || release.published_at.as_deref().is_none_or(str::is_empty)
                || !release
                    .assets
                    .iter()
                    .any(|asset| asset.name == platform.package(tag))
            {
                return None;
            }
            Some((number, i))
        })
        .max()
        .map(|(_, i)| i))
}

fn allowed(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "api.github.com"
                    | "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

fn client() -> Result<Client> {
    Client::builder()
        .https_only(true)
        .user_agent("Spoke-Updater")
        .connect_timeout(Duration::from_secs(10))
        .redirect(Policy::custom(|step| {
            if step.previous().len() < 5 && allowed(step.url()) {
                step.follow()
            } else {
                step.stop()
            }
        }))
        .build()
        .map_err(|_| Error::Connection)
}

fn get(client: &Client, url: &str, seconds: u64) -> Result<reqwest::blocking::Response> {
    let response = client
        .get(url)
        .timeout(Duration::from_secs(seconds))
        .send()
        .map_err(|_| Error::Connection)?;
    if response.status() != reqwest::StatusCode::OK {
        return Err(Error::Connection);
    }
    Ok(response)
}

fn bytes(source: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    source
        .take(limit + 1)
        .read_to_end(&mut data)
        .map_err(|_| Error::Connection)?;
    if data.len() as u64 > limit {
        return Err(Error::Verification);
    }
    Ok(data)
}

fn stage(directory: &Path, package: &Package, mut source: impl Read) -> Result<()> {
    // A fresh, private cache folder per attempt. Never open, overwrite or remove an old package.
    let path = directory.join("download.part");
    let target = directory.join(&package.name);
    let mut file = File::create_new(&path).map_err(|_| Error::Storage)?;
    let result = (|| {
        let mut digest = Sha256::new();
        let mut count = 0;
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let n = source.read(&mut chunk).map_err(|_| Error::Connection)?;
            if n == 0 {
                break;
            }
            count += n as u64;
            if count > package.size {
                return Err(Error::Verification);
            }
            file.write_all(&chunk[..n]).map_err(|_| Error::Storage)?;
            digest.update(&chunk[..n]);
        }
        if count != package.size || format!("{:x}", digest.finalize()) != package.sha256 {
            return Err(Error::Verification);
        }
        file.sync_all().map_err(|_| Error::Storage)?;
        drop(file);
        if target.try_exists().map_err(|_| Error::Storage)? {
            return Err(Error::Storage);
        }
        fs::rename(&path, &target).map_err(|_| Error::Storage)
    })();
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}

fn execute(request: Request) -> Result<Value> {
    if matches!(request, Request::History) {
        return Ok(history());
    }
    if cfg!(any(
        feature = "callback-probe",
        feature = "benchmark",
        target_os = "ios"
    )) {
        return Err(Error::Invalid);
    }
    let key = STANDARD
        .decode(PUBLIC_KEY.trim())
        .map_err(|_| Error::Verification)?;
    let client = client()?;
    resolve(request, &key, |url, seconds| get(&client, url, seconds))
}

fn resolve<R: Read>(
    request: Request,
    key: &[u8],
    fetch: impl Fn(&str, u64) -> Result<R>,
) -> Result<Value> {
    let (platform, installed) = match &request {
        Request::History => return Ok(history()),
        Request::Check {
            platform,
            installed,
        }
        | Request::Download {
            platform,
            installed,
            ..
        } => (*platform, installed),
    };
    version(installed).ok_or(Error::Invalid)?;
    let list = bytes(fetch(LIST, 20)?, 4 * 1024 * 1024)?;
    let releases: Vec<Release> = serde_json::from_slice(&list).map_err(|_| Error::Verification)?;
    let Some(index) = newest(&releases, platform, installed)? else {
        return if matches!(request, Request::Check { .. }) {
            Ok(json!({"status":"current"}))
        } else {
            Err(Error::Changed)
        };
    };
    let release = &releases[index];
    let tag = &release.tag_name[1..];
    let metadata = release.file(INDEX)?;
    if metadata.size > 65536 {
        return Err(Error::Verification);
    }
    let signed = bytes(fetch(&release.url(INDEX), 20)?, metadata.size)?;
    if signed.len() as u64 != metadata.size {
        return Err(Error::Verification);
    }
    let (package, changes) = release.verify(platform, &signed, key)?;
    if let Request::Download {
        version,
        sha256,
        directory,
        ..
    } = request
    {
        if version != tag || sha256 != package.sha256 {
            return Err(Error::Changed);
        }
        if !Path::new(&directory).is_absolute() {
            return Err(Error::Invalid);
        }
        let response = fetch(&release.url(&package.name), 900)?;
        stage(Path::new(&directory), &package, response)?;
        return Ok(json!({"status":"ready","name":package.name}));
    }
    Ok(json!({"status":"available","version":tag,"changes":changes,"package":package}))
}

pub(super) fn run(input: &str) -> String {
    let result = serde_json::from_str(input)
        .map_err(|_| Error::Invalid)
        .and_then(execute);
    result
        .unwrap_or_else(|error| json!({"status":"error","error":error}))
        .to_string()
}

/// # Safety
/// The argument must be null or a readable NUL-terminated string for the duration
/// of the call. The caller releases the result exactly once with spoke_free.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn spoke_updates(request: *const c_char) -> *mut c_char {
    catch_unwind(|| {
        if request.is_null() {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller supplies a valid string as described above.
        let input = unsafe { CStr::from_ptr(request) };
        let result = run(input.to_str().unwrap_or_default());
        CString::new(result)
            .map(CString::into_raw)
            .unwrap_or_default()
    })
    .unwrap_or_default()
}

#[cfg(test)]
mod tests;
