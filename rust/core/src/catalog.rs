use crate::models::{
    Artifact, Bootstrap, Exploit, Homebrew, Layout, Operation, OperationKind, Priority,
    ReleasePolicy, Source,
};

fn github(owner: &str, repo: &str, pattern: &str) -> Source {
    Source::GitHub {
        owner: owner.into(),
        repo: repo.into(),
        pattern: pattern.into(),
        policy: ReleasePolicy::LatestStable,
        tag: None,
        sha256: None,
    }
}
fn pinned_release(owner: &str, repo: &str, pattern: &str, tag: &str) -> Source {
    Source::GitHub {
        owner: owner.into(),
        repo: repo.into(),
        pattern: pattern.into(),
        policy: ReleasePolicy::ExactTag,
        tag: Some(tag.into()),
        sha256: None,
    }
}
fn copy(destination: &str, source: &str) -> Operation {
    Operation {
        kind: OperationKind::CopyDirectory,
        destination: destination.into(),
        source: Some(source.into()),
        contents: None,
        allowed_overwrite: Vec::new(),
    }
}
fn layout(paths: &[&str]) -> Option<Layout> {
    Some(Layout {
        required_paths: paths.iter().map(|path| (*path).into()).collect(),
        single_top_level: false,
    })
}
fn artifact(
    id: &str,
    name: &str,
    description: &str,
    destination: &str,
    source: Source,
    operations: Vec<Operation>,
    priority: Priority,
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
        layout: None,
    }
}

pub fn exploits() -> Vec<(Exploit, Artifact)> {
    let mut avatar_source = github("shutterbug2000", "ABadAvatar", "ABadAvatar-publicbeta*.zip");
    if let Source::GitHub { policy, .. } = &mut avatar_source {
        *policy = ReleasePolicy::LatestIncludingPrerelease;
    }
    let mut avatar = artifact(
        "exploit-abadavatar",
        "ABadAvatar",
        "A variant of the exploit targeting the Xbox 360 profile avatar system",
        "exploit",
        avatar_source,
        vec![copy(".", ".")],
        Priority::Exploit,
    );
    avatar.layout = layout(&["BadUpdatePayload"]);
    let mut beta_source = pinned_release(
        "bibarub",
        "Xbox360BadUpdate",
        "ABadAvatar_v1.3-beta.zip",
        "avatar-v1.3-beta",
    );
    if let Source::GitHub { sha256, .. } = &mut beta_source {
        *sha256 = Some("A94E0948A5F10AA288BA3A5909B55F90AE56C3CFA628B9D429E178737A0F1E35".into());
    }
    let mut beta = artifact(
        "exploit-abadavatar-1-3-beta",
        "ABadAvatar 1.3 Beta",
        "ABadAvatar rebased on BadUpdate 1.3 for much faster and more reliable execution; still beta",
        "exploit",
        beta_source,
        vec![copy(".", ".")],
        Priority::Exploit,
    );
    beta.layout = layout(&["BadUpdatePayload", "Content"]);
    let mut badupdate = artifact(
        "exploit-badupdate",
        "BadUpdate",
        "The original exploit utilizing savedata exploits in games like Rock Band Blitz",
        "exploit",
        github(
            "grimdoomer",
            "Xbox360BadUpdate",
            "Xbox360BadUpdate-Retail-USB-*.zip",
        ),
        vec![copy(".", "Rock Band Blitz")],
        Priority::Exploit,
    );
    badupdate.layout = layout(&["Rock Band Blitz"]);
    vec![
        (Exploit::ABadAvatar, avatar),
        (Exploit::ABadAvatar13Beta, beta),
        (Exploit::BadUpdate, badupdate),
    ]
}

pub fn bootstraps() -> Vec<(Bootstrap, Artifact)> {
    let mut xe_operation = copy(".", "<SUBFOLDER>/.");
    xe_operation
        .allowed_overwrite
        .push("BadUpdatePayload/default.xex".into());
    let mut xe = artifact(
        "bootstrap-xeunshackle",
        "XeUnshackle",
        "Full payload with Dashlaunch, plugin support, and higher game compatibility",
        "bootstrap",
        github("Byrom90", "XeUnshackle", "XeUnshackle-BETA-*.zip"),
        vec![xe_operation],
        Priority::Bootstrap,
    );
    xe.layout = Some(Layout {
        required_paths: Vec::new(),
        single_top_level: true,
    });
    let rename = Operation {
        kind: OperationKind::RenameFile,
        destination: "BadUpdatePayload/default.xex".into(),
        source: Some("BadUpdatePayload/FreeMyXe.xex".into()),
        contents: None,
        allowed_overwrite: vec!["BadUpdatePayload/default.xex".into()],
    };
    let mut free = artifact(
        "bootstrap-freemyxe",
        "FreeMyXe",
        "Lightweight payload designed to apply essential patches for launching homebrew, XeLL, and LibXenon",
        "bootstrap",
        github("FreeMyXe", "FreeMyXe", "FreeMyXe-*.zip"),
        vec![copy("BadUpdatePayload", "."), rename],
        Priority::Bootstrap,
    );
    free.layout = layout(&["FreeMyXe.xex"]);
    vec![(Bootstrap::XeUnshackle, xe), (Bootstrap::FreeMyXe, free)]
}

