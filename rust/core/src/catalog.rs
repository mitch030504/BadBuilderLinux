//! The built-in artifacts of the reference `ArtifactCatalog` (v2.5.0): every download pinned to an
//! exact release, its SHA-256 and its size.
use crate::models::{
    Artifact, Bootstrap, Exploit, Homebrew, Layout, Operation, OperationKind, Priority,
    ReleasePolicy, Source,
};

fn release(owner: &str, repo: &str, pattern: &str, tag: &str, sha256: &str, size: u64) -> Source {
    Source::GitHub {
        owner: owner.into(),
        repo: repo.into(),
        pattern: pattern.into(),
        policy: ReleasePolicy::ExactTag,
        tag: Some(tag.into()),
        sha256: Some(sha256.into()),
        expected_size: Some(size),
    }
}
fn operation(kind: OperationKind, destination: &str, source: Option<&str>) -> Operation {
    Operation {
        kind,
        destination: destination.into(),
        source: source.map(Into::into),
        contents: None,
        allowed_overwrite: Vec::new(),
        optional_overwrite: Vec::new(),
    }
}
fn copy(destination: &str, source: &str) -> Operation {
    operation(OperationKind::CopyDirectory, destination, Some(source))
}
fn optional_overwrite(mut operation: Operation, paths: &[&str]) -> Operation {
    operation.optional_overwrite = paths.iter().map(|path| (*path).into()).collect();
    operation
}
fn layout(paths: &[&str]) -> Option<Layout> {
    Some(Layout {
        required_paths: paths.iter().map(|path| (*path).into()).collect(),
        single_top_level: false,
    })
}
fn single_top_level() -> Option<Layout> {
    Some(Layout {
        required_paths: Vec::new(),
        single_top_level: true,
    })
}
#[expect(
    clippy::too_many_arguments,
    reason = "mirrors the reference's ArtifactDefinition record"
)]
fn artifact(
    id: &str,
    name: &str,
    description: &str,
    destination: &str,
    source: Source,
    operations: Vec<Operation>,
    priority: Priority,
    layout: Option<Layout>,
) -> Artifact {
    Artifact {
        id: id.into(),
        name: name.into(),
        description: description.into(),
        destination: destination.into(),
        source: Some(source),
        operations,
        priority,
        local_archive: None,
        layout,
    }
}

