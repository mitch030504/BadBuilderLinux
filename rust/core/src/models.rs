use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReleasePolicy {
    LatestStable,
    LatestIncludingPrerelease,
    ExactTag,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Source {
    GitHub {
        owner: String,
        repo: String,
        pattern: String,
        policy: ReleasePolicy,
        tag: Option<String>,
        sha256: Option<String>,
        expected_size: Option<u64>,
    },
    Direct {
        url: String,
        sha256: Option<String>,
        expected_size: Option<u64>,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Priority {
    DashboardUpdate,
    RockBandBlitz,
    Exploit,
    Bootstrap,
    Homebrew,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum OperationKind {
    CopyDirectory,
    CopyFile,
    WriteFile,
    RenameFile,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Operation {
    pub kind: OperationKind,
    pub destination: String,
    pub source: Option<String>,
    pub contents: Option<String>,
    pub allowed_overwrite: Vec<String>,
    /// Paths this operation may overwrite when an earlier artifact produced them; unlike
    /// `allowed_overwrite`, no overwrite is required.
    pub optional_overwrite: Vec<String>,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Layout {
    pub required_paths: Vec<String>,
    pub single_top_level: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub id: String,
    pub name: String,
    pub description: String,
    pub destination: String,
    pub source: Option<Source>,
    pub operations: Vec<Operation>,
    pub priority: Priority,
    pub local_archive: Option<PathBuf>,
    pub layout: Option<Layout>,
}
#[derive(Debug, Clone)]
pub struct Homebrew {
    pub artifact: Artifact,
    pub entry_point: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exploit {
    ABadAvatar,
    ABadAvatar13Beta,
    BadUpdate,
    PeerPressure,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bootstrap {
    XeUnshackle,
    XeUnshackleMax,
    FreeMyXe,
}

impl Bootstrap {
    /// `BootstrapCapabilities.SupportsDefaultHomebrewLaunch`.
    pub fn supports_default_homebrew_launch(self) -> bool {
        matches!(self, Self::XeUnshackle | Self::XeUnshackleMax)
    }
}