pub fn homebrew() -> Vec<Homebrew> {
    let mut aurora = artifact(
        "homebrew-aurora",
        "Aurora",
        "Featured dashboard replacement with plugin support.",
        "homebrew/aurora",
        pinned_release("Pdawg-bytes", "BadBuilder", "Aurora.rar", "v0.10a"),
        vec![copy("Apps/Aurora", ".")],
        Priority::Homebrew,
    );
    aurora.layout = layout(&["."]);
    let mut menu = artifact(
        "homebrew-xexmenu",
        "XeXMenu",
        "Simple launcher and file manager.",
        "homebrew/xexmenu",
        pinned_release("Pdawg-bytes", "BadBuilder", "MenuData.7z", "v0.10a"),
        vec![copy(".", ".")],
        Priority::Homebrew,
    );
    menu.layout = layout(&["."]);
    let mut flasher = artifact(
        "homebrew-simple360nandflasher",
        "Simple 360 NAND Flasher",
        "NAND flashing utility kept available for maintenance scenarios.",
        "homebrew/simple360nandflasher",
        pinned_release("Pdawg-bytes", "BadBuilder", "Flasher.7z", "v0.10a"),
        vec![copy(
            "Apps/Simple 360 NAND Flasher",
            "Simple 360 NAND Flasher",
        )],
        Priority::Homebrew,
    );
    flasher.layout = layout(&["Simple 360 NAND Flasher"]);
    vec![
        Homebrew {
            artifact: aurora,
            entry_point: Some("Aurora.xex".into()),
        },
        Homebrew {
            artifact: menu,
            entry_point: None,
        },
        Homebrew {
            artifact: flasher,
            entry_point: Some("Default.xex".into()),
        },
    ]
}

fn game_data() -> Artifact {
    let mut game = artifact(
        "badupdate-gamedata",
        "Rock Band Blitz",
        "Game data required by the BadUpdate package.",
        "",
        pinned_release("Pdawg-bytes", "BadBuilder", "GameData.zip", "v0.10a"),
        vec![copy(".", ".")],
        Priority::RockBandBlitz,
    );
    game.layout = layout(&["."]);
    game
}
fn dashboard_update() -> Artifact {
    let mut dashboard = artifact("dashboard-update", "Dashboard Update", "The official Xbox 360 dashboard update package.", "", Source::Direct { url: "https://download.microsoft.com/download/8/f/4/8f456817-e264-4207-9b95-6efc990fee98/SystemUpdate_17559_USB.zip".into(), sha256: None }, vec![copy(".", ".")], Priority::DashboardUpdate);
    dashboard.layout = layout(&["$SystemUpdate"]);
    dashboard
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

pub fn selected_artifacts(
    exploit: Exploit,
    bootstrap: Bootstrap,
    homebrew: &[Homebrew],
    firmware: bool,
) -> Vec<Artifact> {
    if firmware {
        return vec![dashboard_update()];
    }
    let mut selected: Vec<Artifact> = exploits()
        .into_iter()
        .filter(|(key, _)| *key == exploit)
        .map(|(_, artifact)| artifact)
        .chain(
            bootstraps()
                .into_iter()
                .filter(|(key, _)| *key == bootstrap)
                .map(|(_, artifact)| artifact),
        )
        .collect();
    if exploit == Exploit::BadUpdate {
        selected.push(game_data());
    }
    selected.extend(homebrew.iter().map(|item| item.artifact.clone()));
    selected.sort_by_key(|artifact| artifact.priority);
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn catalog_retains_pinned_beta_and_all_default_packages() {
        let artifacts = all_artifacts();
        assert_eq!(artifacts.len(), 10);
        let beta = &exploits()[1].1;
        assert!(
            matches!(&beta.source, Some(Source::GitHub { owner, policy: ReleasePolicy::ExactTag, tag: Some(tag), sha256: Some(hash), .. }) if owner == "bibarub" && tag == "avatar-v1.3-beta" && hash == "A94E0948A5F10AA288BA3A5909B55F90AE56C3CFA628B9D429E178737A0F1E35")
        );
        assert_eq!(
            homebrew()
                .iter()
                .map(|item| item.artifact.name.as_str())
                .collect::<Vec<_>>(),
            ["Aurora", "XeXMenu", "Simple 360 NAND Flasher"]
        );
    }
    #[test]
    fn selection_orders_game_before_exploit_and_firmware_replaces_everything() {
        let selected = selected_artifacts(
            Exploit::BadUpdate,
            Bootstrap::XeUnshackle,
            &homebrew(),
            false,
        );
        assert_eq!(
            selected
                .iter()
                .map(|artifact| artifact.id.as_str())
                .collect::<Vec<_>>(),
            [
                "badupdate-gamedata",
                "exploit-badupdate",
                "bootstrap-xeunshackle",
                "homebrew-aurora",
                "homebrew-xexmenu",
                "homebrew-simple360nandflasher"
            ]
        );
        let selected = selected_artifacts(
            Exploit::ABadAvatar13Beta,
            Bootstrap::FreeMyXe,
            &homebrew(),
            true,
        );
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].id, "dashboard-update");
        assert_eq!(
            selected[0]
                .layout
                .as_ref()
                .map(|layout| layout.required_paths.as_slice()),
            Some(["$SystemUpdate".into()].as_slice())
        );
    }
}