/// In the reference's dictionary order.
pub fn exploits() -> Vec<(Exploit, Artifact)> {
    vec![
        (
            Exploit::PeerPressure,
            artifact(
                "exploit-peerpressure",
                "Peer Pressure",
                "Persistent softmod installer; requires an HDD and a supported console (not Corona/Winchester)",
                "exploit",
                release(
                    "grimdoomer",
                    "Xbox360PeerPressure",
                    "SoftmodInstaller.zip",
                    "v1.0.477",
                    "7C7D42C301E72145B9D1F0A0E23FF164FDEFBBE780C2019A3CE7465E963B1827",
                    4_978_547,
                ),
                vec![copy(".", ".")],
                Priority::Exploit,
                layout(&[
                    "BadUpdatePayload/default.xex",
                    "BadUpdatePayload/BadUpdateExploit-2ndStage.bin",
                    "BadUpdatePayload/BadUpdateExploit-3rdStage.bin",
                    "BadUpdatePayload/BadUpdateExploit-4thStage.bin",
                    "BadUpdatePayload/BadUpdateExploit-Data.bin",
                    "BadUpdatePayload/SoftmodData.zip",
                    "BadUpdatePayload/bootanim.xex",
                    "BadUpdatePayload/update_data.bin",
                    "BadUpdatePayload/xke_update.bin",
                    "BadUpdatePayload/SoftmodExtras/SoftmodExtras.ini",
                    "BadUpdatePayload/SoftmodExtras/Xell/boot.ini",
                    "BadUpdatePayload/SoftmodExtras/Xell/xell-2f.bin",
                    "Content/0000000000000000/5841122D/00000001/DaTArrest_Xbox360BadUpdate",
                ]),
            ),
        ),
        (
            Exploit::ABadAvatar,
            artifact(
                "exploit-abadavatar",
                "ABadAvatar",
                "A variant of the exploit targeting the Xbox 360 profile avatar system",
                "exploit",
                release(
                    "shutterbug2000",
                    "ABadAvatar",
                    "ABadAvatar-publicbeta*.zip",
                    "vPB1.0",
                    "036718C53E76C8845E9459FC414B5E74B9A6F45A31E7ECF7DE561D84BAB51D66",
                    204_279,
                ),
                vec![copy(".", ".")],
                Priority::Exploit,
                layout(&["BadUpdatePayload"]),
            ),
        ),
        (
            Exploit::ABadAvatar13Beta,
            artifact(
                "exploit-abadavatar-1-3-beta",
                "ABadAvatar 1.3 Beta",
                "ABadAvatar rebased on BadUpdate 1.3 for much faster and more reliable execution; still beta",
                "exploit",
                release(
                    "bibarub",
                    "Xbox360BadUpdate",
                    "ABadAvatar_v1.3-beta.zip",
                    "avatar-v1.3-beta",
                    "A94E0948A5F10AA288BA3A5909B55F90AE56C3CFA628B9D429E178737A0F1E35",
                    287_282,
                ),
                vec![copy(".", ".")],
                Priority::Exploit,
                layout(&["BadUpdatePayload", "Content"]),
            ),
        ),
        (
            Exploit::BadUpdate,
            artifact(
                "exploit-badupdate",
                "BadUpdate",
                "The original exploit utilizing savedata exploits in games like Rock Band Blitz",
                "exploit",
                release(
                    "grimdoomer",
                    "Xbox360BadUpdate",
                    "Xbox360BadUpdate-Retail-USB-*.zip",
                    "BadUpdate-v1.3",
                    "CFD56BCA11EC94BBB132A29633EEEA82C0F02C016A83F9A8E6C9DF2714DFE003",
                    27_996_626,
                ),
                vec![copy(".", "Rock Band Blitz")],
                Priority::Exploit,
                layout(&["Rock Band Blitz"]),
            ),
        ),
    ]
}

/// In the reference's dictionary order.
pub fn bootstraps() -> Vec<(Bootstrap, Artifact)> {
    vec![
        (
            Bootstrap::XeUnshackle,
            artifact(
                "bootstrap-xeunshackle",
                "XeUnshackle",
                "Full payload with Dashlaunch, plugin support, and higher game compatibility",
                "bootstrap",
                release(
                    "Byrom90",
                    "XeUnshackle",
                    "XeUnshackle-BETA-*.zip",
                    "v1.03",
                    "DFC8CBC8ED2DDB6D2F453A52ADE2079D5F0D804BBD9A4635DE00BCBD236F792C",
                    4_062_601,
                ),
                vec![optional_overwrite(
                    copy(".", "<SUBFOLDER>/."),
                    &["BadUpdatePayload/default.xex"],
                )],
                Priority::Bootstrap,
                single_top_level(),
            ),
        ),
        (
            Bootstrap::XeUnshackleMax,
            artifact(
                "bootstrap-xeunshackle-max",
                "XeUnshackle Max",
                "XeUnshackle fork with auto-start, key masking and configurable boot video (beta)",
                "bootstrap",
                release(
                    "klofi",
                    "XeUnshackle-Max",
                    "XeUnshackle-Max-v1.0.0.zip",
                    "v1.0.0",
                    "838CF16450790601158265C22C84D90C1F9FFFF7BA07854B9781722DBA2328E4",
                    4_012_667,
                ),
                // Network-access plugins included in the ZIP are not installed automatically.
                vec![
                    optional_overwrite(
                        copy("BadUpdatePayload", "<SUBFOLDER>/BadUpdatePayload"),
                        &["BadUpdatePayload/default.xex"],
                    ),
                    operation(
                        OperationKind::CopyFile,
                        "launch.ini",
                        Some("<SUBFOLDER>/launch.ini"),
                    ),
                ],
                Priority::Bootstrap,
                single_top_level(),
            ),
        ),
        (
            Bootstrap::FreeMyXe,
            artifact(
                "bootstrap-freemyxe",
                "FreeMyXe",
                "Lightweight payload designed to apply essential patches for launching homebrew, XeLL, and LibXenon",
                "bootstrap",
                release(
                    "FreeMyXe",
                    "FreeMyXe",
                    "FreeMyXe-*.zip",
                    "1.2.1",
                    "AB6688AD7BFB286A2E202C060561A6202038E936BACEF2DB8BEF7B99BC4A2A6C",
                    263_909,
                ),
                vec![
                    copy("BadUpdatePayload", "."),
                    optional_overwrite(
                        operation(
                            OperationKind::RenameFile,
                            "BadUpdatePayload/default.xex",
                            Some("BadUpdatePayload/FreeMyXe.xex"),
                        ),
                        &["BadUpdatePayload/default.xex"],
                    ),
                ],
                Priority::Bootstrap,
                layout(&["FreeMyXe.xex"]),
            ),
        ),
    ]
}

