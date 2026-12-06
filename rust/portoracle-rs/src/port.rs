//! Characterization boundary backed by the same Rust core used by the standalone app.
#![forbid(unsafe_code)]

pub use badbuilder_core as core;

use badbuilder_core::{
    archive, catalog, disks, download, install, launch_ini,
    models::{
        Artifact, Bootstrap, Exploit, Homebrew, Layout, Operation, OperationKind, Priority,
        ReleasePolicy, Source,
    },
    paths, peer_pressure,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};

/// Earlier contents of the stick: the formatter keeps some of them and reads its geometry from them.
const PREFILL_BYTES: usize = 128 * 1024;

fn text(value: &str) -> String {
    text_units(value.encode_utf16())
}
fn text_units(units: impl IntoIterator<Item = u16>) -> String {
    let bytes: Vec<u8> = units.into_iter().flat_map(u16::to_le_bytes).collect();
    format!("text:{}", hex::encode_upper(bytes))
}
fn optional_text(value: Option<String>) -> String {
    value.as_deref().map_or_else(|| "null".into(), text)
}
fn error(name: &str) -> String {
    format!("error:{name}")
}
fn optional<'a>(root: &'a Value, name: &str) -> Option<&'a str> {
    root.get(name).and_then(Value::as_str)
}
fn string<'a>(root: &'a Value, name: &str) -> &'a str {
    optional(root, name).unwrap_or_default()
}
fn strings(root: &Value, name: &str) -> Vec<String> {
    root.get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
fn string_field(root: &Value, name: &str, nullable: bool) -> bool {
    root.get(name).map_or(nullable, |value| {
        value.is_string() || nullable && value.is_null()
    })
}
fn array_field(root: &Value, name: &str) -> bool {
    root.get(name)
        .and_then(Value::as_array)
        .is_some_and(|array| array.iter().all(Value::is_string))
}
fn integer_field(root: &Value, name: &str, wide: bool) -> bool {
    root.get(name)
        .and_then(Value::as_i64)
        .is_some_and(|value| wide || i32::try_from(value).is_ok())
}
fn nullable_integer(root: &Value, name: &str, minimum: i64, maximum: i64) -> bool {
    root.get(name).is_none_or(|value| {
        value.is_null()
            || value
                .as_i64()
                .is_some_and(|number| (minimum..=maximum).contains(&number))
    })
}
fn optional_boolean(root: &Value, name: &str) -> bool {
    root.get(name)
        .is_none_or(|value| value.is_null() || value.is_boolean())
}
fn optional_string_map(root: &Value, name: &str) -> bool {
    root.get(name).is_none_or(|map| {
        map.is_null()
            || map
                .as_object()
                .is_some_and(|map| map.values().all(|v| v.is_string() || v.is_null()))
    })
}
/// File modes for staged files, keyed by a path `valid_files` would accept.
fn optional_modes(root: &Value, name: &str) -> bool {
    root.get(name).is_none_or(|map| {
        map.is_null()
            || map.as_object().is_some_and(|map| {
                map.iter().all(|(path, mode)| {
                    !path.is_empty()
                        && !path.starts_with('/')
                        && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
                        && mode.as_i64().is_some_and(|mode| (0..=4095).contains(&mode))
                })
            })
    })
}
fn optional_int(root: &Value, name: &str) -> Option<i64> {
    root.get(name).and_then(Value::as_i64)
}
fn valid_operations(operations: &Value) -> bool {
    operations.as_array().is_some_and(|operations| {
        operations.iter().all(|operation| {
            operation.is_object()
                && operation["kind"]
                    .as_i64()
                    .is_some_and(|kind| (0..=3).contains(&kind))
                && string_field(operation, "dest", false)
                && string_field(operation, "source", true)
                && string_field(operation, "contents", true)
                && ["allowed", "optional"].iter().all(|name| {
                    operation
                        .get(name)
                        .is_none_or(|list| list.is_null() || array_field(operation, name))
                })
        })
    })
}
/// Staged files are [relative path, text or null for a folder]; a path must stay inside its folder.
fn valid_files(files: &Value) -> bool {
    files.as_array().is_some_and(|files| {
        files.iter().all(|file| {
            file.as_array().is_some_and(|pair| {
                pair.len() == 2
                    && (pair[1].is_string() || pair[1].is_null())
                    && pair[0].as_str().is_some_and(|path| {
                        !path.is_empty()
                            && !path.starts_with('/')
                            && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
                    })
            })
        })
    })
}
fn valid_artifact(artifact: &Value) -> bool {
    artifact.is_object()
        && string_field(artifact, "name", false)
        && artifact.get("operations").is_some_and(valid_operations)
        && artifact.get("layout").is_some_and(|layout| {
            layout.is_null()
                || layout.is_object()
                    && layout.get("single").is_some_and(Value::is_boolean)
                    && layout.get("required").is_none_or(|required| {
                        required.is_null() || array_field(layout, "required")
                    })
        })
        && artifact.get("files").is_some_and(valid_files)
}
fn valid_install_settings(root: &Value) -> bool {
    root.get("extra").is_some_and(valid_operations)
        && integer_field(root, "capacity", true)
        && root["capacity"]
            .as_i64()
            .is_some_and(|capacity| capacity >= 0)
        && root.get("execute").is_some_and(Value::is_boolean)
        && string_field(root, "mount", true)
        && optional(root, "mount")
            .is_none_or(|mount| matches!(mount, "mounted" | "unmounted" | "lost"))
}
fn rfc3339(value: Option<&str>) -> Option<chrono::DateTime<chrono::Utc>> {
    value
        .and_then(|text| chrono::DateTime::parse_from_rfc3339(text).ok())
        .map(|time| time.with_timezone(&chrono::Utc))
}
fn valid(root: &Value) -> bool {
    if !root.is_object() || !string_field(root, "op", false) {
        return false;
    }
    match string(root, "op") {
        "normalize" | "fat_path" => string_field(root, "path", true),
        "sanitize" | "identifier" | "digest" => string_field(root, "value", true),
        "xbox" => string_field(root, "device", true) && array_field(root, "parts"),
        "pinned" => string_field(root, "value", true) && string_field(root, "name", false),
        "disk_size" => integer_field(root, "size", true),
        "identity" => {
            ["device", "model", "serial", "wwn", "transport"]
                .iter()
                .all(|name| string_field(root, name, true))
                && integer_field(root, "size", true)
        }
        "inventory" => {
            ["lsblk", "findmnt", "swaps"]
                .iter()
                .all(|name| string_field(root, name, false))
                && array_field(root, "protected")
                && optional_string_map(root, "stable")
        }
        "helper" => array_field(root, "args") && string_field(root, "token", true),
        "archive" => {
            string_field(root, "mode", false)
                && matches!(
                    string(root, "mode"),
                    "extract" | "twice" | "entries" | "entries_root"
                )
                && string_field(root, "id", false)
                && string_field(root, "bytes", false)
                && optional(root, "bytes").is_some_and(|bytes| {
                    bytes.len() % 2 == 0 && bytes.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
                && integer_field(root, "max_entries", false)
                && integer_field(root, "max_bytes", true)
                && root["max_entries"].as_i64().is_some_and(|value| value >= 0)
                && root["max_bytes"].as_i64().is_some_and(|value| value >= 0)
        }
        "install" => {
            root.get("artifacts")
                .and_then(Value::as_array)
                .is_some_and(|artifacts| artifacts.iter().all(valid_artifact))
                && valid_install_settings(root)
        }
        "win_index" | "win_device" => string_field(root, "path", false),
        "win_select" => root["volumes"].as_array().is_some_and(|volumes| {
            volumes.iter().all(|volume| {
                volume.is_object()
                    && string_field(volume, "fs", true)
                    && string_field(volume, "label", true)
                    && array_field(volume, "mounts")
            })
        }),
        "staged_launch" => {
            let count = artifact_count(root);
            valid_artifacts(root)
                && integer_field(root, "launch", false)
                && root["launch"]
                    .as_i64()
                    .is_some_and(|launch| (0..count).contains(&launch))
                && integer_field(root, "bootstrap", false)
                && root["bootstrap"]
                    .as_i64()
                    .is_some_and(|index| (-1..count).contains(&index))
                && string_field(root, "entry", true)
                && string_field(root, "xbox", true)
        }
        "peer_pressure" => {
            let count = artifact_count(root);
            valid_artifacts(root)
                && root["entries"].as_array().is_some_and(|entries| {
                    entries.len() as i64 == count
                        && entries
                            .iter()
                            .all(|entry| entry.is_string() || entry.is_null())
                })
                && root["included"].as_array().is_some_and(|included| {
                    included.len() as i64 == count && included.iter().all(Value::is_boolean)
                })
                && integer_field(root, "launch", false)
                && root["launch"]
                    .as_i64()
                    .is_some_and(|launch| (-1..count).contains(&launch))
                && root.get("installer").is_some_and(valid_files)
        }
        "catalog_install" => {
            integer_field(root, "exploit", false)
                && integer_field(root, "bootstrap", false)
                && ["firmware", "homebrew"]
                    .iter()
                    .all(|name| root.get(name).is_some_and(Value::is_boolean))
                && root
                    .get("staging")
                    .and_then(Value::as_object)
                    .is_some_and(|staging| staging.values().all(valid_files))
                && valid_install_settings(root)
        }
        "release" => {
            root.get("releases")
                .and_then(Value::as_array)
                .is_some_and(|releases| {
                    releases.iter().all(|release| {
                        release.is_object()
                            && string_field(release, "tag", false)
                            && ["draft", "prerelease"]
                                .iter()
                                .all(|name| release.get(name).is_some_and(Value::is_boolean))
                            && string_field(release, "created", false)
                            && string_field(release, "published", true)
                            && rfc3339(optional(release, "created")).is_some()
                            && optional(release, "published")
                                .is_none_or(|published| rfc3339(Some(published)).is_some())
                    })
                })
                && integer_field(root, "policy", false)
                && root["policy"]
                    .as_i64()
                    .is_some_and(|policy| (0..=2).contains(&policy))
                && string_field(root, "tag", true)
        }
        "asset" => {
            array_field(root, "assets")
                && string_field(root, "pattern", false)
                && string_field(root, "name", false)
        }
        "hash" => {
            string_field(root, "name", false)
                && string_field(root, "actual", false)
                && string_field(root, "expected", true)
        }
        "cached" => {
            string_field(root, "id", false)
                && root.get("files").is_some_and(valid_files)
                && string_field(root, "manifest", true)
        }
        "download" => {
            root.get("artifacts")
                .and_then(Value::as_array)
                .is_some_and(|artifacts| {
                    artifacts.iter().all(|artifact| {
                        artifact.is_object()
                            && string_field(artifact, "id", false)
                            && string_field(artifact, "name", false)
                            && ["local", "url", "sha256"]
                                .iter()
                                .all(|name| string_field(artifact, name, true))
                    })
                })
                && root
                    .get("cache")
                    .and_then(Value::as_object)
                    .is_some_and(|cache| cache.values().all(valid_files))
                && root
                    .get("manifests")
                    .and_then(Value::as_object)
                    .is_some_and(|manifests| manifests.values().all(Value::is_string))
                && root.get("locals").is_some_and(valid_files)
                && root
                    .get("approve")
                    .and_then(Value::as_array)
                    .is_some_and(|answers| answers.iter().all(Value::is_boolean))
        }
        "cache_root" => string_field(root, "xdg", true) && string_field(root, "home", true),
        "which" => {
            string_field(root, "name", false)
                && string_field(root, "path", true)
                && root.get("files").is_some_and(valid_files)
                && optional_modes(root, "modes")
        }
        "sudo_id" => {
            string_field(root, "text", true)
                && integer_field(root, "expected", true)
                && root["expected"]
                    .as_i64()
                    .is_some_and(|value| (0..=i64::from(u32::MAX)).contains(&value))
        }
        "run_root" => string_field(root, "name", false),
        "fetch" => {
            string_field(root, "path", false)
                && root.get("stale").is_some_and(Value::is_boolean)
                && root.get("length").is_none_or(|length| {
                    length.is_null() || length.as_i64().is_some_and(|n| n >= 0)
                })
                && root
                    .get("responses")
                    .and_then(Value::as_array)
                    .is_some_and(|responses| {
                        responses.len() <= 64
                            && responses.iter().all(|response| {
                                response.is_object()
                                    && string_field(response, "head", false)
                                    && optional(response, "body").is_some_and(|body| {
                                        body.len() % 2 == 0
                                            && body.bytes().all(|byte| byte.is_ascii_hexdigit())
                                    })
                            })
                    })
        }
        "erase" => {
            integer_field(root, "size", true)
                && nullable_integer(root, "seed", 0, i64::from(i32::MAX))
        }
        "layout" => integer_field(root, "size", true),
        "format" => {
            integer_field(root, "size", true)
                && nullable_integer(root, "seed", 0, i64::from(i32::MAX))
                && optional_boolean(root, "erase")
                && nullable_integer(root, "gpt", 0, PREFILL_BYTES as i64 - 8)
                && string_field(root, "mbr", true)
                && optional(root, "mbr").is_none_or(|mbr| {
                    mbr.len() == 1024 && mbr.bytes().all(|byte| byte.is_ascii_hexdigit())
                })
        }
        "launch" => {
            root.get("bytes")
                .and_then(Value::as_array)
                .is_some_and(|array| {
                    array
                        .iter()
                        .all(|value| value.as_u64().is_some_and(|value| value <= 255))
                })
                && string_field(root, "default", false)
        }
        "catalog" => {
            integer_field(root, "exploit", false)
                && integer_field(root, "bootstrap", false)
                && ["firmware", "homebrew"]
                    .iter()
                    .all(|name| root.get(name).is_some_and(Value::is_boolean))
        }
        _ => false,
    }
}
/// The original catches operation errors and returns their full C# exception type.
/// JSON schema errors are kept separate from errors raised by real operations.
pub fn execute(input: Option<String>) -> Result<String, String> {
    let Some(input) = input else {
        return Ok("invalid-input".into());
    };
    let Ok(root) = serde_json::from_str::<Value>(&input) else {
        return Ok("invalid-input".into());
    };
    if !valid(&root) {
        return Ok("invalid-input".into());
    }
    Ok(match string(&root, "op") {
        "normalize" => paths::normalize_relative_path(string(&root, "path")).map_or_else(
            |_| error("System.IO.InvalidDataException"),
            |value| text(&value),
        ),
        "sanitize" => match optional(&root, "value") {
            None => error("System.NullReferenceException"),
            Some(value) => paths::sanitize_fat_name_utf16(value)
                .map_or_else(|_| error("System.IO.InvalidDataException"), text_units),
        },
        "identifier" => paths::validate_identifier(string(&root, "value")).map_or_else(
            |_| error("System.IO.InvalidDataException"),
            |value| text(&value),
        ),
        "fat_path" => paths::validate_fat_relative_path(string(&root, "path")).map_or_else(
            |_| error("System.IO.InvalidDataException"),
            |()| "ok".into(),
        ),
        "xbox" => {
            let device = string(&root, "device");
            let parts = strings(&root, "parts");
            let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
            let exception = if device.is_empty()
                || !device
                    .bytes()
                    .all(|character| character.is_ascii_alphanumeric())
            {
                "System.ArgumentException"
            } else {
                "System.IO.InvalidDataException"
            };
            paths::xbox_combine(device, &parts)
                .map_or_else(|_| error(exception), |value| text(&value))
        }
        "digest" => optional_text(download::parse_digest(optional(&root, "value"))),
        "pinned" => download::validate_pinned_hash(optional(&root, "value"), string(&root, "name"))
            .map_or_else(|_| error("System.InvalidOperationException"), optional_text),
        "disk_size" => {
            let supported = root["size"]
                .as_i64()
                .and_then(|size| u64::try_from(size).ok())
                .is_some_and(disks::formatter::is_supported_disk_size);
            if supported {
                "bool:True".into()
            } else {
                "bool:False".into()
            }
        }
        "identity" => {
            let device = optional(&root, "device");
            let serial = optional(&root, "serial");
            let wwn = optional(&root, "wwn");
            let has_hardware_id = [serial, wwn]
                .into_iter()
                .flatten()
                .any(|value| !value.trim().is_empty());
            if device.is_none() && !has_hardware_id {
                error("System.ArgumentNullException")
            } else {
                let anchored_device = device
                    .filter(|device| {
                        !device.is_empty()
                            && !has_hardware_id
                            && !std::path::Path::new(device).is_absolute()
                    })
                    .map(|device| std::env::temp_dir().join(device));
                let device = anchored_device
                    .as_ref()
                    .map(|device| device.to_string_lossy())
                    .map(|device| device.into_owned())
                    .or_else(|| device.map(str::to_owned));
                disks::DiskIdentity::fingerprint_signed(
                    device.as_deref().unwrap_or_default(),
                    optional(&root, "model"),
                    serial,
                    wwn,
                    root["size"].as_i64().unwrap_or_default(),
                    optional(&root, "transport"),
                )
                .map_or_else(|_| error("System.ArgumentException"), |value| text(&value))
            }
        }
        "inventory" => {
            let exception = inventory_exception(&root);
            // Stable /dev/disk/by-id names come from the input instead of the running system.
            let stable = |path: &str| {
                root.get("stable")
                    .and_then(|map| map.get(path))
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            };
            disks::inventory::parse(
                string(&root, "lsblk"),
                string(&root, "findmnt"),
                string(&root, "swaps"),
                &strings(&root, "protected"),
                &stable,
            )
            .map_or_else(
                |_| error(exception),
                |inventory| {
                    text(
                        &inventory
                            .eligible_disks
                            .iter()
                            .map(|disk| {
                                format!(
                                    "{}#{}#{}",
                                    disk.device_path(),
                                    disk.identity.fingerprint,
                                    disk.volumes
                                        .iter()
                                        .flat_map(|volume| volume.mount_points.iter())
                                        .map(String::as_str)
                                        .collect::<Vec<_>>()
                                        .join(",")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n"),
                    )
                },
            )
        }
        "helper" => disks::parse_helper_request(&strings(&root, "args"), optional(&root, "token"))
            .map_or_else(
                |_| error("System.ArgumentException"),
                |request| {
                    text(
                        &[
                            request.operation,
                            request.device,
                            request.fingerprint,
                            request.uid.to_string(),
                            request.gid.to_string(),
                            request.token,
                            request
                                .mount
                                .map(|path| path.to_string_lossy().into_owned())
                                .unwrap_or_default(),
                            request.workspace.to_string_lossy().into_owned(),
                            request.cache.to_string_lossy().into_owned(),
                        ]
                        .join("|"),
                    )
                },
            ),
        "launch" => {
            let bytes: Vec<u8> = root["bytes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .filter_map(|value| u8::try_from(value).ok())
                .collect();
            launch_ini::update_bytes(&bytes, string(&root, "default")).map_or_else(
                |failure| {
                    if failure.downcast_ref::<launch_ini::DecodeError>().is_some() {
                        error("System.Text.DecoderFallbackException")
                    } else {
                        error("System.IO.InvalidDataException")
                    }
                },
                |bytes| format!("bytes:{}", hex::encode_upper(bytes)),
            )
        }
        "catalog" => {
            let exploit = match root["exploit"].as_i64() {
                Some(0) => Some(Exploit::ABadAvatar),
                Some(1) => Some(Exploit::ABadAvatar13Beta),
                Some(2) => Some(Exploit::BadUpdate),
                Some(3) => Some(Exploit::PeerPressure),
                _ => None,
            };
            let bootstrap = match root["bootstrap"].as_i64() {
                Some(0) => Some(Bootstrap::XeUnshackle),
                Some(1) => Some(Bootstrap::XeUnshackleMax),
                Some(2) => Some(Bootstrap::FreeMyXe),
                _ => None,
            };
            let firmware = root["firmware"].as_bool().unwrap_or_default();
            // Peer Pressure needs no bootstrap, so the reference never looks one up.
            let peer_pressure = exploit == Some(Exploit::PeerPressure);
            if !firmware && (exploit.is_none() || (bootstrap.is_none() && !peer_pressure)) {
                error("System.Collections.Generic.KeyNotFoundException")
            } else {
                let homebrew = if root["homebrew"].as_bool().unwrap_or_default() {
                    catalog::homebrew()
                } else {
                    Vec::new()
                };
                text(
                    &catalog::selected_artifacts(
                        exploit.unwrap_or(Exploit::BadUpdate),
                        bootstrap.unwrap_or(Bootstrap::XeUnshackle),
                        &homebrew,
                        firmware,
                    )
                    .iter()
                    .map(|artifact| artifact.id.as_str())
                    .collect::<Vec<_>>()
                    .join(","),
                )
            }
        }
        "archive" => archive_operation(
            string(&root, "mode"),
            string(&root, "id"),
            &hex::decode(string(&root, "bytes")).unwrap_or_default(),
            root["max_entries"].as_i64().unwrap_or_default(),
            root["max_bytes"].as_i64().unwrap_or_default(),
        ),
        "win_index" => disks::windows::parse_disk_index(string(&root, "path")).map_or_else(
            |_| error("BadBuilder.Services.Disks.DiskSafetyException"),
            |index| text(&index.to_string()),
        ),
        "win_device" => text(&disks::windows::to_device_path(string(&root, "path"))),
        "win_select" => {
            let volumes: Vec<disks::VolumeInfo> = root["volumes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|volume| disks::VolumeInfo {
                    device_path: "Disk #1, Partition #0".into(),
                    kind: "part".into(),
                    file_system: optional(volume, "fs").map(str::to_owned),
                    label: optional(volume, "label").map(str::to_owned),
                    mount_points: strings(volume, "mounts"),
                })
                .collect();
            disks::windows::select_prepared_drive_letter(&volumes).map_or_else(
                |_| error("BadBuilder.Services.Disks.DiskSafetyException"),
                |root| root.as_deref().map_or_else(|| "null".into(), text),
            )
        }
        "staged_launch" => {
            let artifacts = artifacts_from(&root);
            let items: Vec<_> = artifacts
                .iter()
                .enumerate()
                .map(|(index, artifact)| {
                    (
                        artifact.clone(),
                        artifact.id.clone(),
                        &root["artifacts"][index]["files"],
                    )
                })
                .collect();
            run_staged(&items, |staged| {
                let index = usize::try_from(root["launch"].as_i64().unwrap_or_default())?;
                let launch = Homebrew {
                    artifact: artifacts[index].clone(),
                    entry_point: optional(&root, "entry").map(str::to_owned),
                };
                let relative = launch_ini::validate_staged_entry_point(staged, &launch)?;
                let xbox = match optional(&root, "xbox") {
                    Some(xbox) => xbox.to_owned(),
                    None => paths::xbox_combine("Usb", &relative.split('/').collect::<Vec<_>>())?,
                };
                let bootstrap = usize::try_from(root["bootstrap"].as_i64().unwrap_or(-1))
                    .ok()
                    .map_or("none", |index| artifacts[index].id.as_str());
                let configured =
                    launch_ini::configure_staged_launch(staged, bootstrap, &launch, &xbox)?;
                Ok(format!(
                    "{relative}\n{xbox}\n{}",
                    if configured { "configured" } else { "absent" }
                ))
            })
        }
        "peer_pressure" => {
            let artifacts = artifacts_from(&root);
            let installer = catalog::exploits()
                .into_iter()
                .find(|(exploit, _)| *exploit == Exploit::PeerPressure)
                .map(|(_, artifact)| artifact);
            match installer {
                None => error("System.Collections.Generic.KeyNotFoundException"),
                Some(installer) => {
                    let mut items =
                        vec![(installer.clone(), installer.id.clone(), &root["installer"])];
                    items.extend(artifacts.iter().enumerate().map(|(index, artifact)| {
                        (
                            artifact.clone(),
                            artifact.id.clone(),
                            &root["artifacts"][index]["files"],
                        )
                    }));
                    run_staged(&items, |staged| {
                        let entries: Vec<Homebrew> = artifacts
                            .iter()
                            .enumerate()
                            .map(|(index, artifact)| Homebrew {
                                artifact: artifact.clone(),
                                entry_point: root["entries"][index].as_str().map(str::to_owned),
                            })
                            .collect();
                        let homebrew: Vec<Homebrew> = entries
                            .iter()
                            .enumerate()
                            .filter(|(index, _)| {
                                root["included"][*index].as_bool().unwrap_or_default()
                            })
                            .map(|(_, entry)| entry.clone())
                            .collect();
                        let launch = usize::try_from(root["launch"].as_i64().unwrap_or(-1))
                            .ok()
                            .and_then(|index| entries.get(index));
                        let prepared = peer_pressure::prepare_artifacts(&homebrew, launch, staged)?;
                        Ok(prepared
                            .iter()
                            .map(|(artifact, path)| {
                                let folder = path
                                    .file_name()
                                    .map(|name| name.to_string_lossy().into_owned())
                                    .unwrap_or_default();
                                let operations: String = artifact
                                    .operations
                                    .iter()
                                    .map(|operation| {
                                        format!(
                                            "\n  {}|{}|{}|{}|{}|{}",
                                            match operation.kind {
                                                OperationKind::CopyDirectory => 0,
                                                OperationKind::CopyFile => 1,
                                                OperationKind::WriteFile => 2,
                                                OperationKind::RenameFile => 3,
                                            },
                                            operation.destination,
                                            operation.source.as_deref().unwrap_or("-"),
                                            hex::encode_upper(
                                                operation.contents.as_deref().unwrap_or_default()
                                            ),
                                            operation.allowed_overwrite.join(","),
                                            operation.optional_overwrite.join(",")
                                        )
                                    })
                                    .collect();
                                format!("{}@{folder}{operations}", artifact.id)
                            })
                            .collect::<Vec<_>>()
                            .join("\n"))
                    })
                }
            }
        }
        "install" => {
            let listed: Vec<&Value> = root["artifacts"].as_array().into_iter().flatten().collect();
            let artifacts: Vec<Artifact> = listed
                .iter()
                .enumerate()
                .map(|(index, artifact)| Artifact {
                    id: format!("a{index}"),
                    name: string(artifact, "name").to_owned(),
                    description: String::new(),
                    destination: String::new(),
                    source: None,
                    operations: operations(&artifact["operations"]),
                    priority: Priority::Homebrew,
                    local_archive: None,
                    layout: layout(&artifact["layout"]),
                })
                .collect();
            run_install(
                &artifacts,
                |index| listed.get(index).map(|a| &a["files"]),
                &root,
            )
        }
        "catalog_install" => match (selected_exploit(&root), selected_bootstrap(&root)) {
            (exploit, bootstrap)
                if root["firmware"].as_bool().unwrap_or_default()
                    || exploit.is_some()
                        && (bootstrap.is_some() || exploit == Some(Exploit::PeerPressure)) =>
            {
                let homebrew = if root["homebrew"].as_bool().unwrap_or_default() {
                    catalog::homebrew()
                } else {
                    Vec::new()
                };
                let artifacts = catalog::selected_artifacts(
                    exploit.unwrap_or(Exploit::BadUpdate),
                    bootstrap.unwrap_or(Bootstrap::XeUnshackle),
                    &homebrew,
                    root["firmware"].as_bool().unwrap_or_default(),
                );
                run_install(
                    &artifacts,
                    |index| {
                        artifacts
                            .get(index)
                            .and_then(|a| root["staging"].get(&a.id))
                    },
                    &root,
                )
            }
            _ => error("System.Collections.Generic.KeyNotFoundException"),
        },
        "release" => {
            let releases: Vec<download::Release> = root["releases"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|release| download::Release {
                    tag_name: string(release, "tag").to_owned(),
                    draft: release["draft"].as_bool().unwrap_or_default(),
                    prerelease: release["prerelease"].as_bool().unwrap_or_default(),
                    created_at: rfc3339(optional(release, "created")).unwrap_or_default(),
                    published_at: rfc3339(optional(release, "published")),
                    assets: Vec::new(),
                })
                .collect();
            let policy = match root["policy"].as_i64() {
                Some(0) => ReleasePolicy::LatestStable,
                Some(1) => ReleasePolicy::LatestIncludingPrerelease,
                _ => ReleasePolicy::ExactTag,
            };
            download::select_release(&releases, policy, optional(&root, "tag"), "owner", "repo")
                .map_or_else(
                    |_| error("System.InvalidOperationException"),
                    |release| text(&release.tag_name),
                )
        }
        "asset" => {
            let assets: Vec<download::Asset> = strings(&root, "assets")
                .into_iter()
                .map(|name| download::Asset {
                    name,
                    browser_download_url: String::new(),
                    size: 0,
                    digest: None,
                })
                .collect();
            download::select_asset(&assets, string(&root, "pattern"), string(&root, "name"))
                .map_or_else(
                    |_| error("System.InvalidOperationException"),
                    |asset| text(&asset.name),
                )
        }
        "hash" => download::ensure_hash_matches(
            string(&root, "name"),
            string(&root, "actual"),
            optional(&root, "expected"),
        )
        .map_or_else(
            |_| error("System.IO.InvalidDataException"),
            |()| "ok".into(),
        ),
        "cached" => cached_operation(&root),
        "download" => run_download(&root),
        "cache_root" => {
            // .NET removes a variable set to an empty value, so empty and unset are the same there.
            let variable = |name| {
                optional(&root, name)
                    .filter(|value| !value.is_empty())
                    .map(Into::into)
            };
            // An existing folder stands in for the passwd home, written /<passwd> as the C# side does.
            let Ok(passwd) = tempfile::Builder::new().prefix("portoracle-").tempdir() else {
                return Ok(error("System.IO.IOException"));
            };
            let from_passwd = passwd.path().join(".cache").join("badbuilder");
            paths::cache_root_with(variable("xdg"), variable("home"), || {
                Some(passwd.path().to_path_buf())
            })
            .map_or_else(
                |_| error("System.InvalidOperationException"),
                |path| {
                    if path == from_passwd {
                        text("/<passwd>/.cache/badbuilder")
                    } else {
                        text(&masked(&path.to_string_lossy()))
                    }
                },
            )
        }
        "which" => which_operation(&root),
        "fetch" => run_fetch(&root),
        "sudo_id" => {
            let expected = u32::try_from(root["expected"].as_i64().unwrap_or_default()).ok();
            if expected
                .is_some_and(|expected| disks::sudo_id_matches(optional(&root, "text"), expected))
            {
                "bool:True".into()
            } else {
                "bool:False".into()
            }
        }
        "run_root" => {
            let name = string(&root, "name");
            let path = std::env::temp_dir().join(name);
            let created = !name.contains('/') && !name.contains("..") && !name.is_empty();
            if created {
                let _ = std::fs::create_dir_all(&path);
            }
            let result = paths::delete_run_root(&path);
            let state = if path.is_dir() { "kept" } else { "gone" };
            if created && path.is_dir() {
                let _ = std::fs::remove_dir_all(&path);
            }
            match result {
                Ok(()) => format!("ok:{state}"),
                Err(_) => format!("{}:{state}", error("System.InvalidOperationException")),
            }
        }
        "format" => format_image(
            root["size"].as_i64().unwrap_or_default(),
            optional_int(&root, "seed"),
            optional(&root, "mbr"),
            optional_int(&root, "gpt"),
            root.get("erase")
                .is_some_and(|erase| erase == &Value::Bool(true)),
        ),
        "erase" => erase_image(
            root["size"].as_i64().unwrap_or_default(),
            optional_int(&root, "seed"),
        ),
        "layout" => u64::try_from(root["size"].as_i64().unwrap_or(-1))
            .ok()
            .and_then(disks::formatter::fat32_layout)
            .map_or_else(
                || "bool:False".into(),
                |l| {
                    text(&format!(
                        "{},{},{},{},{},{},{},{}",
                        l.heads,
                        l.cylinders,
                        l.sector_count,
                        l.sectors_per_cluster,
                        l.cluster_size,
                        l.fat_size_sectors,
                        l.data_sectors,
                        l.total_data_clusters
                    ))
                },
            ),
        _ => "invalid-input".into(),
    })
}

fn selected_exploit(root: &Value) -> Option<Exploit> {
    match root["exploit"].as_i64() {
        Some(0) => Some(Exploit::ABadAvatar),
        Some(1) => Some(Exploit::ABadAvatar13Beta),
        Some(2) => Some(Exploit::BadUpdate),
        Some(3) => Some(Exploit::PeerPressure),
        _ => None,
    }
}
fn selected_bootstrap(root: &Value) -> Option<Bootstrap> {
    match root["bootstrap"].as_i64() {
        Some(0) => Some(Bootstrap::XeUnshackle),
        Some(1) => Some(Bootstrap::XeUnshackleMax),
        Some(2) => Some(Bootstrap::FreeMyXe),
        _ => None,
    }
}
fn operations(operations: &Value) -> Vec<Operation> {
    operations
        .as_array()
        .into_iter()
        .flatten()
        .map(|operation| Operation {
            kind: match operation["kind"].as_i64() {
                Some(0) => OperationKind::CopyDirectory,
                Some(1) => OperationKind::CopyFile,
                Some(2) => OperationKind::WriteFile,
                _ => OperationKind::RenameFile,
            },
            destination: string(operation, "dest").to_owned(),
            source: optional(operation, "source").map(str::to_owned),
            contents: optional(operation, "contents").map(str::to_owned),
            allowed_overwrite: strings(operation, "allowed"),
            optional_overwrite: strings(operation, "optional"),
        })
        .collect()
}
fn layout(layout: &Value) -> Option<Layout> {
    layout.is_object().then(|| Layout {
        required_paths: strings(layout, "required"),
        single_top_level: layout["single"].as_bool().unwrap_or_default(),
    })
}

/// Stages each artifact's files, plans the installation and runs it into an empty folder, as
/// the C# adapter does; a planning or copy failure is reported as such.
fn run_install<'a>(
    artifacts: &[Artifact],
    files: impl Fn(usize) -> Option<&'a Value>,
    root: &Value,
) -> String {
    let run = || -> anyhow::Result<String> {
        let work = tempfile::Builder::new().prefix("portoracle-").tempdir()?;
        let mut staged = Vec::new();
        for (index, artifact) in artifacts.iter().enumerate() {
            let staging = work.path().join("staging").join(&artifact.id);
            std::fs::create_dir_all(&staging)?;
            for file in files(index).and_then(Value::as_array).into_iter().flatten() {
                let path = staging.join(file[0].as_str().unwrap_or_default());
                match file[1].as_str() {
                    None => std::fs::create_dir_all(&path)?,
                    Some(contents) => {
                        if let Some(parent) = path.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        std::fs::write(&path, contents)?;
                    }
                }
            }
            staged.push((artifact.clone(), staging));
        }
        let capacity = root["capacity"].as_i64().unwrap_or_default().unsigned_abs();
        let Ok(plan) = install::build_plan(&staged, &operations(&root["extra"]), capacity) else {
            return Ok("error:install".into());
        };
        let mut lines: Vec<String> = plan
            .actions
            .iter()
            .map(|action| {
                let source = match (&action.kind, &action.source) {
                    (install::ActionKind::CopyFile, Some(source)) => source
                        .strip_prefix(work.path())
                        .unwrap_or(source)
                        .to_string_lossy()
                        .into_owned(),
                    (_, Some(source)) => source.to_string_lossy().into_owned(),
                    (_, None) => String::new(),
                };
                format!(
                    "{:?}|{}|{}|{source}|{}",
                    action.kind,
                    action.destination,
                    action.size,
                    hex::encode_upper(&action.contents)
                )
            })
            .collect();
        lines.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
        lines.insert(0, format!("required={}", plan.required_bytes));
        if root["execute"].as_bool().unwrap_or_default() {
            let target = work.path().join("target");
            std::fs::create_dir_all(&target)?;
            // The target is a plain folder standing in for the mounted stick; "lost" unmounts it
            // after the first check, as an automounter can mid-copy.
            let mount = optional(root, "mount");
            let checks = std::cell::Cell::new(0);
            let is_mounted = |_: &std::path::Path| match mount {
                Some("unmounted") => false,
                Some("lost") => {
                    checks.set(checks.get() + 1);
                    checks.get() == 1
                }
                _ => true,
            };
            if install::execute_with(&plan, &target, &is_mounted).is_err() {
                return Ok("error:execute".into());
            }
            lines.push("--".into());
            lines.push(describe_tree(&target)?);
        }
        Ok(text(&lines.join("\n")))
    };
    run().unwrap_or_else(|_| error("System.IO.IOException"))
}

fn artifact_count(root: &Value) -> i64 {
    root["artifacts"]
        .as_array()
        .map_or(0, |artifacts| artifacts.len() as i64)
}
fn valid_artifacts(root: &Value) -> bool {
    root.get("artifacts")
        .and_then(Value::as_array)
        .is_some_and(|artifacts| artifacts.iter().all(valid_artifact))
}
fn artifacts_from(root: &Value) -> Vec<Artifact> {
    root["artifacts"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, artifact)| Artifact {
            id: format!("a{index}"),
            name: string(artifact, "name").to_owned(),
            description: String::new(),
            destination: String::new(),
            source: None,
            operations: operations(&artifact["operations"]),
            priority: Priority::Homebrew,
            local_archive: None,
            layout: layout(&artifact["layout"]),
        })
        .collect()
}

/// Stages each item's files under staging/<folder>, runs the operation on the staged list and
/// describes the staging tree afterwards; every failure is reported alike, as the app shows it.
fn run_staged(
    items: &[(Artifact, String, &Value)],
    operation: impl FnOnce(&[(Artifact, std::path::PathBuf)]) -> anyhow::Result<String>,
) -> String {
    let run = || -> anyhow::Result<String> {
        let work = tempfile::Builder::new().prefix("portoracle-").tempdir()?;
        let staging_root = work.path().join("staging");
        let mut staged = Vec::new();
        for (artifact, folder, files) in items {
            let staging = staging_root.join(folder);
            std::fs::create_dir_all(&staging)?;
            write_files(&staging, files, work.path())?;
            staged.push((artifact.clone(), staging));
        }
        let Ok(result) = operation(&staged) else {
            return Ok("error:operation".into());
        };
        let base = work.path().to_string_lossy().into_owned();
        Ok(text(&format!(
            "{}\n--\n{}",
            result.replace(&base, "<work>"),
            describe_tree(&staging_root)?
        )))
    };
    run().unwrap_or_else(|_| error("System.IO.IOException"))
}

fn write_files(
    folder: &std::path::Path,
    list: &Value,
    work: &std::path::Path,
) -> anyhow::Result<()> {
    let work = work.to_string_lossy();
    for file in list.as_array().into_iter().flatten() {
        let path = folder.join(file[0].as_str().unwrap_or_default());
        match file[1].as_str() {
            None => std::fs::create_dir_all(&path)?,
            Some(contents) => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&path, contents.replace("<work>", &work))?;
            }
        }
    }
    Ok(())
}

/// Downloads through the app's own HTTP client from a local server that answers each connection
/// with the next scripted raw response, as the C# adapter does.
fn run_fetch(root: &Value) -> String {
    use std::io::{Read as _, Write as _};
    use std::sync::{Arc, Mutex, atomic::AtomicBool, atomic::Ordering};
    let run = || -> anyhow::Result<String> {
        let work = tempfile::Builder::new().prefix("portoracle-").tempdir()?;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let server = format!("http://127.0.0.1:{}", listener.local_addr()?.port());
        let responses: Vec<(Vec<u8>, Vec<u8>)> = root["responses"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|response| {
                (
                    string(response, "head")
                        .replace("<base>", &server)
                        .into_bytes(),
                    hex::decode(string(response, "body")).unwrap_or_default(),
                )
            })
            .collect();
        let requests = Arc::new(Mutex::new(Vec::<String>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let serving = {
            let (requests, stop) = (Arc::clone(&requests), Arc::clone(&stop));
            std::thread::spawn(move || {
                for (head, body) in responses {
                    let mut connection = loop {
                        match listener.accept() {
                            Ok((connection, _)) => break connection,
                            Err(_) if stop.load(Ordering::SeqCst) => return,
                            Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
                        }
                    };
                    let _ = connection.set_nonblocking(false);
                    let _ = connection.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                    let mut buffer = vec![0u8; 65536];
                    let mut length = 0;
                    while length < buffer.len()
                        && !buffer[..length].windows(4).any(|w| w == b"\r\n\r\n")
                    {
                        match connection.read(&mut buffer[length..]) {
                            Ok(0) | Err(_) => break,
                            Ok(read) => length += read,
                        }
                    }
                    let request = String::from_utf8_lossy(&buffer[..length]).into_owned();
                    let lines: Vec<&str> = request.split("\r\n").collect();
                    let agent = lines
                        .iter()
                        .find(|line| line.to_ascii_lowercase().starts_with("user-agent:"))
                        .map(|line| line["user-agent:".len()..].trim().to_owned())
                        .unwrap_or_default();
                    if let Ok(mut list) = requests.lock() {
                        list.push(format!(
                            "{} ua={agent}",
                            lines.first().copied().unwrap_or_default()
                        ));
                    }
                    let _ = connection.write_all(&head);
                    let _ = connection.write_all(&body);
                    let _ = connection.flush();
                    let _ = connection.shutdown(std::net::Shutdown::Write);
                }
            })
        };
        let target = work.path().join("release.zip");
        let partial = work.path().join("release.zip.partial");
        if root["stale"].as_bool().unwrap_or_default() {
            std::fs::write(&partial, "stale")?;
        }
        let reference = download::ArtifactReference {
            version_tag: "v1".into(),
            name: "release.zip".into(),
            download_url: format!("{server}{}", string(root, "path")),
            expected_sha256: None,
            source_description: "test".into(),
            content_length: root["length"].as_i64().map(i64::unsigned_abs),
            transport_sha256: None,
            expected_size: None,
        };
        let outcome = download::http_client()
            .and_then(|client| download::download_to_partial(&client, &reference, &target))
            .map_or_else(|_| "error".to_owned(), |hash| format!("hash:{hash}"));
        stop.store(true, Ordering::SeqCst);
        let _ = serving.join();
        let mut lines = vec![
            outcome,
            format!(
                "partial={}",
                if partial.exists() { "True" } else { "False" }
            ),
            format!("target={}", if target.exists() { "True" } else { "False" }),
        ];
        if let Ok(list) = requests.lock() {
            lines.extend(list.iter().cloned());
        }
        Ok(text(&lines.join("\n")))
    };
    run().unwrap_or_else(|_| error("System.IO.IOException"))
}

/// A path that depends on where the process runs, written the same way on both sides.
fn masked(path: &str) -> String {
    std::env::current_dir()
        .ok()
        .and_then(|current| {
            path.strip_prefix(&format!("{}/", current.to_string_lossy()))
                .map(|rest| format!("<cwd>/{rest}"))
        })
        .unwrap_or_else(|| path.to_owned())
}

fn which_operation(root: &Value) -> String {
    let run = || -> anyhow::Result<String> {
        let work = tempfile::Builder::new().prefix("portoracle-").tempdir()?;
        let base = work.path().to_string_lossy().into_owned();
        write_files(work.path(), &root["files"], work.path())?;
        #[cfg(unix)]
        if let Some(modes) = root.get("modes").and_then(Value::as_object) {
            use std::os::unix::fs::PermissionsExt;
            for (path, mode) in modes {
                let mode = u32::try_from(mode.as_i64().unwrap_or_default())?;
                if let Err(failure) = std::fs::set_permissions(
                    work.path().join(path),
                    std::fs::Permissions::from_mode(mode),
                ) {
                    return Ok(error(match failure.kind() {
                        std::io::ErrorKind::NotFound => "System.IO.FileNotFoundException",
                        _ => "System.IO.IOException",
                    }));
                }
            }
        }
        let path = optional(root, "path")
            .map(|path| std::ffi::OsString::from(path.replace("<work>", &base)));
        let name = string(root, "name").replace("<work>", &base);
        Ok(
            match paths::find_executable(&name, path.as_deref(), false) {
                Ok(found) => text(&masked(&found.to_string_lossy().replace(&base, "<work>"))),
                Err(_) => error("System.IO.IOException"),
            },
        )
    };
    run().unwrap_or_else(|_| error("System.IO.IOException"))
}

fn cached_operation(root: &Value) -> String {
    let run = || -> anyhow::Result<String> {
        let work = tempfile::Builder::new().prefix("portoracle-").tempdir()?;
        let downloads = work.path().join("downloads");
        let folder = downloads.join("artifact");
        write_files(&folder, &root["files"], work.path())?;
        if let Some(manifest) = optional(root, "manifest") {
            std::fs::create_dir_all(&folder)?;
            std::fs::write(
                folder.join("download-manifest.json"),
                manifest.replace("<work>", &work.path().to_string_lossy()),
            )?;
        }
        let artifact = Artifact {
            id: string(root, "id").to_owned(),
            name: "Artifact".into(),
            description: String::new(),
            destination: String::new(),
            source: None,
            operations: Vec::new(),
            priority: Priority::Homebrew,
            local_archive: None,
            layout: None,
        };
        Ok(
            match download::get_cached_archive_path(&artifact, &downloads) {
                Ok(None) => "null".into(),
                Ok(Some(path)) => text(
                    &path
                        .to_string_lossy()
                        .replace(&*work.path().to_string_lossy(), "<work>"),
                ),
                Err(_) => error("System.IO.InvalidDataException"),
            },
        )
    };
    run().unwrap_or_else(|_| error("System.IO.IOException"))
}

/// Runs the offline download stage with scripted approval answers, as the C# adapter does.
fn run_download(root: &Value) -> String {
    let run = || -> anyhow::Result<String> {
        let work = tempfile::Builder::new().prefix("portoracle-").tempdir()?;
        let base = work.path().to_string_lossy().into_owned();
        let downloads = work.path().join("downloads");
        write_files(&work.path().join("local"), &root["locals"], work.path())?;
        for (id, files) in root["cache"].as_object().into_iter().flatten() {
            write_files(&downloads.join(id), files, work.path())?;
        }
        for (id, manifest) in root["manifests"].as_object().into_iter().flatten() {
            std::fs::create_dir_all(downloads.join(id))?;
            std::fs::write(
                downloads.join(id).join("download-manifest.json"),
                manifest
                    .as_str()
                    .unwrap_or_default()
                    .replace("<work>", &base),
            )?;
        }
        let artifacts: Vec<Artifact> = root["artifacts"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|artifact| Artifact {
                id: string(artifact, "id").to_owned(),
                name: string(artifact, "name").to_owned(),
                description: String::new(),
                destination: String::new(),
                source: optional(artifact, "url").map(|url| Source::Direct {
                    url: url.to_owned(),
                    sha256: optional(artifact, "sha256").map(str::to_owned),
                    expected_size: None,
                }),
                operations: Vec::new(),
                priority: Priority::Homebrew,
                local_archive: optional(artifact, "local")
                    .map(|local| work.path().join("local").join(local)),
                layout: None,
            })
            .collect();
        let answers: Vec<bool> = root["approve"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_bool)
            .collect();
        let log = std::cell::RefCell::new(Vec::new());
        let mut asked = 0;
        let mut approve = |warning: &download::UntrustedArtifact| -> anyhow::Result<bool> {
            log.borrow_mut().push(
                [
                    "warn",
                    &warning.display_name,
                    &warning.source,
                    &warning.release,
                    &warning.asset,
                    &warning.sha256,
                    if warning.bytes_changed {
                        "changed"
                    } else {
                        "same"
                    },
                ]
                .join("|"),
            );
            let answer = answers.get(asked).copied().unwrap_or_default();
            asked += 1;
            Ok(answer)
        };
        // Records each request for a local archive and offers none, as the C# adapter does.
        let mut local = |artifact: &Artifact, _: &str| -> anyhow::Result<std::path::PathBuf> {
            log.borrow_mut().push(format!("prompt|{}", artifact.id));
            anyhow::bail!("The adapter has no archive to offer.")
        };
        badbuilder_core::runtime::set_quiet(true);
        let result = download::download(&artifacts, &downloads, &mut local, &mut approve);
        badbuilder_core::runtime::set_quiet(false);
        let mut lines = log.into_inner();
        let Ok(result) = result else {
            lines.push("error:download".into());
            return Ok(text(&lines.join("\n")));
        };
        lines.insert(0, format!("count={}", result.downloaded_count));
        for (artifact, path) in &result.artifacts {
            lines.push(format!(
                "{}|{}",
                artifact.id,
                path.to_string_lossy().replace(&base, "<work>")
            ));
        }
        lines.push("--".into());
        let mut files = Vec::new();
        fn walk(folder: &std::path::Path, out: &mut Vec<std::path::PathBuf>) -> anyhow::Result<()> {
            for entry in std::fs::read_dir(folder)? {
                let path = entry?.path();
                if path.is_dir() {
                    walk(&path, out)?;
                } else {
                    out.push(path);
                }
            }
            Ok(())
        }
        if downloads.is_dir() {
            walk(&downloads, &mut files)?;
        }
        let mut described: Vec<(String, String)> = Vec::new();
        for path in files {
            let relative = path
                .strip_prefix(&downloads)?
                .to_string_lossy()
                .into_owned();
            let line = if path
                .file_name()
                .is_some_and(|name| name == "download-manifest.json")
            {
                format!(
                    "m:{relative}:{}",
                    describe_manifest(&std::fs::read_to_string(&path)?, &base)?
                )
            } else {
                format!(
                    "f:{relative}:{}",
                    hex::encode_upper(Sha256::digest(std::fs::read(&path)?))
                )
            };
            described.push((relative, line));
        }
        described.sort_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
        lines.extend(described.into_iter().map(|(_, line)| line));
        Ok(text(&lines.join("\n")))
    };
    run().unwrap_or_else(|_| error("System.IO.IOException"))
}

/// The manifest's fields in file order, the clock masked: names and values are the on-disk contract.
fn describe_manifest(text: &str, work: &str) -> anyhow::Result<String> {
    let manifest: Value = serde_json::from_str(text)?;
    Ok(manifest
        .as_object()
        .into_iter()
        .flatten()
        .map(|(name, value)| {
            let shown = if name == "UpdatedAtUtc" {
                "<time>".to_owned()
            } else {
                match value {
                    Value::Null => "null".to_owned(),
                    Value::String(text) => text.replace(work, "<work>"),
                    other => other.to_string(),
                }
            };
            format!("{name}={shown}")
        })
        .collect::<Vec<_>>()
        .join(";"))
}

/// The C# exception type the reference raises for an archive failure.
fn archive_exception(error: &anyhow::Error) -> &'static str {
    match archive::failure_kind(error) {
        archive::FailureKind::InvalidData => "System.IO.InvalidDataException",
        archive::FailureKind::Io => "System.IO.IOException",
        archive::FailureKind::NotFound => "System.IO.FileNotFoundException",
        archive::FailureKind::Operation => "SharpCompress.Common.ArchiveOperationException",
        archive::FailureKind::Archive => "SharpCompress.Common.ArchiveException",
        archive::FailureKind::Incomplete => "SharpCompress.Common.IncompleteArchiveException",
        archive::FailureKind::InvalidFormat => "SharpCompress.Common.InvalidFormatException",
        archive::FailureKind::DataError => "SharpCompress.Compressors.LZMA.DataErrorException",
        archive::FailureKind::Zlib => "SharpCompress.Compressors.Deflate.ZlibException",
    }
}

/// Extracts or scans an archive written to a fresh folder, as the C# adapter does.
fn archive_operation(
    mode: &str,
    id: &str,
    bytes: &[u8],
    max_entries: i64,
    max_bytes: i64,
) -> String {
    let run = || -> anyhow::Result<String> {
        let work = tempfile::Builder::new().prefix("portoracle-").tempdir()?;
        let input = work.path().join("input.bin");
        std::fs::write(&input, bytes)?;
        if mode == "entries" || mode == "entries_root" {
            return Ok(
                match archive::find_entry_points(&input, mode == "entries_root") {
                    Ok(entries) => text(&entries.join("\n")),
                    Err(failure) => error(archive_exception(&failure)),
                },
            );
        }
        let staging = work.path().join("staging");
        std::fs::create_dir(&staging)?;
        let unbounded = i64::MAX.unsigned_abs();
        let limits = archive::ExtractionLimits {
            max_entries: usize::try_from(max_entries)?,
            max_expanded_bytes: max_bytes.unsigned_abs(),
            target_capacity_bytes: unbounded,
            staging_available_bytes: unbounded,
        };
        let extracted = archive::extract(id, &input, &staging, limits).and_then(|root| {
            if mode == "twice" {
                archive::extract(id, &input, &staging, limits)?;
            }
            Ok(root)
        });
        Ok(match extracted {
            Ok(root) => {
                let name = root.strip_prefix(&staging)?.to_string_lossy().into_owned();
                text(&format!("{name}\n{}", describe_tree(&root)?))
            }
            Err(failure) => {
                let left = std::fs::read_dir(&staging)?.next().is_some();
                format!(
                    "error:{}{}",
                    archive_exception(&failure),
                    if left { "+left" } else { "" }
                )
            }
        })
    };
    run().unwrap_or_else(|_| error("System.IO.IOException"))
}

fn describe_tree(root: &std::path::Path) -> anyhow::Result<String> {
    fn walk(
        root: &std::path::Path,
        folder: &std::path::Path,
        out: &mut Vec<(String, bool)>,
    ) -> anyhow::Result<()> {
        for entry in std::fs::read_dir(folder)? {
            let path = entry?.path();
            let relative = path.strip_prefix(root)?.to_string_lossy().into_owned();
            let directory = path.is_dir();
            out.push((relative, directory));
            if directory {
                walk(root, &path, out)?;
            }
        }
        Ok(())
    }
    let mut entries = Vec::new();
    walk(root, root, &mut entries)?;
    // StringComparer.Ordinal compares UTF-16 code units.
    entries.sort_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
    let mut lines = Vec::new();
    for (relative, directory) in entries {
        lines.push(if directory {
            format!("d:{relative}")
        } else {
            let content = std::fs::read(root.join(&relative))?;
            format!(
                "f:{relative}:{}:{}",
                content.len(),
                hex::encode_upper(Sha256::digest(&content))
            )
        });
    }
    Ok(lines.join("\n"))
}

/// Formats a sparse image and returns the metadata sectors a console reads, as the C# adapter does.
/// Fills both ends of a sparse image with earlier contents, erases the signatures and returns
/// digests of both ends, so a difference in what is cleared shows up.
fn erase_image(size: i64, seed: Option<i64>) -> String {
    const WINDOW: u64 = 3 * 1024 * 1024;
    let Some(size) = u64::try_from(size)
        .ok()
        .filter(|size| disks::formatter::is_supported_disk_size(*size))
    else {
        return error("BadBuilder.Services.Disks.DiskSafetyException");
    };
    let run = || -> anyhow::Result<String> {
        let mut file = tempfile::tempfile()?;
        file.set_len(size)?;
        let window = WINDOW.min(size);
        let seed = seed.unwrap_or(1);
        let previous: Vec<u8> = (0..window as i64)
            .map(|index| ((index * 167 + seed * 31 + (index >> 9)) & 0xff) as u8)
            .collect();
        file.write_all(&previous)?;
        file.seek(SeekFrom::Start(size - window))?;
        file.write_all(&previous)?;
        disks::formatter::erase_signatures(&mut file, size)?;
        let mut head = vec![0u8; window as usize];
        let mut tail = vec![0u8; window as usize];
        file.seek(SeekFrom::Start(0))?;
        file.read_exact(&mut head)?;
        file.seek(SeekFrom::Start(size - window))?;
        file.read_exact(&mut tail)?;
        Ok(format!(
            "erase:{}:{}",
            hex::encode_upper(Sha256::digest(&head)),
            hex::encode_upper(Sha256::digest(&tail))
        ))
    };
    run().unwrap_or_else(|_| error("System.IO.IOException"))
}

fn format_image(
    size: i64,
    seed: Option<i64>,
    mbr: Option<&str>,
    gpt: Option<i64>,
    erase: bool,
) -> String {
    let supported = u64::try_from(size).is_ok_and(disks::formatter::is_supported_disk_size);
    let run = || -> anyhow::Result<String> {
        let mut file = tempfile::tempfile()?;
        if supported {
            file.set_len(size.unsigned_abs())?;
            let mut previous = vec![0u8; PREFILL_BYTES];
            if let Some(seed) = seed {
                for (index, byte) in previous.iter_mut().enumerate() {
                    let index = index as i64;
                    *byte = ((index * 167 + seed * 31 + (index >> 9)) & 0xff) as u8;
                }
            }
            if let Some(mbr) = mbr {
                previous[..512].copy_from_slice(&hex::decode(mbr)?);
            }
            if let Some(offset) = gpt.and_then(|offset| usize::try_from(offset).ok()) {
                previous[offset..offset + 8].copy_from_slice(b"EFI PART");
            }
            file.write_all(&previous)?;
            file.seek(SeekFrom::Start(0))?;
        }
        if erase {
            disks::formatter::erase_signatures(&mut file, u64::try_from(size).unwrap_or_default())?;
        }
        disks::formatter::format_fat32(&mut file, u64::try_from(size).unwrap_or_default())?;
        describe_image(&mut file)
    };
    run().unwrap_or_else(|_| {
        error(if supported {
            "System.IO.InvalidDataException"
        } else {
            "BadBuilder.Services.Disks.DiskSafetyException"
        })
    })
}

fn sectors(file: &mut File, lba: u64, count: u64) -> anyhow::Result<Vec<u8>> {
    let mut bytes = vec![0u8; usize::try_from(count * 512)?];
    file.seek(SeekFrom::Start(lba * 512))?;
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn describe_image(file: &mut File) -> anyhow::Result<String> {
    let mbr = sectors(file, 0, 1)?;
    let start = u64::from(u32::from_le_bytes(mbr[454..458].try_into()?));
    let boot = sectors(file, start, 1)?;
    let word = |at: usize| u64::from(u16::from_le_bytes([boot[at], boot[at + 1]]));
    let double = |at: usize| -> anyhow::Result<u64> {
        Ok(u64::from(u32::from_le_bytes(boot[at..at + 4].try_into()?)))
    };
    let (per_cluster, reserved, fats) = (u64::from(boot[13]), word(14), u64::from(boot[16]));
    let (fat_size, root_cluster) = (double(36)?, double(44)?);
    let (info, backup) = (word(48), word(50));
    let data = start + reserved + fats * fat_size;
    let mut listed = vec![
        0,
        start,
        start + info,
        start + backup,
        start + backup + info,
    ];
    listed.extend((0..fats).map(|fat| start + reserved + fat * fat_size));
    listed.push(data + (root_cluster - 2) * per_cluster);
    let length = file.metadata()?.len();
    // The volume serial comes from the clock; everything else must match.
    let serials = [start * 512 + 67, (start + backup) * 512 + 67];
    let mut masked = |lba: u64, count: u64| -> anyhow::Result<Vec<u8>> {
        let mut bytes = sectors(file, lba, count)?;
        for serial in serials {
            if let Some(at) = serial
                .checked_sub(lba * 512)
                .and_then(|at| usize::try_from(at).ok())
                && at + 4 <= bytes.len()
            {
                bytes[at..at + 4].fill(0);
            }
        }
        Ok(bytes)
    };
    let head = hex::encode_upper(Sha256::digest(masked(0, start + reserved)?));
    let mut out = vec![format!("len={length}"), format!("head={head}")];
    for lba in listed {
        out.push(format!("{lba}={}", hex::encode_upper(masked(lba, 1)?)));
    }
    Ok(format!("format:{}", out.join(",")))
}

// .NET's JsonElement property access throws InvalidOperationException for non-object nodes.
// This classifies parser errors only; the Rust inventory parser still computes all results.
fn inventory_exception(root: &Value) -> &'static str {
    fn invalid_nodes(nodes: &Value, children: &str) -> bool {
        nodes.as_array().is_some_and(|nodes| {
            nodes.iter().any(|node| {
                !node.is_object()
                    || node
                        .get(children)
                        .is_some_and(|children_value| invalid_nodes(children_value, children))
            })
        })
    }
    for (field, array, children) in [
        ("lsblk", "blockdevices", "children"),
        ("findmnt", "filesystems", "children"),
    ] {
        if let Ok(value) = serde_json::from_str::<Value>(string(root, field))
            && (!value.is_object()
                || value
                    .get(array)
                    .is_some_and(|nodes| invalid_nodes(nodes, children)))
        {
            return "System.InvalidOperationException";
        }
    }
    if strings(root, "protected")
        .iter()
        .any(|path| path.contains('\0'))
    {
        "System.ArgumentException"
    } else {
        "System.IO.InvalidDataException"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schema_and_reference_error_types_stay_distinct() -> Result<(), String> {
        assert_eq!(execute(None)?, "invalid-input");
        assert_eq!(
            execute(Some(r#"{"op":"normalize","path":"../escape"}"#.into()))?,
            "error:System.IO.InvalidDataException"
        );
        assert_eq!(
            execute(Some(r#"{"op":"sanitize","value":null}"#.into()))?,
            "error:System.NullReferenceException"
        );
        assert_eq!(
            execute(Some(
                r#"{"op":"launch","bytes":[256],"default":"x"}"#.into()
            ))?,
            "invalid-input"
        );
        Ok(())
    }
    #[test]
    fn new_operations_keep_their_schema_and_contracts() -> Result<(), String> {
        let run = |value: serde_json::Value| execute(Some(value.to_string()));
        assert_eq!(
            run(
                serde_json::json!({"op":"archive","mode":"extract","id":"x","bytes":"","max_entries":-1,"max_bytes":0})
            )?,
            "invalid-input"
        );
        assert_eq!(
            run(
                serde_json::json!({"op":"archive","mode":"entries","id":"x","bytes":"","max_entries":1,"max_bytes":1})
            )?,
            "error:SharpCompress.Common.ArchiveOperationException"
        );
        assert_eq!(
            run(serde_json::json!({"op":"format","size":1}))?,
            "error:BadBuilder.Services.Disks.DiskSafetyException"
        );
        assert_eq!(
            run(serde_json::json!({"op":"format","size":1073741824,"mbr":"00"}))?,
            "invalid-input"
        );
        assert_eq!(
            run(serde_json::json!({"op":"sudo_id","text":"+1000","expected":1000}))?,
            "bool:False"
        );
        assert_eq!(
            run(serde_json::json!({"op":"sudo_id","text":"01000","expected":1000}))?,
            "bool:True"
        );
        assert_eq!(
            run(serde_json::json!({"op":"hash","name":"A","actual":"ab","expected":"AB"}))?,
            "ok"
        );
        assert_eq!(
            run(
                serde_json::json!({"op":"install","artifacts":[],"extra":[],"capacity":0,"execute":false})
            )?,
            "error:install"
        );
        Ok(())
    }
    #[test]
    fn raw_utf16_and_launch_bytes_are_retained() -> Result<(), String> {
        let input = serde_json::json!({"op":"sanitize","value":format!("{}😀", "a".repeat(119))})
            .to_string();
        let output = execute(Some(input))?;
        assert!(output.ends_with("3DD8"));
        assert_eq!(output.len(), 485);
        assert_eq!(
            execute(Some(r#"{"op":"launch","bytes":[],"default":"x"}"#.into()))?,
            "bytes:5B50617468735D0D0A44656661756C74203D2078"
        );
        Ok(())
    }
}
