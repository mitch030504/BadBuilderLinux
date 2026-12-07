//! Release resolution and verified, transactional archive downloads.
use crate::models::{Artifact, ReleasePolicy, Source};
use crate::paths::{compute_sha256, full_path, validate_identifier};
use crate::runtime::check_cancelled;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Utc};
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const MAXIMUM_DOWNLOAD_BYTES: u64 = 16 * 1024 * 1024 * 1024;
#[derive(Debug, Clone)]
pub struct UntrustedArtifact {
    pub display_name: String,
    pub source: String,
    pub release: String,
    pub asset: String,
    pub sha256: String,
    pub bytes_changed: bool,
}
#[derive(Debug)]
pub struct DownloadResult {
    pub downloaded_count: usize,
    pub artifacts: Vec<(Artifact, PathBuf)>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtifactReference {
    pub version_tag: String,
    pub name: String,
    pub download_url: String,
    pub expected_sha256: Option<String>,
    pub source_description: String,
    pub content_length: Option<u64>,
    /// The digest the source reports: transport integrity only, never trust.
    pub transport_sha256: Option<String>,
    /// The catalog's pinned size.
    pub expected_size: Option<u64>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    pub created_at: DateTime<Utc>,
    pub published_at: Option<DateTime<Utc>>,
    pub assets: Vec<Asset>,
}
#[derive(Debug, Clone, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
    pub digest: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadManifest {
    #[serde(rename = "VersionTag")]
    pub version_tag: String,
    #[serde(rename = "AssetName")]
    pub asset_name: String,
    #[serde(rename = "ArchivePath")]
    pub archive_path: PathBuf,
    #[serde(rename = "TrustedSHA256")]
    pub trusted_sha256: Option<String>,
    #[serde(rename = "ApprovedSHA256")]
    pub approved_sha256: String,
    #[serde(rename = "UpdatedAtUtc")]
    pub updated_at_utc: DateTime<Utc>,
}
fn sha256_valid(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|c| c.is_ascii_hexdigit())
}
pub fn parse_digest(digest: Option<&str>) -> Option<String> {
    let digest = digest?;
    if digest.len() < 7 || !digest.get(..7)?.eq_ignore_ascii_case("sha256:") {
        return None;
    }
    let hash = &digest[7..];
    sha256_valid(hash).then(|| hash.to_ascii_uppercase())
}
pub fn validate_pinned_hash(hash: Option<&str>, name: &str) -> Result<Option<String>> {
    let Some(hash) = hash.filter(|v| !v.trim().is_empty()) else {
        return Ok(None);
    };
    ensure!(
        sha256_valid(hash),
        "The catalog SHA-256 for {name} is invalid."
    );
    Ok(Some(hash.to_ascii_uppercase()))
}
pub fn ensure_hash_matches(name: &str, actual: &str, expected: Option<&str>) -> Result<()> {
    ensure!(
        expected.is_none_or(|v| v.eq_ignore_ascii_case(actual)),
        "The SHA-256 for {name} does not match its trusted checksum."
    );
    Ok(())
}
pub fn select_release<'a>(
    releases: &'a [Release],
    policy: ReleasePolicy,
    tag: Option<&str>,
    owner: &str,
    repo: &str,
) -> Result<&'a Release> {
    // max_by_key takes the last tie; the original stable descending sort takes the first.
    let mut best: Option<&Release> = None;
    for release in releases
        .iter()
        .filter(|r| !r.draft)
        .filter(|r| match policy {
            ReleasePolicy::LatestStable => !r.prerelease,
            ReleasePolicy::LatestIncludingPrerelease => true,
            ReleasePolicy::ExactTag => Some(r.tag_name.as_str()) == tag,
        })
    {
        if best.is_none_or(|b| {
            release.published_at.unwrap_or(release.created_at)
                > b.published_at.unwrap_or(b.created_at)
        }) {
            best = Some(release);
        }
    }
    best.with_context(|| format!("No release matched the configured policy for {owner}/{repo}."))
}
fn simple_match(pattern: &str, value: &str) -> bool {
    // FileSystemName.MatchesSimpleExpression uses only '*' and '?' special characters.
    // .NET applies invariant Char casing and matches one UTF-16 code unit per '?'.
    let fold = |text: &str| {
        text.encode_utf16()
            .map(|unit| {
                let Some(character) = char::from_u32(u32::from(unit)) else {
                    return unit;
                };
                if character == '\u{0131}' {
                    return unit;
                }
                let mut upper = character.to_uppercase();
                match (upper.next(), upper.next()) {
                    (Some(first), None) if first.len_utf16() == 1 => first as u16,
                    _ => unit,
                }
            })
            .collect::<Vec<_>>()
    };
    let pattern = fold(pattern);
    let value = fold(value);
    let (mut p, mut v, mut star, mut restart) = (0, 0, None, 0);
    while v < value.len() {
        if p < pattern.len() && (pattern[p] == u16::from(b'?') || pattern[p] == value[v]) {
            p += 1;
            v += 1;
        } else if p < pattern.len() && pattern[p] == u16::from(b'*') {
            star = Some(p);
            p += 1;
            restart = v;
        } else if let Some(s) = star {
            restart += 1;
            v = restart;
            p = s + 1;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == u16::from(b'*') {
        p += 1;
    }
    p == pattern.len()
}
pub fn select_asset<'a>(assets: &'a [Asset], pattern: &str, name: &str) -> Result<&'a Asset> {
    let matches: Vec<_> = assets
        .iter()
        .filter(|a| simple_match(pattern, &a.name))
        .collect();
    match matches.as_slice() {
        [asset] => Ok(asset),
        [] => bail!("No release asset for {name} matched '{pattern}'."),
        _ => bail!(
            "Multiple release assets for {name} matched '{pattern}': {}.",
            matches
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}
/// Deadline of one metadata request or download, as the reference's linked cancellation source.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(600);

/// The reference's `HttpClient`: no client-wide timeout (each request carries its own deadline)
/// and .NET's redirect handling: up to 50 redirects, never from HTTPS down to HTTP.
pub fn http_client() -> Result<Client> {
    let redirects = reqwest::redirect::Policy::custom(|attempt| {
        let downgrade = attempt.previous().last().is_some_and(|previous| {
            previous.scheme() == "https" && attempt.url().scheme() == "http"
        });
        if downgrade {
            attempt.stop()
        } else if attempt.previous().len() > 50 {
            attempt.error("too many redirects")
        } else {
            attempt.follow()
        }
    });
    Ok(Client::builder()
        .timeout(None)
        .user_agent("BadBuilder/2")
        .redirect(redirects)
        .build()?)
}
fn pinned(source: Option<&Source>) -> Option<&str> {
    match source {
        Some(Source::GitHub { sha256, .. } | Source::Direct { sha256, .. }) => sha256.as_deref(),
        None => None,
    }
}
pub fn resolve_reference(client: &Client, artifact: &Artifact) -> Result<ArtifactReference> {
    check_cancelled()?;
    match artifact
        .source
        .as_ref()
        .context("No source is configured for this artifact.")?
    {
        Source::GitHub {
            owner,
            repo,
            pattern,
            policy,
            tag,
            sha256,
            expected_size,
        } => {
            let mut url = reqwest::Url::parse("https://api.github.com/")?;
            {
                let mut path = url
                    .path_segments_mut()
                    .map_err(|()| anyhow::anyhow!("Invalid GitHub API URL."))?;
                path.extend(["repos", owner, repo, "releases"]);
                if *policy == ReleasePolicy::ExactTag {
                    let tag = tag
                        .as_deref()
                        .filter(|v| !v.trim().is_empty())
                        .with_context(|| {
                            format!(
                                "{} has an exact-tag policy without a release tag.",
                                artifact.name
                            )
                        })?;
                    path.extend(["tags", tag]);
                }
            }
            if *policy != ReleasePolicy::ExactTag {
                url.set_query(Some("per_page=100"));
            }
            let response = client
                .get(url)
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28")
                .timeout(REQUEST_TIMEOUT)
                .send()?;
            ensure!(
                response.status().is_success(),
                "GitHub returned {} ({}) for release metadata.",
                response.status().as_u16(),
                response.status().canonical_reason().unwrap_or("Unknown")
            );
            let releases: Vec<Release> = if *policy == ReleasePolicy::ExactTag {
                vec![response.json()?]
            } else {
                response.json()?
            };
            let release = select_release(&releases, *policy, tag.as_deref(), owner, repo)?;
            let asset = select_asset(&release.assets, pattern, &artifact.name)?;
            let url = reqwest::Url::parse(&asset.browser_download_url)?;
            ensure!(
                url.scheme() == "https",
                "GitHub returned an unsafe asset URL for {}.",
                artifact.name
            );
            Ok(ArtifactReference {
                version_tag: release.tag_name.clone(),
                name: asset.name.clone(),
                download_url: url.to_string(),
                // The API digest is transport integrity only: a compromised release would supply
                // a matching digest, so only the catalog pin is trusted.
                expected_sha256: validate_pinned_hash(sha256.as_deref(), &artifact.name)?,
                source_description: format!("GitHub {owner}/{repo}"),
                content_length: Some(asset.size),
                transport_sha256: parse_digest(asset.digest.as_deref()),
                expected_size: *expected_size,
            })
        }
        Source::Direct {
            url,
            sha256,
            expected_size,
        } => {
            let url = reqwest::Url::parse(url).with_context(|| {
                format!(
                    "The direct source for {} must be an absolute HTTPS URL.",
                    artifact.name
                )
            })?;
            ensure!(
                url.scheme() == "https",
                "The direct source for {} must be an absolute HTTPS URL.",
                artifact.name
            );
            let name = url
                .path_segments()
                .and_then(|mut s| s.next_back())
                .filter(|v| !v.trim().is_empty())
                .context("The direct source has no file name.")?
                .to_owned();
            Ok(ArtifactReference {
                version_tag: "direct".into(),
                name,
                download_url: url.to_string(),
                expected_sha256: validate_pinned_hash(sha256.as_deref(), &artifact.name)?,
                source_description: url.origin().ascii_serialization(),
                content_length: None,
                transport_sha256: None,
                expected_size: *expected_size,
            })
        }
    }
}
/// `System.Text.Json` reads an ISO 8601 date, with or without a time, seconds or an offset.
fn json_date_time(text: &str) -> Option<DateTime<Utc>> {
    use chrono::{NaiveDate, NaiveDateTime};
    if let Ok(time) = DateTime::parse_from_rfc3339(text) {
        return Some(time.with_timezone(&Utc));
    }
    for format in ["%Y-%m-%dT%H:%M%:z", "%Y-%m-%dT%H:%MZ"] {
        if let Ok(time) = DateTime::parse_from_str(&text.replace('Z', "+00:00"), format) {
            return Some(time.with_timezone(&Utc));
        }
    }
    for format in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%dT%H:%M"] {
        if let Ok(time) = NaiveDateTime::parse_from_str(text, format) {
            return Some(time.and_utc());
        }
    }
    NaiveDate::parse_from_str(text, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|time| time.and_utc())
}
/// Largest manifest the reference reads.
const MAXIMUM_MANIFEST_BYTES: u64 = 64 * 1024;
/// Free space kept beyond the download itself.
const DOWNLOAD_SPACE_MARGIN_BYTES: u64 = 64 * 1024 * 1024;

/// An unverified artifact the person declined: the reference's `OperationCanceledException`,
/// which ends the run instead of offering a local archive.
#[derive(Debug)]
pub struct ApprovalDeclined(String);

impl std::fmt::Display for ApprovalDeclined {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ApprovalDeclined {}

/// `IsRecoverableFailure`: everything but cancellation and a declined approval.
fn recoverable(error: &anyhow::Error) -> bool {
    !crate::runtime::is_cancelled() && error.downcast_ref::<ApprovalDeclined>().is_none()
}

/// `ResolveManifestArchivePath`: a relative path that stays inside the artifact folder and is not
/// a link.
fn resolve_manifest_archive_path(root: &Path, archive_path: &Path) -> Option<PathBuf> {
    let text = archive_path.to_str()?;
    let candidate = crate::paths::resolve_inside(root, text).ok()?;
    if !crate::paths::is_within_root(root, &candidate, !cfg!(windows)).ok()? {
        return None;
    }
    let link = fs::symlink_metadata(&candidate).is_ok_and(|m| m.file_type().is_symlink());
    (!link).then_some(candidate)
}

/// The reference's `DownloadManifest` reading: a repeated property keeps its last value, and a
/// missing `UpdatedAtUtc` is the default date. A manifest records a previous decision; links,
/// oversized files, edited pins and archive paths outside the artifact folder are refused.
fn read_manifest(path: &Path) -> Option<DownloadManifest> {
    let info = fs::symlink_metadata(path).ok()?;
    if !info.is_file() || info.len() > MAXIMUM_MANIFEST_BYTES {
        return None;
    }
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let fields = value.as_object_mut()?;
    match fields.get("UpdatedAtUtc") {
        None => {
            fields.insert("UpdatedAtUtc".into(), "0001-01-01T00:00:00Z".into());
        }
        Some(serde_json::Value::String(text)) => {
            let time = json_date_time(text)?;
            fields.insert("UpdatedAtUtc".into(), time.to_rfc3339().into());
        }
        Some(_) => return None,
    }
    let mut manifest: DownloadManifest = serde_json::from_value(value).ok()?;
    let archive_path = manifest.archive_path.to_string_lossy().into_owned();
    let valid = !manifest.version_tag.trim().is_empty()
        && !manifest.asset_name.trim().is_empty()
        && !archive_path.trim().is_empty()
        && !archive_path.contains('\0')
        && sha256_valid(&manifest.approved_sha256)
        && manifest.trusted_sha256.as_deref().is_none_or(sha256_valid)
        // A pin must match the bytes; any divergence means the manifest was edited.
        && manifest
            .trusted_sha256
            .as_deref()
            .is_none_or(|trusted| trusted.eq_ignore_ascii_case(&manifest.approved_sha256))
        && crate::paths::normalize_relative_path(&archive_path).is_ok();
    if !valid {
        return None;
    }
    let root = full_path(path.parent()?).ok()?;
    manifest.archive_path = resolve_manifest_archive_path(&root, &manifest.archive_path)?;
    Some(manifest)
}
pub fn get_cached_archive_path(
    artifact: &Artifact,
    download_root: &Path,
) -> Result<Option<PathBuf>> {
    check_cancelled()?;
    let root = download_root.join(validate_identifier(&artifact.id)?);
    if !root.is_dir() {
        return Ok(None);
    }
    if let Some(manifest) = read_manifest(&root.join("download-manifest.json"))
        && manifest.archive_path.is_file()
    {
        return Ok(Some(manifest.archive_path));
    }
    let candidates: Vec<_> = fs::read_dir(&root)?
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| {
            let name = p.to_string_lossy().to_ascii_lowercase();
            !name.ends_with(".json") && !name.ends_with(".partial")
        })
        .collect();
    Ok(if candidates.len() == 1 {
        Some(full_path(&candidates[0])?)
    } else {
        None
    })
}
fn partial_path(target: &Path) -> PathBuf {
    let mut p = target.as_os_str().to_os_string();
    p.push(".partial");
    PathBuf::from(p)
}
pub fn download_to_partial(
    client: &Client,
    reference: &ArtifactReference,
    target: &Path,
) -> Result<String> {
    let partial = partial_path(target);
    if partial.exists() {
        fs::remove_file(&partial)?;
    }
    let deadline = std::time::Instant::now() + REQUEST_TIMEOUT;
    let timed_out = || {
        anyhow::anyhow!(
            "The download of {} timed out after {:?}.",
            reference.name,
            REQUEST_TIMEOUT
        )
    };
    let result = (|| {
        check_cancelled()?;
        let mut response = client
            .get(&reference.download_url)
            .timeout(REQUEST_TIMEOUT)
            .send()?;
        // `EnsureSuccessStatusCode`: only 2xx; a redirect that was not followed fails too.
        ensure!(
            response.status().is_success(),
            "Response status code does not indicate success: {}.",
            response.status()
        );
        let expected = response
            .content_length()
            .or(reference.content_length)
            .or(reference.expected_size);
        ensure!(
            expected.is_none_or(|n| n <= MAXIMUM_DOWNLOAD_BYTES),
            "The archive exceeds the {MAXIMUM_DOWNLOAD_BYTES} byte download limit."
        );
        let reserved = reference.expected_size.or(expected).unwrap_or(0);
        if reserved > 0 {
            let directory = full_path(target)?
                .parent()
                .context("The download target has no parent directory.")?
                .to_path_buf();
            let available = fs2::available_space(&directory)?;
            if available < reserved.saturating_add(DOWNLOAD_SPACE_MARGIN_BYTES) {
                return Err(std::io::Error::other(format!(
                    "Not enough free space to download {}: {reserved} bytes are required and {available} are available.",
                    reference.name
                ))
                .into());
            }
        }
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&partial)?;
        let mut hasher = Sha256::new();
        let mut total = 0u64;
        let mut buffer = [0u8; 81920];
        loop {
            check_cancelled()?;
            if std::time::Instant::now() > deadline {
                return Err(timed_out());
            }
            let read = response.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            total = total
                .checked_add(read as u64)
                .context("Download size overflow.")?;
            ensure!(
                total <= MAXIMUM_DOWNLOAD_BYTES,
                "The archive exceeded the {MAXIMUM_DOWNLOAD_BYTES} byte download limit."
            );
            output.write_all(&buffer[..read])?;
            hasher.update(&buffer[..read]);
        }
        output.sync_all()?;
        if let Some(pinned) = reference.expected_size {
            ensure!(
                total == pinned,
                "The download of {} has the wrong size: expected {pinned} bytes, received {total}.",
                reference.name
            );
        }
        if let Some(length) = expected {
            ensure!(
                total == length,
                "The download was truncated: expected {length} bytes, received {total}."
            );
        }
        Ok(hex::encode_upper(hasher.finalize()))
    })();
    if result.is_err() {
        let _ = fs::remove_file(partial);
    }
    result
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Reuse,
    Verify,
    Use,
    Download,
}
struct Plan {
    artifact: Artifact,
    target: PathBuf,
    manifest_path: PathBuf,
    reference: Option<ArtifactReference>,
    previous: Option<DownloadManifest>,
    action: Action,
    changed: bool,
}
fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}
fn manifest_matches(manifest: &DownloadManifest, reference: &ArtifactReference) -> bool {
    manifest.version_tag == reference.version_tag && manifest.asset_name == reference.name
}
/// `CreateExistingPlan`: trust comes only from the compiled catalog; a manifest is a record of a
/// previous decision.
fn existing_plan(
    artifact: &Artifact,
    path: PathBuf,
    manifest_path: PathBuf,
    reference: Option<ArtifactReference>,
    previous: Option<DownloadManifest>,
    default: Action,
) -> Result<Plan> {
    ensure!(path.is_file(), "Staged file not found: {}", path.display());
    // `Path.GetFullPath`: no symlink resolution and no `\\?\` prefix on Windows.
    let path = full_path(&path)?;
    let actual = compute_sha256(&path)?;
    let expected = reference
        .as_ref()
        .and_then(|r| r.expected_sha256.as_deref())
        .or_else(|| pinned(artifact.source.as_ref()));
    ensure_hash_matches(&artifact.name, &actual, expected)?;
    let approved = previous.as_ref().is_some_and(|m| {
        reference.as_ref().is_none_or(|r| manifest_matches(m, r))
            && full_path(&m.archive_path).is_ok_and(|archive| same_path(&archive, &path))
            && m.approved_sha256.eq_ignore_ascii_case(&actual)
    });
    let action = if approved {
        Action::Reuse
    } else if expected.is_some() {
        Action::Verify
    } else {
        default
    };
    let changed = previous
        .as_ref()
        .is_some_and(|m| !m.approved_sha256.eq_ignore_ascii_case(&actual));
    Ok(Plan {
        artifact: artifact.clone(),
        target: path,
        manifest_path,
        reference,
        previous,
        action,
        changed,
    })
}
/// `ImportLocalArchiveAsync`: a person's archive is checked against the pin and copied into the
/// artifact folder, so the manifest keeps a confined relative path.
fn import_local_archive(
    artifact: &Artifact,
    local: &Path,
    artifact_root: &Path,
) -> Result<PathBuf> {
    let name = local
        .file_name()
        .filter(|name| !name.to_string_lossy().trim().is_empty())
        .with_context(|| format!("The local archive for {} has no file name.", artifact.name))?;
    let hash = compute_sha256(local)?;
    ensure_hash_matches(&artifact.name, &hash, pinned(artifact.source.as_ref()))?;
    let target = artifact_root.join(name);
    if target.is_file() && compute_sha256(&target)?.eq_ignore_ascii_case(&hash) {
        return Ok(target);
    }
    let mut temporary = target.as_os_str().to_os_string();
    temporary.push(format!(".{}.import", uuid::Uuid::new_v4().simple()));
    let temporary = PathBuf::from(temporary);
    let result = (|| -> Result<()> {
        let mut input = fs::File::open(local)?;
        let mut output = OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temporary)?;
        std::io::copy(&mut input, &mut output)?;
        output.sync_all()?;
        fs::rename(&temporary, &target)?;
        Ok(())
    })();
    if temporary.exists() {
        let _ = fs::remove_file(&temporary);
    }
    result?;
    Ok(target)
}
fn create_plan(
    artifact: &Artifact,
    root: &Path,
    reference: Option<ArtifactReference>,
    local: Option<PathBuf>,
) -> Result<Plan> {
    let artifact_root = root.join(validate_identifier(&artifact.id)?);
    fs::create_dir_all(&artifact_root)?;
    let manifest_path = artifact_root.join("download-manifest.json");
    let previous = read_manifest(&manifest_path);
    if let Some(path) = local {
        ensure!(path.is_file(), "Staged file not found: {}", path.display());
        let imported = import_local_archive(artifact, &path, &artifact_root)?;
        return existing_plan(
            artifact,
            imported,
            manifest_path,
            reference,
            previous,
            Action::Use,
        );
    }
    let Some(reference) = reference else {
        let path = get_cached_archive_path(artifact, root)?.with_context(|| {
            format!(
                "No archive is available for required artifact {}.",
                artifact.name
            )
        })?;
        return existing_plan(
            artifact,
            path,
            manifest_path,
            None,
            previous,
            Action::Verify,
        );
    };
    ensure!(
        !reference.name.trim().is_empty()
            && !reference.name.contains(['/', '\\'])
            && Path::new(&reference.name)
                .file_name()
                .is_some_and(|v| v == reference.name.as_str()),
        "The release asset name for {} is unsafe.",
        artifact.name
    );
    let target = artifact_root.join(&reference.name);
    let mut action = Action::Download;
    let mut changed = false;
    if target.is_file() {
        let actual = compute_sha256(&target)?;
        if reference
            .expected_sha256
            .as_deref()
            .is_some_and(|v| v.eq_ignore_ascii_case(&actual))
        {
            action = Action::Verify;
        } else if reference.expected_sha256.is_none()
            && previous
                .as_ref()
                .is_some_and(|m| manifest_matches(m, &reference))
        {
            action = if previous
                .as_ref()
                .is_some_and(|m| m.approved_sha256.eq_ignore_ascii_case(&actual))
            {
                Action::Reuse
            } else {
                Action::Verify
            };
            changed = previous
                .as_ref()
                .is_some_and(|m| !m.approved_sha256.eq_ignore_ascii_case(&actual));
        }
    }
    Ok(Plan {
        artifact: artifact.clone(),
        target,
        manifest_path,
        reference: Some(reference),
        previous,
        action,
        changed,
    })
}
fn approve_plan(
    plan: &Plan,
    hash: &str,
    approve: &mut dyn FnMut(&UntrustedArtifact) -> Result<bool>,
) -> Result<()> {
    let warning = UntrustedArtifact {
        display_name: plan.artifact.name.clone(),
        source: plan.reference.as_ref().map_or_else(
            || "local/offline archive".into(),
            |r| r.source_description.clone(),
        ),
        release: plan
            .reference
            .as_ref()
            .map_or_else(|| "unknown".into(), |r| r.version_tag.clone()),
        asset: plan.reference.as_ref().map_or_else(
            || {
                plan.target
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            },
            |r| r.name.clone(),
        ),
        sha256: hash.into(),
        bytes_changed: plan.changed
            || plan
                .previous
                .as_ref()
                .is_some_and(|m| !m.approved_sha256.eq_ignore_ascii_case(hash)),
    };
    if !approve(&warning)? {
        return Err(anyhow::Error::new(ApprovalDeclined(format!(
            "Approval was declined for unverified artifact {}.",
            plan.artifact.name
        ))));
    }
    Ok(())
}
/// `EnsureTransportIntegrity`: the bytes must match the digest the source reported.
fn ensure_transport_integrity(plan: &Plan, hash: &str) -> Result<()> {
    if let Some(transport) = plan
        .reference
        .as_ref()
        .and_then(|r| r.transport_sha256.as_deref())
    {
        ensure!(
            transport.eq_ignore_ascii_case(hash),
            "The bytes received for {} do not match the digest reported by the source. The transfer is corrupt.",
            plan.artifact.name
        );
    }
    Ok(())
}
fn execute_plan(
    client: &Client,
    plan: &Plan,
    approve: &mut dyn FnMut(&UntrustedArtifact) -> Result<bool>,
) -> Result<()> {
    if plan.action == Action::Reuse {
        return Ok(());
    }
    let hash = if plan.action == Action::Download {
        let reference = plan
            .reference
            .as_ref()
            .context("A download plan has no remote reference.")?;
        let partial = partial_path(&plan.target);
        let result: Result<String> = (|| {
            let hash = download_to_partial(client, reference, &plan.target)?;
            ensure_hash_matches(
                &plan.artifact.name,
                &hash,
                reference.expected_sha256.as_deref(),
            )?;
            ensure_transport_integrity(plan, &hash)?;
            if reference.expected_sha256.is_none() {
                approve_plan(plan, &hash, approve)?;
            }
            fs::rename(&partial, &plan.target)?;
            Ok(hash)
        })();
        if partial.exists() {
            let _ = fs::remove_file(partial);
        }
        result?
    } else {
        let hash = compute_sha256(&plan.target)?;
        let expected = plan
            .reference
            .as_ref()
            .and_then(|r| r.expected_sha256.as_deref())
            .or_else(|| pinned(plan.artifact.source.as_ref()));
        ensure_hash_matches(&plan.artifact.name, &hash, expected)?;
        if expected.is_none() {
            approve_plan(plan, &hash, approve)?;
        }
        hash
    };
    let folder = plan
        .manifest_path
        .parent()
        .context("The download manifest has no parent directory.")?;
    let archive_path = full_path(&plan.target)?;
    let archive_path = archive_path
        .strip_prefix(full_path(folder)?)
        .map_or_else(|_| archive_path.clone(), Path::to_path_buf);
    let manifest = DownloadManifest {
        version_tag: plan
            .reference
            .as_ref()
            .map_or_else(|| "local".into(), |r| r.version_tag.clone()),
        asset_name: plan.reference.as_ref().map_or_else(
            || {
                plan.target
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            },
            |r| r.name.clone(),
        ),
        archive_path,
        trusted_sha256: pinned(plan.artifact.source.as_ref()).map(str::to_owned),
        approved_sha256: hash,
        updated_at_utc: Utc::now(),
    };
    let mut temporary = tempfile::NamedTempFile::new_in(folder)?;
    serde_json::to_writer_pretty(temporary.as_file_mut(), &manifest)?;
    temporary.as_file_mut().sync_all()?;
    temporary.persist(&plan.manifest_path)?;
    Ok(())
}
/// `EnsurePrivateCacheDirectory`: a manifest records a previous approval, which only means
/// something when no other user can write the folder holding it.
fn ensure_private_cache(download_root: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(download_root)?.permissions().mode();
        if mode & 0o022 != 0 {
            return Err(std::io::Error::other(format!(
                "The download cache {} is writable by other users. Choose a private cache directory before continuing.",
                download_root.display()
            ))
            .into());
        }
    }
    let _ = download_root;
    Ok(())
}
/// The download stage. `local` asks the person for an archive of an artifact (an error means none
/// was given); `approve` confirms bytes with no trusted checksum.
pub fn download(
    artifacts: &[Artifact],
    download_root: &Path,
    local: &mut dyn FnMut(&Artifact, &str) -> Result<PathBuf>,
    approve: &mut dyn FnMut(&UntrustedArtifact) -> Result<bool>,
) -> Result<DownloadResult> {
    fs::create_dir_all(download_root)?;
    ensure_private_cache(download_root)?;
    crate::runtime::info("Resolving artifact releases.");
    let client = http_client()?;
    let mut resolved = Vec::new();
    for artifact in artifacts {
        check_cancelled()?;
        let (reference, error) = if artifact.source.is_some() {
            match resolve_reference(&client, artifact) {
                Ok(r) => (Some(r), None),
                Err(e) => {
                    check_cancelled()?;
                    crate::runtime::warn(&format!(
                        "{} could not be resolved online: {e}",
                        artifact.name
                    ));
                    (None, Some(e.to_string()))
                }
            }
        } else {
            (None, None)
        };
        resolved.push((artifact, reference, error));
    }
    // Artifacts the person was already asked about are not asked about again.
    let mut prompted = std::collections::HashSet::new();
    let mut ask =
        |artifact: &Artifact, message: &str, prompted: &mut std::collections::HashSet<String>| {
            if !prompted.insert(artifact.id.to_ascii_lowercase()) {
                return None;
            }
            local(artifact, message).ok()
        };
    let mut plans = Vec::new();
    for (artifact, reference, error) in resolved {
        let mut override_path = artifact.local_archive.clone();
        if override_path.is_none()
            && reference.is_none()
            && get_cached_archive_path(artifact, download_root)?.is_none()
        {
            let message = error
                .as_deref()
                .unwrap_or("No remote source is configured.");
            override_path = ask(artifact, message, &mut prompted);
        }
        let had_override = override_path.is_some();
        match create_plan(artifact, download_root, reference.clone(), override_path) {
            Ok(plan) => plans.push(plan),
            Err(failure) if recoverable(&failure) && !had_override => {
                crate::runtime::warn(&format!(
                    "{} could not be prepared from the configured sources: {failure}",
                    artifact.name
                ));
                let Some(path) = ask(artifact, &failure.to_string(), &mut prompted) else {
                    return Err(failure);
                };
                plans.push(create_plan(artifact, download_root, reference, Some(path))?);
            }
            Err(failure) => return Err(failure),
        }
    }
    let mut count = 0;
    for plan in plans.iter_mut() {
        check_cancelled()?;
        let counted = plan.action == Action::Download;
        if counted {
            count += 1;
            crate::runtime::info(&format!("Downloading {}.", plan.artifact.name));
        }
        if let Err(failure) = execute_plan(&client, plan, approve) {
            if !recoverable(&failure) || plan.artifact.local_archive.is_some() {
                return Err(failure);
            }
            crate::runtime::warn(&format!("{} failed: {failure}", plan.artifact.name));
            let artifact = plan.artifact.clone();
            let Some(path) = ask(&artifact, &failure.to_string(), &mut prompted) else {
                return Err(failure);
            };
            let fallback =
                create_plan(&artifact, download_root, plan.reference.clone(), Some(path))?;
            if counted {
                count -= 1;
            }
            *plan = fallback;
            execute_plan(&client, plan, approve)?;
        }
    }
    Ok(DownloadResult {
        downloaded_count: count,
        artifacts: plans.into_iter().map(|p| (p.artifact, p.target)).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Priority;
    fn artifact(path: Option<PathBuf>) -> Artifact {
        Artifact {
            id: "artifact".into(),
            name: "Artifact".into(),
            description: String::new(),
            destination: String::new(),
            source: None,
            operations: vec![],
            priority: Priority::Homebrew,
            local_archive: path,
            layout: None,
        }
    }
    #[test]
    fn checksum_and_digest_policy() {
        let hash = "0123456789ABCDEF".repeat(4);
        assert_eq!(
            parse_digest(Some(&format!("SHA256:{}", hash.to_lowercase()))),
            Some(hash)
        );
        assert_eq!(parse_digest(Some("sha256:no")), None);
        assert!(validate_pinned_hash(Some("bad"), "Artifact").is_err());
        assert!(ensure_hash_matches("A", &"A".repeat(64), Some(&"B".repeat(64))).is_err());
    }
    #[test]
    fn asset_match_is_simple_and_requires_one() {
        let a = Asset {
            name: "release[1].ZIP".into(),
            browser_download_url: String::new(),
            size: 1,
            digest: None,
        };
        assert!(select_asset(std::slice::from_ref(&a), "release[1].zip", "A").is_ok());
        assert!(select_asset(&[a.clone(), a], "*.zip", "A").is_err());
    }
    #[test]
    fn checksumless_cache_reapproves_changed_bytes() -> Result<()> {
        let t = tempfile::tempdir()?;
        let local = t.path().join("local.zip");
        fs::write(&local, "first")?;
        let cache = t.path().join("cache");
        let a = artifact(Some(local.clone()));
        let mut warnings = Vec::new();
        let mut approval = |w: &UntrustedArtifact| {
            warnings.push(w.clone());
            Ok(true)
        };
        let mut missing = |_: &Artifact, _: &str| bail!("Unexpected prompt");
        download(
            std::slice::from_ref(&a),
            &cache,
            &mut missing,
            &mut approval,
        )?;
        download(
            std::slice::from_ref(&a),
            &cache,
            &mut missing,
            &mut approval,
        )?;
        fs::write(local, "changed")?;
        download(&[a], &cache, &mut missing, &mut approval)?;
        assert_eq!(warnings.len(), 2);
        assert!(!warnings[0].bytes_changed);
        assert!(warnings[1].bytes_changed);
        let manifest = fs::read_to_string(cache.join("artifact/download-manifest.json"))?;
        assert!(manifest.contains("\"ApprovedSHA256\""));
        Ok(())
    }
    #[test]
    fn corrupt_manifest_recovers_one_archive() -> Result<()> {
        let t = tempfile::tempdir()?;
        let root = t.path().join("artifact");
        fs::create_dir(&root)?;
        fs::write(root.join("download-manifest.json"), "{bad")?;
        fs::write(root.join("file.zip"), "bytes")?;
        assert_eq!(
            get_cached_archive_path(&artifact(None), t.path())?,
            Some(root.join("file.zip"))
        );
        Ok(())
    }
    fn server(
        payload: &'static [u8],
        length: usize,
    ) -> Result<(String, std::thread::JoinHandle<()>)> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let url = format!("http://{}/asset", listener.local_addr()?);
        let task = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            let mut b = [0; 4096];
            let _ = socket.read(&mut b);
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            socket.write_all(payload).unwrap();
        });
        Ok((url, task))
    }
    #[test]
    fn streaming_download_and_truncation_keep_target() -> Result<()> {
        for valid in [true, false] {
            let t = tempfile::tempdir()?;
            let target = t.path().join("asset.zip");
            fs::write(&target, "known-good")?;
            let (url, task) = server(b"payload", if valid { 7 } else { 80 })?;
            let r = ArtifactReference {
                version_tag: "v1".into(),
                name: "a".into(),
                download_url: url,
                expected_sha256: None,
                source_description: "test".into(),
                content_length: None,
                transport_sha256: None,
                expected_size: None,
            };
            let result = download_to_partial(&http_client()?, &r, &target);
            task.join().unwrap();
            assert_eq!(fs::read(&target)?, b"known-good");
            if valid {
                assert_eq!(result?, hex::encode_upper(Sha256::digest(b"payload")));
                assert_eq!(fs::read(partial_path(&target))?, b"payload");
            } else {
                assert!(result.is_err());
                assert!(!partial_path(&target).exists());
            }
        }
        Ok(())
    }
    #[test]
    fn simple_glob_matches_dotnet_utf16_and_invariant_casing() {
        assert!(!simple_match("?", "😀"));
        assert!(simple_match("??", "😀"));
        assert!(!simple_match("SS", "ß"));
        assert!(!simple_match("I", "ı"));
        assert!(simple_match("S", "ſ"));
        assert!(!simple_match("𐐀", "𐐨"));
        assert!(!simple_match("[ab]", "a"));
        assert!(simple_match("[ab]", "[ab]"));
    }
    #[test]
    fn release_policy_keeps_first_tie_and_excludes_drafts() -> Result<()> {
        let date = "2026-01-01T00:00:00Z".parse::<DateTime<Utc>>()?;
        let make = |name: &str, prerelease, draft| Release {
            tag_name: name.into(),
            prerelease,
            draft,
            created_at: date,
            published_at: None,
            assets: vec![],
        };
        let releases = vec![
            make("first", false, false),
            make("tie", false, false),
            make("draft", false, true),
        ];
        assert_eq!(
            select_release(&releases, ReleasePolicy::LatestStable, None, "o", "r")?.tag_name,
            "first"
        );
        assert_eq!(
            select_release(&releases, ReleasePolicy::ExactTag, Some("tie"), "o", "r")?.tag_name,
            "tie"
        );
        assert!(
            select_release(&releases, ReleasePolicy::ExactTag, Some("draft"), "o", "r").is_err()
        );
        let releases = vec![make("preview", true, false)];
        assert!(select_release(&releases, ReleasePolicy::LatestStable, None, "o", "r").is_err());
        assert_eq!(
            select_release(
                &releases,
                ReleasePolicy::LatestIncludingPrerelease,
                None,
                "o",
                "r"
            )?
            .tag_name,
            "preview"
        );
        Ok(())
    }
}