pub fn homebrew() -> Vec<Homebrew> {
    vec![
        Homebrew {
            artifact: artifact(
                "homebrew-aurora",
                "Aurora",
                "Featured dashboard replacement with plugin support.",
                "homebrew/aurora",
                release(
                    "Pdawg-bytes",
                    "BadBuilder",
                    "Aurora.rar",
                    "v0.10a",
                    "0C7C765C3A5B938CFC64C71BEDA276A17D109B88DF2A88E3F91EB1E74B7E46A0",
                    22_647_806,
                ),
                vec![copy("Apps/Aurora", ".")],
                Priority::Homebrew,
                layout(&["."]),
            ),
            entry_point: Some("Aurora.xex".into()),
        },
        Homebrew {
            artifact: artifact(
                "homebrew-xexmenu",
                "XeXMenu",
                "Simple launcher and file manager.",
                "homebrew/xexmenu",
                release(
                    "Pdawg-bytes",
                    "BadBuilder",
                    "MenuData.7z",
                    "v0.10a",
                    "2684EEA2CF2B8BA7A37DBF039440482AB36093CB950B4A99A9D7B942EE8FC6D4",
                    109_169_994,
                ),
                vec![copy(".", ".")],
                Priority::Homebrew,
                layout(&["."]),
            ),
            entry_point: None,
        },
        Homebrew {
            artifact: artifact(
                "homebrew-simple360nandflasher",
                "Simple 360 NAND Flasher",
                "NAND flashing utility kept available for maintenance scenarios.",
                "homebrew/simple360nandflasher",
                release(
                    "Pdawg-bytes",
                    "BadBuilder",
                    "Flasher.7z",
                    "v0.10a",
                    "0241219BF2D06871842B23F3AF6DB150658361656DFC53342B631BAFAB06FE1D",
                    1_069_864,
                ),
                vec![copy(
                    "Apps/Simple 360 NAND Flasher",
                    "Simple 360 NAND Flasher",
                )],
                Priority::Homebrew,
                layout(&["Simple 360 NAND Flasher"]),
            ),
            entry_point: Some("Default.xex".into()),
        },
    ]
}

fn game_data() -> Artifact {
    artifact(
        "badupdate-gamedata",
        "Rock Band Blitz",
        "Game data required by the BadUpdate package.",
        "",
        release(
            "Pdawg-bytes",
            "BadBuilder",
            "GameData.zip",
            "v0.10a",
            "2FBB57F09D73298FF9DF03A47367BE0CFB007431F1B8A627FC04F0EBC17CD559",
            286_678_579,
        ),
        vec![copy(".", ".")],
        Priority::RockBandBlitz,
        layout(&["."]),
    )
}
fn dashboard_update() -> Artifact {
    artifact(
        "dashboard-update",
        "Dashboard Update",
        "The official Xbox 360 dashboard update package.",
        "",
        Source::Direct {
            url: "https://download.microsoft.com/download/8/f/4/8f456817-e264-4207-9b95-6efc990fee98/SystemUpdate_17559_USB.zip".into(),
            sha256: Some("38885A3AB6B9854FB4FA31D5DDF21A4FDDFD4CFB25E219060CFB0C2FB31F208F".into()),
            expected_size: Some(115_992_188),
        },
        vec![copy(".", ".")],
        Priority::DashboardUpdate,
        layout(&["$SystemUpdate"]),
    )
}

pub fn all_artifacts() -> Vec<Artifact> {
    exploits()
        .into_iter()
        .map(|(_, artifact)| artifact)
        .chain(bootstraps().into_iter().map(|(_, artifact)| artifact))
        .chain(homebrew().into_iter().map(|item| item.artifact))
        .chain([game_data(), dashboard_update()])
        .collect()
}

/// `ArtifactCatalog.GetSelectedArtifacts`: the dashboard update alone; for Peer Pressure the game
/// data, the installer and the homebrew extras; otherwise exploit, bootstrap, game data for
/// BadUpdate and homebrew; ordered by priority.
pub fn selected_artifacts(
    exploit: Exploit,
    bootstrap: Bootstrap,
    homebrew: &[Homebrew],
    firmware: bool,
) -> Vec<Artifact> {
    let mut selected = Vec::new();
    let find_exploit = |wanted: Exploit| {
        exploits()
            .into_iter()
            .find(|(key, _)| *key == wanted)
            .map(|(_, artifact)| artifact)
    };
    if firmware {
        selected.push(dashboard_update());
    } else if exploit == Exploit::PeerPressure {
        selected.push(game_data());
        selected.extend(find_exploit(Exploit::PeerPressure));
        selected.extend(homebrew.iter().map(|item| item.artifact.clone()));
    } else {
        selected.extend(find_exploit(exploit));
        selected.extend(
            bootstraps()
                .into_iter()
                .filter(|(key, _)| *key == bootstrap)
                .map(|(_, artifact)| artifact),
        );
        if exploit == Exploit::BadUpdate {
            selected.push(game_data());
        }
        selected.extend(homebrew.iter().map(|item| item.artifact.clone()));
    }
    selected.sort_by_key(|artifact| artifact.priority);
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_pins_every_download_and_lists_all_packages() {
        let artifacts = all_artifacts();
        assert_eq!(artifacts.len(), 12);
        for artifact in &artifacts {
            assert!(
                matches!(
                    &artifact.source,
                    Some(
                        Source::GitHub {
                            sha256: Some(_),
                            expected_size: Some(_),
                            policy: ReleasePolicy::ExactTag,
                            ..
                        } | Source::Direct {
                            sha256: Some(_),
                            expected_size: Some(_),
                            ..
                        }
                    )
                ),
                "{} is not pinned",
                artifact.id
            );
        }
        assert_eq!(
            homebrew()
                .iter()
                .map(|item| item.artifact.name.as_str())
                .collect::<Vec<_>>(),
            ["Aurora", "XeXMenu", "Simple 360 NAND Flasher"]
        );
    }
    #[test]
    fn selection_covers_badupdate_peer_pressure_and_firmware() {
        let ids = |selected: Vec<Artifact>| {
            selected
                .into_iter()
                .map(|artifact| artifact.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(selected_artifacts(
                Exploit::BadUpdate,
                Bootstrap::XeUnshackleMax,
                &homebrew(),
                false
            )),
            [
                "badupdate-gamedata",
                "exploit-badupdate",
                "bootstrap-xeunshackle-max",
                "homebrew-aurora",
                "homebrew-xexmenu",
                "homebrew-simple360nandflasher"
            ]
        );
        assert_eq!(
            ids(selected_artifacts(
                Exploit::PeerPressure,
                Bootstrap::FreeMyXe,
                &homebrew()[..1],
                false
            )),
            [
                "badupdate-gamedata",
                "exploit-peerpressure",
                "homebrew-aurora"
            ]
        );
        assert_eq!(
            ids(selected_artifacts(
                Exploit::ABadAvatar13Beta,
                Bootstrap::FreeMyXe,
                &homebrew(),
                true
            )),
            ["dashboard-update"]
        );
    }
}
