using System.Buffers.Binary;
using System.Globalization;
using System.Net;
using System.Net.Sockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using BadBuilder.Configuration;
using BadBuilder.Services;
using BadBuilder.Services.Disks;
using BadBuilder.UI;
using Spectre.Console;

namespace BadBuilder.Verification;

/// <summary>Characterization boundary for comparing the Rust port with the retained C# reference.</summary>
public static class PortOracle
{
    public static string Execute(string input)
    {
        JsonDocument document;
        try
        {
            document = JsonDocument.Parse(input);
        }
        catch (Exception exception) when (exception is JsonException or ArgumentNullException)
        {
            return "invalid-input";
        }

        using (document)
        {
            JsonElement root = document.RootElement;
            if (!ValidInput(root))
                return "invalid-input";

            try
            {
                return ExecuteOperation(root);
            }
            catch (Exception exception)
            {
                return "error:" + exception.GetType().FullName;
            }
        }
    }

    private static bool ValidInput(JsonElement root)
    {
        if (root.ValueKind != JsonValueKind.Object || !StringField(root, "op", nullable: false))
            return false;
        return root.GetProperty("op").GetString() switch
        {
            "normalize" or "fat_path" => StringField(root, "path", nullable: true),
            "sanitize" or "identifier" or "digest" => StringField(root, "value", nullable: true),
            "xbox" => StringField(root, "device", nullable: true) && StringArray(root, "parts"),
            "pinned" => StringField(root, "value", nullable: true) && StringField(root, "name", nullable: false),
            "disk_size" => IntegerField(root, "size", wide: true),
            "identity" => StringField(root, "device", nullable: true) &&
                StringField(root, "model", nullable: true) && StringField(root, "serial", nullable: true) &&
                StringField(root, "wwn", nullable: true) && StringField(root, "transport", nullable: true) &&
                IntegerField(root, "size", wide: true),
            "inventory" => StringField(root, "lsblk", nullable: false) &&
                StringField(root, "findmnt", nullable: false) && StringField(root, "swaps", nullable: false) &&
                StringArray(root, "protected") && OptionalStringMap(root, "stable"),
            "helper" => StringArray(root, "args") && StringField(root, "token", nullable: true),
            "archive" => StringField(root, "mode", nullable: false) &&
                root.GetProperty("mode").GetString() is "extract" or "twice" or "entries" or "entries_root" &&
                StringField(root, "id", nullable: false) && StringField(root, "bytes", nullable: false) &&
                root.GetProperty("bytes").GetString()!.Length % 2 == 0 && root.GetProperty("bytes").GetString()!.All(Uri.IsHexDigit) &&
                IntegerField(root, "max_entries", wide: false) && IntegerField(root, "max_bytes", wide: true) &&
                root.GetProperty("max_entries").GetInt32() >= 0 && root.GetProperty("max_bytes").GetInt64() >= 0,
            "install" => root.TryGetProperty("artifacts", out JsonElement artifacts) &&
                artifacts.ValueKind == JsonValueKind.Array && artifacts.EnumerateArray().All(ValidArtifact) &&
                ValidInstallSettings(root),
            "win_index" or "win_device" => StringField(root, "path", nullable: false),
            "win_select" => root.TryGetProperty("volumes", out JsonElement volumes) && volumes.ValueKind == JsonValueKind.Array &&
                volumes.EnumerateArray().All(volume => volume.ValueKind == JsonValueKind.Object &&
                    StringField(volume, "fs", nullable: true) && StringField(volume, "label", nullable: true) && StringArray(volume, "mounts")),
            "staged_launch" => ValidArtifacts(root) && IntegerField(root, "launch", wide: false) &&
                root.GetProperty("launch").GetInt32() >= 0 && root.GetProperty("launch").GetInt32() < root.GetProperty("artifacts").GetArrayLength() &&
                IntegerField(root, "bootstrap", wide: false) && root.GetProperty("bootstrap").GetInt32() >= -1 &&
                root.GetProperty("bootstrap").GetInt32() < root.GetProperty("artifacts").GetArrayLength() &&
                StringField(root, "entry", nullable: true) && StringField(root, "xbox", nullable: true),
            "peer_pressure" => ValidArtifacts(root) && root.TryGetProperty("entries", out JsonElement entries) &&
                entries.ValueKind == JsonValueKind.Array && entries.GetArrayLength() == root.GetProperty("artifacts").GetArrayLength() &&
                entries.EnumerateArray().All(entry => entry.ValueKind is JsonValueKind.String or JsonValueKind.Null) &&
                root.TryGetProperty("included", out JsonElement included) && included.ValueKind == JsonValueKind.Array &&
                included.GetArrayLength() == entries.GetArrayLength() &&
                included.EnumerateArray().All(value => value.ValueKind is JsonValueKind.True or JsonValueKind.False) &&
                IntegerField(root, "launch", wide: false) && root.GetProperty("launch").GetInt32() >= -1 &&
                root.GetProperty("launch").GetInt32() < entries.GetArrayLength() &&
                root.TryGetProperty("installer", out JsonElement installerFiles) && ValidFiles(installerFiles),
            "catalog_install" => IntegerField(root, "exploit", wide: false) && IntegerField(root, "bootstrap", wide: false) &&
                BooleanField(root, "firmware") && BooleanField(root, "homebrew") &&
                root.TryGetProperty("staging", out JsonElement staging) && staging.ValueKind == JsonValueKind.Object &&
                staging.EnumerateObject().All(item => ValidFiles(item.Value)) && ValidInstallSettings(root),
            "release" => root.TryGetProperty("releases", out JsonElement releases) && releases.ValueKind == JsonValueKind.Array &&
                releases.EnumerateArray().All(release => release.ValueKind == JsonValueKind.Object &&
                    StringField(release, "tag", nullable: false) && BooleanField(release, "draft") && BooleanField(release, "prerelease") &&
                    StringField(release, "created", nullable: false) && StringField(release, "published", nullable: true) &&
                    DateTimeOffset.TryParse(release.GetProperty("created").GetString(), CultureInfo.InvariantCulture, DateTimeStyles.None, out _) &&
                    (!release.TryGetProperty("published", out JsonElement published) || published.ValueKind == JsonValueKind.Null ||
                        DateTimeOffset.TryParse(published.GetString(), CultureInfo.InvariantCulture, DateTimeStyles.None, out _))) &&
                IntegerField(root, "policy", wide: false) && root.GetProperty("policy").GetInt32() is >= 0 and <= 2 &&
                StringField(root, "tag", nullable: true),
            "asset" => StringArray(root, "assets") && StringField(root, "pattern", nullable: false) && StringField(root, "name", nullable: false),
            "hash" => StringField(root, "name", nullable: false) && StringField(root, "actual", nullable: false) && StringField(root, "expected", nullable: true),
            "cached" => StringField(root, "id", nullable: false) && root.TryGetProperty("files", out JsonElement cachedFiles) &&
                ValidFiles(cachedFiles) && StringField(root, "manifest", nullable: true),
            "download" => root.TryGetProperty("artifacts", out JsonElement downloads) && downloads.ValueKind == JsonValueKind.Array &&
                downloads.EnumerateArray().All(artifact => artifact.ValueKind == JsonValueKind.Object &&
                    StringField(artifact, "id", nullable: false) && StringField(artifact, "name", nullable: false) &&
                    StringField(artifact, "local", nullable: true) && StringField(artifact, "url", nullable: true) &&
                    StringField(artifact, "sha256", nullable: true)) &&
                root.TryGetProperty("cache", out JsonElement cache) && cache.ValueKind == JsonValueKind.Object &&
                cache.EnumerateObject().All(item => ValidFiles(item.Value)) &&
                root.TryGetProperty("manifests", out JsonElement manifests) && manifests.ValueKind == JsonValueKind.Object &&
                manifests.EnumerateObject().All(item => item.Value.ValueKind == JsonValueKind.String) &&
                root.TryGetProperty("locals", out JsonElement locals) && ValidFiles(locals) &&
                root.TryGetProperty("approve", out JsonElement approve) && approve.ValueKind == JsonValueKind.Array &&
                approve.EnumerateArray().All(answer => answer.ValueKind is JsonValueKind.True or JsonValueKind.False),
            "cache_root" => StringField(root, "xdg", nullable: true) && StringField(root, "home", nullable: true),
            "which" => StringField(root, "name", nullable: false) && StringField(root, "path", nullable: true) &&
                root.TryGetProperty("files", out JsonElement whichFiles) && ValidFiles(whichFiles) && OptionalModes(root, "modes"),
            "sudo_id" => StringField(root, "text", nullable: true) && IntegerField(root, "expected", wide: true) &&
                root.GetProperty("expected").GetInt64() is >= 0 and <= uint.MaxValue,
            "run_root" => StringField(root, "name", nullable: false),
            "fetch" => StringField(root, "path", nullable: false) && BooleanField(root, "stale") &&
                (!root.TryGetProperty("length", out JsonElement fetchLength) || fetchLength.ValueKind == JsonValueKind.Null ||
                    fetchLength.ValueKind == JsonValueKind.Number && fetchLength.TryGetInt64(out long declared) && declared >= 0) &&
                root.TryGetProperty("responses", out JsonElement responses) && responses.ValueKind == JsonValueKind.Array &&
                responses.GetArrayLength() <= 64 && responses.EnumerateArray().All(response => response.ValueKind == JsonValueKind.Object &&
                    StringField(response, "head", nullable: false) && StringField(response, "body", nullable: false) &&
                    response.GetProperty("body").GetString()!.Length % 2 == 0 && response.GetProperty("body").GetString()!.All(Uri.IsHexDigit)),
            "erase" => IntegerField(root, "size", wide: true) && NullableInteger(root, "seed", 0, int.MaxValue),
            "layout" => IntegerField(root, "size", wide: true),
            "format" => IntegerField(root, "size", wide: true) && NullableInteger(root, "seed", 0, int.MaxValue) &&
                OptionalBoolean(root, "erase") &&
                NullableInteger(root, "gpt", 0, PrefillBytes - 8) && StringField(root, "mbr", nullable: true) &&
                (!root.TryGetProperty("mbr", out JsonElement mbr) || mbr.ValueKind == JsonValueKind.Null ||
                    mbr.GetString()!.Length == 1024 && mbr.GetString()!.All(Uri.IsHexDigit)),
            "launch" => ByteArray(root, "bytes") && StringField(root, "default", nullable: false),
            "catalog" => IntegerField(root, "exploit", wide: false) && IntegerField(root, "bootstrap", wide: false) &&
                BooleanField(root, "firmware") && BooleanField(root, "homebrew"),
            _ => false,
        };
    }

    private static string ExecuteOperation(JsonElement root)
    {
        string? Value(string name) => root.TryGetProperty(name, out JsonElement value) && value.ValueKind != JsonValueKind.Null
            ? value.GetString()
            : null;
        string Required(string name) => root.GetProperty(name).GetString()!;
        string[] Strings(string name) => [..root.GetProperty(name).EnumerateArray().Select(value => value.GetString()!)];

        switch (Required("op"))
        {
            case "normalize": return Text(PathSafety.NormalizeRelativePath(Value("path")!));
            case "sanitize": return Text(FileServices.SanitizeFatName(Value("value")!));
            case "identifier": return Text(FileServices.ValidateIdentifier(Value("value")!));
            case "fat_path":
                FileServices.ValidateFatRelativePath(Value("path")!);
                return "ok";
            case "xbox": return Text(XboxPath.Combine(Value("device")!, Strings("parts")));
            case "digest": return Text(GitHubReleaseClient.ParseDigest(Value("value")));
            case "pinned": return Text(GitHubReleaseClient.ValidatePinnedHash(Value("value"), Required("name")));
            case "disk_size": return DiskFormatter.IsSupportedDiskSize(root.GetProperty("size").GetInt64()) ? "bool:True" : "bool:False";
            case "identity":
            {
                string? device = Value("device");
                string? serial = Value("serial");
                string? wwn = Value("wwn");
                // The two verification runners use different temporary working directories.
                // Supply one explicit context for the relative-path fallback; the app API is unchanged.
                if (device is not null && !Path.IsPathFullyQualified(device) &&
                    string.IsNullOrWhiteSpace(serial) && string.IsNullOrWhiteSpace(wwn))
                    device = Path.GetFullPath(device, Path.GetTempPath());
                return Text(DiskIdentity.Create(device!, Value("model"), serial, wwn,
                    root.GetProperty("size").GetInt64(), Value("transport")).Fingerprint);
            }
            case "inventory":
            {
                // Stable /dev/disk/by-id names come from the input instead of the running system.
                Func<string, string?>? stable = root.TryGetProperty("stable", out JsonElement map) && map.ValueKind == JsonValueKind.Object
                    ? path => map.TryGetProperty(path, out JsonElement id) && id.ValueKind == JsonValueKind.String ? id.GetString() : null
                    : null;
                LinuxInventory inventory = LinuxDiskInventory.Parse(Required("lsblk"), Required("findmnt"), Required("swaps"), Strings("protected"), stable);
                return Text(string.Join('\n', inventory.EligibleDisks.Select(disk =>
                    disk.DevicePath + "#" + disk.Identity.Fingerprint + "#" +
                    string.Join(',', disk.Volumes.SelectMany(volume => volume.MountPoints)))));
            }
            case "helper":
            {
                HelperRequest request = LinuxDiskHelper.ParseRequest(Strings("args"), Value("token"));
                return Text(string.Join('|', request.Operation, request.Device, request.Fingerprint,
                    request.Uid.ToString(CultureInfo.InvariantCulture), request.Gid.ToString(CultureInfo.InvariantCulture),
                    request.Token, request.Mount, request.Workspace, request.Cache));
            }
            case "launch":
            {
                byte[] original = [..root.GetProperty("bytes").EnumerateArray().Select(value => (byte)value.GetInt32())];
                string temporary = Path.GetTempFileName();
                try
                {
                    File.WriteAllBytes(temporary, original);
                    _ = LaunchIniService.UpdateDefaultAsync(temporary, Required("default"), CancellationToken.None).GetAwaiter().GetResult();
                    return "bytes:" + Convert.ToHexString(File.ReadAllBytes(temporary));
                }
                finally
                {
                    File.Delete(temporary);
                }
            }
            case "catalog":
            {
                BuilderConfig config = new(root.GetProperty("homebrew").GetBoolean() ? ArtifactCatalog.Homebrew : [] )
                {
                    SelectedExploit = (ExploitOption)root.GetProperty("exploit").GetInt32(),
                    SelectedBootstrap = (BootstrapOption)root.GetProperty("bootstrap").GetInt32(),
                    FirmwareUpdateEnabled = root.GetProperty("firmware").GetBoolean(),
                };
                return Text(string.Join(',', ArtifactCatalog.GetSelectedArtifacts(config).Select(artifact => artifact.ID)));
            }
            case "archive":
                return ArchiveOperation(Required("mode"), Required("id"), Convert.FromHexString(Required("bytes")),
                    root.GetProperty("max_entries").GetInt32(), root.GetProperty("max_bytes").GetInt64());
            case "install":
            {
                ArtifactDefinition[] artifacts = [..root.GetProperty("artifacts").EnumerateArray().Select((artifact, index) =>
                    new ArtifactDefinition("a" + index.ToString(CultureInfo.InvariantCulture), artifact.GetProperty("name").GetString()!, "", "", null,
                        Operations(artifact.GetProperty("operations")), ArtifactPriority.Homebrew, null, Layout(artifact.GetProperty("layout"))))];
                JsonElement[] files = [..root.GetProperty("artifacts").EnumerateArray().Select(artifact => artifact.GetProperty("files"))];
                return RunInstall(artifacts, index => files[index], root);
            }
#pragma warning disable CA1416 // Pure helpers of the Windows backend; they call no Windows API.
            case "win_index":
                return Text(WindowsDiskBackend.ParseDiskIndex(Required("path")).ToString(CultureInfo.InvariantCulture));
            case "win_device":
                return Text(WindowsDiskBackend.ToDevicePath(Required("path")));
            case "win_select":
                return Text(WindowsDiskBackend.SelectPreparedDriveLetter([..root.GetProperty("volumes").EnumerateArray().Select(volume =>
                    new VolumeInfo("Disk #1, Partition #0", "part", OptionalString(volume, "fs"), OptionalString(volume, "label"),
                        [..volume.GetProperty("mounts").EnumerateArray().Select(mount => mount.GetString()!)]))]));
#pragma warning restore CA1416
            case "staged_launch":
            {
                ArtifactDefinition[] artifacts = Artifacts(root);
                return RunStaged(root, [..artifacts.Select((artifact, index) => (artifact, "a" + index.ToString(CultureInfo.InvariantCulture),
                    root.GetProperty("artifacts")[index].GetProperty("files")))], staged =>
                {
                    HomebrewEntry launch = new(artifacts[root.GetProperty("launch").GetInt32()], EntryPointRelativePath: Value("entry"));
                    string relative = LaunchIniService.ValidateStagedEntryPoint(staged, launch);
                    string xbox = Value("xbox") ?? XboxPath.Combine("Usb", [..relative.Split('/')]);
                    int bootstrap = root.GetProperty("bootstrap").GetInt32();
                    bool configured = LaunchIniService.ConfigureStagedLaunchAsync(staged, bootstrap < 0 ? "none" : artifacts[bootstrap].ID,
                        launch, xbox, CancellationToken.None).GetAwaiter().GetResult();
                    return relative + "\n" + xbox + "\n" + (configured ? "configured" : "absent");
                });
            }
            case "peer_pressure":
            {
                ArtifactDefinition[] artifacts = Artifacts(root);
                ArtifactDefinition installer = ArtifactCatalog.Exploits[ExploitOption.PeerPressure];
                (ArtifactDefinition, string, JsonElement)[] items =
                [
                    (installer, installer.ID, root.GetProperty("installer")),
                    ..artifacts.Select((artifact, index) => (artifact, "a" + index.ToString(CultureInfo.InvariantCulture),
                        root.GetProperty("artifacts")[index].GetProperty("files"))),
                ];
                return RunStaged(root, items, staged =>
                {
                    BuilderConfig config = new([]) { SelectedExploit = ExploitOption.PeerPressure };
                    HomebrewEntry[] entries = [..artifacts.Select((artifact, index) =>
                        new HomebrewEntry(artifact, EntryPointRelativePath: root.GetProperty("entries")[index].GetString()))];
                    for (int index = 0; index < entries.Length; index++)
                    {
                        if (root.GetProperty("included")[index].GetBoolean())
                            config.Homebrew.Add(entries[index]);
                    }
                    int launch = root.GetProperty("launch").GetInt32();
                    if (launch >= 0)
                        config.LaunchHomebrew = entries[launch];
                    return string.Join('\n', PeerPressureHomebrewService.PrepareArtifacts(config, staged).Select(item =>
                        item.Artifact.ID + "@" + Path.GetFileName(item.StagingPath) + string.Concat((item.Artifact.Operations ?? []).Select(operation =>
                            "\n  " + string.Join('|', ((int)operation.Kind).ToString(CultureInfo.InvariantCulture), operation.DestinationPath,
                                operation.SourcePath ?? "-", Convert.ToHexString(Encoding.UTF8.GetBytes(operation.Contents ?? "")),
                                string.Join(',', operation.AllowedOverwritePaths ?? []), string.Join(',', operation.OptionalOverwritePaths ?? []))))));
                });
            }
            case "catalog_install":
            {
                BuilderConfig config = new(root.GetProperty("homebrew").GetBoolean() ? ArtifactCatalog.Homebrew : [])
                {
                    SelectedExploit = (ExploitOption)root.GetProperty("exploit").GetInt32(),
                    SelectedBootstrap = (BootstrapOption)root.GetProperty("bootstrap").GetInt32(),
                    FirmwareUpdateEnabled = root.GetProperty("firmware").GetBoolean(),
                };
                ArtifactDefinition[] artifacts = [..ArtifactCatalog.GetSelectedArtifacts(config)];
                JsonElement staging = root.GetProperty("staging");
                return RunInstall(artifacts, index =>
                    staging.TryGetProperty(artifacts[index].ID, out JsonElement files) ? files : default, root);
            }
            case "release":
            {
                GitHubReleaseInfo[] releases = [..root.GetProperty("releases").EnumerateArray().Select(release => new GitHubReleaseInfo(
                    release.GetProperty("tag").GetString()!, release.GetProperty("draft").GetBoolean(), release.GetProperty("prerelease").GetBoolean(),
                    DateTimeOffset.Parse(release.GetProperty("created").GetString()!, CultureInfo.InvariantCulture),
                    OptionalString(release, "published") is string published ? DateTimeOffset.Parse(published, CultureInfo.InvariantCulture) : null,
                    []))];
                GitHubReleaseSource source = new("owner", "repo", "*", (ReleaseSelectionPolicy)root.GetProperty("policy").GetInt32(), Value("tag"));
                return Text(GitHubReleaseClient.SelectRelease(releases, source).TagName);
            }
            case "asset":
                return Text(GitHubReleaseClient.SelectAsset(
                    [..Strings("assets").Select(name => new GitHubAssetInfo(name, "", 0, null))], Required("pattern"), Required("name")).Name);
            case "hash":
                DownloadService.EnsureHashMatches(Required("name"), Required("actual"), Value("expected"));
                return "ok";
            case "cached":
            {
                string work = Directory.CreateTempSubdirectory("portoracle-").FullName;
                try
                {
                    string downloads = Path.Combine(work, "downloads");
                    string folder = Path.Combine(downloads, "artifact");
                    WriteFiles(folder, root.GetProperty("files"), work);
                    if (Value("manifest") is string manifest)
                    {
                        Directory.CreateDirectory(folder);
                        File.WriteAllText(Path.Combine(folder, "download-manifest.json"), manifest.Replace("<work>", work, StringComparison.Ordinal));
                    }
                    ArtifactDefinition artifact = new(Required("id"), "Artifact", "", "", null);
                    string? cached = DownloadService.GetCachedArchivePathAsync(artifact, downloads, CancellationToken.None).GetAwaiter().GetResult();
                    return cached is null ? "null" : Text(cached.Replace(work, "<work>", StringComparison.Ordinal));
                }
                finally
                {
                    Directory.Delete(work, recursive: true);
                }
            }
            case "download": return RunDownload(root);
            case "cache_root": return CacheRootCase(Value("xdg"), Value("home"));
            case "fetch": return RunFetch(root);
            case "which":
            {
                string work = Directory.CreateTempSubdirectory("portoracle-").FullName;
                string? saved = Environment.GetEnvironmentVariable("PATH");
                try
                {
                    WriteFiles(work, root.GetProperty("files"), work);
                    if (!OperatingSystem.IsWindows() &&
                        root.TryGetProperty("modes", out JsonElement modes) && modes.ValueKind == JsonValueKind.Object)
                    {
                        foreach (JsonProperty mode in modes.EnumerateObject())
                            File.SetUnixFileMode(Path.Combine(work, mode.Name), (UnixFileMode)mode.Value.GetInt32());
                    }
                    Environment.SetEnvironmentVariable("PATH", Value("path")?.Replace("<work>", work, StringComparison.Ordinal));
                    string found = ProcessRunner.RequireExecutable(Required("name").Replace("<work>", work, StringComparison.Ordinal));
                    return Text(Masked(found.Replace(work, "<work>", StringComparison.Ordinal)));
                }
                finally
                {
                    Environment.SetEnvironmentVariable("PATH", saved);
                    Directory.Delete(work, recursive: true);
                }
            }
            case "sudo_id":
                return uint.TryParse(Value("text"), NumberStyles.None, CultureInfo.InvariantCulture, out uint id) &&
                    id == root.GetProperty("expected").GetInt64() ? "bool:True" : "bool:False";
            case "run_root":
            {
                string name = Required("name");
                string path = Path.Combine(Path.GetTempPath(), name);
                bool created = !name.Contains('/', StringComparison.Ordinal) && !name.Contains("..", StringComparison.Ordinal) && name.Length > 0;
                if (created)
                    Directory.CreateDirectory(path);
                try
                {
                    AppPaths.DeleteRunRoot(path);
                    return "ok:" + (Directory.Exists(path) ? "kept" : "gone");
                }
                catch (Exception exception)
                {
                    return "error:" + exception.GetType().FullName + ":" + (Directory.Exists(path) ? "kept" : "gone");
                }
                finally
                {
                    if (created && Directory.Exists(path))
                        Directory.Delete(path, recursive: true);
                }
            }
            case "format":
                return FormatImage(root.GetProperty("size").GetInt64(), OptionalInt(root, "seed"), Value("mbr"), OptionalInt(root, "gpt"),
                    root.TryGetProperty("erase", out JsonElement erase) && erase.ValueKind == JsonValueKind.True);
            case "erase":
                return EraseImage(root.GetProperty("size").GetInt64(), OptionalInt(root, "seed"));
            case "layout":
                return DiskFormatter.TryGetFat32Layout(root.GetProperty("size").GetInt64(), out DiskFormatter.Fat32Layout layout)
                    ? Text(string.Join(',',
                        layout.Heads.ToString(CultureInfo.InvariantCulture), layout.Cylinders.ToString(CultureInfo.InvariantCulture),
                        layout.SectorCount.ToString(CultureInfo.InvariantCulture), layout.SectorsPerCluster.ToString(CultureInfo.InvariantCulture),
                        layout.ClusterSize.ToString(CultureInfo.InvariantCulture), layout.FatSizeSectors.ToString(CultureInfo.InvariantCulture),
                        layout.DataSectors.ToString(CultureInfo.InvariantCulture), layout.TotalDataClusters.ToString(CultureInfo.InvariantCulture)))
                    : "bool:False";
            default: return "invalid-input";
        }
    }

    // Extracts or scans an archive written to a fresh folder; a failed extraction also reports
    // whether it left anything in the staging folder.
    private static string ArchiveOperation(string mode, string id, byte[] bytes, int maxEntries, long maxBytes)
    {
        string work = Directory.CreateTempSubdirectory("portoracle-").FullName;
        try
        {
            string archive = Path.Combine(work, "input.bin");
            File.WriteAllBytes(archive, bytes);
            if (mode is "entries" or "entries_root")
                return Text(string.Join('\n', ArchiveService.FindEntryPoints(archive, mode == "entries_root")));
            string staging = Path.Combine(work, "staging");
            Directory.CreateDirectory(staging);
            ArchiveExtractionLimits limits = new(maxEntries, maxBytes, long.MaxValue, long.MaxValue);
            try
            {
                string extracted = ArchiveService.ExtractAsync(id, archive, staging, limits, CancellationToken.None).GetAwaiter().GetResult();
                if (mode == "twice")
                    ArchiveService.ExtractAsync(id, archive, staging, limits, CancellationToken.None).GetAwaiter().GetResult();
                return Text(Path.GetRelativePath(staging, extracted) + "\n" + DescribeTree(extracted));
            }
            catch (Exception exception)
            {
                bool left = Directory.EnumerateFileSystemEntries(staging).Any();
                return "error:" + exception.GetType().FullName + (left ? "+left" : "");
            }
        }
        finally
        {
            Directory.Delete(work, recursive: true);
        }
    }

    private static string DescribeTree(string root) => string.Join('\n',
        Directory.EnumerateFileSystemEntries(root, "*", SearchOption.AllDirectories)
            .Select(path => (Path: path, Relative: Path.GetRelativePath(root, path)))
            .OrderBy(entry => entry.Relative, StringComparer.Ordinal)
            .Select(entry => Directory.Exists(entry.Path)
                ? "d:" + entry.Relative
                : "f:" + entry.Relative + ":" + new FileInfo(entry.Path).Length.ToString(CultureInfo.InvariantCulture) + ":" +
                    Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(entry.Path)))));

    // Stages each artifact's files, plans the installation and runs it into an empty folder. The app
    // reports every planning or copy failure the same way ("Installation failed: ..."), so a failure
    // is reported as such rather than by exception type.
    private static string RunInstall(ArtifactDefinition[] artifacts, Func<int, JsonElement> files, JsonElement root)
    {
        string work = Directory.CreateTempSubdirectory("portoracle-").FullName;
        try
        {
            List<(ArtifactDefinition Artifact, string StagingPath)> staged = [];
            for (int index = 0; index < artifacts.Length; index++)
            {
                string staging = Path.Combine(work, "staging", artifacts[index].ID);
                Directory.CreateDirectory(staging);
                JsonElement list = files(index);
                if (list.ValueKind == JsonValueKind.Array)
                {
                    foreach (JsonElement file in list.EnumerateArray())
                    {
                        string path = Path.GetFullPath(Path.Combine(staging, file[0].GetString()!));
                        if (file[1].ValueKind == JsonValueKind.Null)
                        {
                            Directory.CreateDirectory(path);
                            continue;
                        }
                        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
                        File.WriteAllText(path, file[1].GetString(), new UTF8Encoding(false));
                    }
                }
                staged.Add((artifacts[index], staging));
            }
            InstallPlan plan;
            try
            {
                plan = InstallService.BuildPlan(staged, Operations(root.GetProperty("extra")), root.GetProperty("capacity").GetInt64());
            }
            catch (Exception)
            {
                return "error:install";
            }
            string Source(PlannedInstallAction action) => action.Kind == PlannedActionKind.CopyFile && action.SourcePath is not null
                ? Path.GetRelativePath(work, action.SourcePath).Replace(Path.DirectorySeparatorChar, '/')
                : action.SourcePath ?? "";
            List<string> lines = [..plan.Actions
                .Select(action => string.Join('|', action.Kind.ToString(), action.DestinationRelativePath,
                    action.Size.ToString(CultureInfo.InvariantCulture), Source(action), Convert.ToHexString(action.Contents ?? [])))
                .Order(StringComparer.Ordinal)];
            lines.Insert(0, "required=" + plan.RequiredBytes.ToString(CultureInfo.InvariantCulture));
            if (root.GetProperty("execute").GetBoolean())
            {
                string target = Path.Combine(work, "target");
                Directory.CreateDirectory(target);
                try
                {
                    // The target is a plain folder standing in for the mounted stick; "lost" unmounts
                    // it after the first check, as an automounter can mid-copy.
                    string? mount = root.TryGetProperty("mount", out JsonElement mountValue) ? mountValue.GetString() : null;
                    int checks = 0;
                    bool IsMounted(string _) => mount switch
                    {
                        "unmounted" => false,
                        "lost" => ++checks == 1,
                        _ => true,
                    };
                    InstallService.ExecuteAsync(plan, target, IsMounted, CancellationToken.None).GetAwaiter().GetResult();
                }
                catch (Exception)
                {
                    return "error:execute";
                }
                lines.Add("--");
                lines.Add(DescribeTree(target));
            }
            return Text(string.Join('\n', lines));
        }
        finally
        {
            Directory.Delete(work, recursive: true);
        }
    }

    // Downloads through the app's own HttpClient from a local server that answers each connection
    // with the next scripted raw response, then reports the hash, leftover files and the requests.
    // Every failure ends in the app's "Installation failed" handler, so it is reported as such.
    private static string RunFetch(JsonElement root)
    {
        string work = Directory.CreateTempSubdirectory("portoracle-").FullName;
        TcpListener listener = new(IPAddress.Loopback, 0);
        listener.Start();
        try
        {
            string server = "http://127.0.0.1:" + ((IPEndPoint)listener.LocalEndpoint).Port.ToString(CultureInfo.InvariantCulture);
            (byte[] Head, byte[] Body)[] responses = [..root.GetProperty("responses").EnumerateArray().Select(response => (
                Encoding.ASCII.GetBytes(response.GetProperty("head").GetString()!.Replace("<base>", server, StringComparison.Ordinal)),
                Convert.FromHexString(response.GetProperty("body").GetString()!)))];
            List<string> requests = [];
            using CancellationTokenSource stop = new();
            Task serving = Task.Run(() => Serve(listener, responses, requests, stop.Token));
            string target = Path.Combine(work, "release.zip");
            if (root.GetProperty("stale").GetBoolean())
                File.WriteAllText(target + ".partial", "stale");
            long? length = root.TryGetProperty("length", out JsonElement declared) && declared.ValueKind == JsonValueKind.Number
                ? declared.GetInt64()
                : null;
            ArtifactReference reference = new("v1", "release.zip", server + root.GetProperty("path").GetString(), null, "test", length);
            HttpClient client = (HttpClient)typeof(DownloadService)
                .GetField("HttpClient", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static)!
                .GetValue(null)!;
            string outcome;
            try
            {
                outcome = "hash:" + DownloadService.DownloadToPartialAsync(client, reference, target, CancellationToken.None).GetAwaiter().GetResult();
            }
            catch (Exception)
            {
                outcome = "error";
            }
            stop.Cancel();
            listener.Stop();
            try
            {
                serving.Wait(TimeSpan.FromSeconds(10));
            }
            catch (AggregateException)
            {
            }
            lock (requests)
            {
                return Text(string.Join('\n', [outcome, "partial=" + File.Exists(target + ".partial"), "target=" + File.Exists(target), ..requests]));
            }
        }
        finally
        {
            listener.Stop();
            Directory.Delete(work, recursive: true);
        }
    }

    private static void Serve(TcpListener listener, (byte[] Head, byte[] Body)[] responses, List<string> requests, CancellationToken stop)
    {
        foreach ((byte[] head, byte[] body) in responses)
        {
            TcpClient connection;
            try
            {
                connection = listener.AcceptTcpClientAsync(stop).AsTask().GetAwaiter().GetResult();
            }
            catch (Exception)
            {
                return;
            }
            using (connection)
            {
                NetworkStream stream = connection.GetStream();
                stream.ReadTimeout = 5000;
                byte[] buffer = new byte[65536];
                int length = 0;
                try
                {
                    while (length < buffer.Length && buffer.AsSpan(0, length).IndexOf("\r\n\r\n"u8) < 0)
                    {
                        int read = stream.Read(buffer, length, buffer.Length - length);
                        if (read == 0)
                            break;
                        length += read;
                    }
                    string[] lines = Encoding.ASCII.GetString(buffer, 0, length).Split("\r\n");
                    string agent = lines.FirstOrDefault(line => line.StartsWith("User-Agent:", StringComparison.OrdinalIgnoreCase))?["User-Agent:".Length..].Trim() ?? "";
                    lock (requests)
                        requests.Add(lines[0] + " ua=" + agent);
                    stream.Write(head);
                    stream.Write(body);
                    stream.Flush();
                    connection.Client.Shutdown(SocketShutdown.Send);
                }
                catch (IOException)
                {
                }
            }
        }
        // Nothing more is scripted: refuse further connections instead of leaving them unanswered.
        listener.Stop();
    }

    // A path that depends on where the process runs, written the same way on both sides.
    private static string Masked(string path)
    {
        string current = Directory.GetCurrentDirectory();
        return path.StartsWith(current + "/", StringComparison.Ordinal) ? "<cwd>" + path[current.Length..] : path;
    }

    // AppPaths.GetCacheRoot under the given XDG_CACHE_HOME and HOME (null unsets them; .NET
    // also unsets an empty value). A home taken from the passwd entry is written as /<passwd>.
    private static string CacheRootCase(string? xdg, string? home)
    {
        string? savedXdg = Environment.GetEnvironmentVariable("XDG_CACHE_HOME");
        string? savedHome = Environment.GetEnvironmentVariable("HOME");
        try
        {
            Environment.SetEnvironmentVariable("HOME", null);
            string passwd = Path.GetFullPath(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.UserProfile), ".cache", "badbuilder"));
            Environment.SetEnvironmentVariable("XDG_CACHE_HOME", xdg);
            Environment.SetEnvironmentVariable("HOME", home);
            string result = (string)typeof(AppPaths)
                .GetMethod("GetCacheRoot", System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static)!
                .Invoke(null, null)!;
            return Text(string.IsNullOrEmpty(home) && result == passwd ? "/<passwd>/.cache/badbuilder" : Masked(result));
        }
        finally
        {
            Environment.SetEnvironmentVariable("XDG_CACHE_HOME", savedXdg);
            Environment.SetEnvironmentVariable("HOME", savedHome);
        }
    }

    private static void WriteFiles(string folder, JsonElement list, string work)
    {
        foreach (JsonElement file in list.EnumerateArray())
        {
            string path = Path.GetFullPath(Path.Combine(folder, file[0].GetString()!));
            if (file[1].ValueKind == JsonValueKind.Null)
            {
                Directory.CreateDirectory(path);
                continue;
            }
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            File.WriteAllText(path, file[1].GetString()!.Replace("<work>", work, StringComparison.Ordinal), new UTF8Encoding(false));
        }
    }

    // Runs the offline download stage: local archives and cached ones, with scripted approval
    // answers. Every failure ends in the app's "Installation failed" handler, so it is reported as such.
    private static string RunDownload(JsonElement root)
    {
        string work = Directory.CreateTempSubdirectory("portoracle-").FullName;
        IAnsiConsole console = AnsiConsole.Console;
        try
        {
            string downloads = Path.Combine(work, "downloads");
            WriteFiles(Path.Combine(work, "local"), root.GetProperty("locals"), work);
            foreach (JsonProperty item in root.GetProperty("cache").EnumerateObject())
                WriteFiles(Path.Combine(downloads, item.Name), item.Value, work);
            foreach (JsonProperty item in root.GetProperty("manifests").EnumerateObject())
            {
                Directory.CreateDirectory(Path.Combine(downloads, item.Name));
                File.WriteAllText(Path.Combine(downloads, item.Name, "download-manifest.json"),
                    item.Value.GetString()!.Replace("<work>", work, StringComparison.Ordinal));
            }
            ArtifactDefinition[] artifacts = [..root.GetProperty("artifacts").EnumerateArray().Select(artifact => new ArtifactDefinition(
                artifact.GetProperty("id").GetString()!, artifact.GetProperty("name").GetString()!, "", "",
                OptionalString(artifact, "url") is string url ? new DirectSource(url, OptionalString(artifact, "sha256")) : null,
                LocalArchivePath: OptionalString(artifact, "local") is string local ? Path.Combine(work, "local", local) : null))];
            bool[] answers = [..root.GetProperty("approve").EnumerateArray().Select(answer => answer.GetBoolean())];
            List<string> lines = [];
            int asked = 0;
            bool Approve(UntrustedArtifact warning)
            {
                lines.Add(string.Join('|', "warn", warning.DisplayName, warning.Source, warning.Release, warning.Asset, warning.SHA256,
                    warning.BytesChanged ? "changed" : "same"));
                return asked < answers.Length && answers[asked++];
            }
            // Records each request for a local archive and offers none.
            Dictionary<string, string> Prompt(IReadOnlyList<ArchivePathEntry> entries)
            {
                lines.AddRange(entries.Select(entry => "prompt|" + entry.ArtifactID));
                return [];
            }
            AnsiConsole.Console = AnsiConsole.Create(new AnsiConsoleSettings { Out = new AnsiConsoleOutput(TextWriter.Null) });
            DownloadResult result;
            try
            {
                result = DownloadService.DownloadAsync(artifacts, downloads, CancellationToken.None, Approve, Prompt).GetAwaiter().GetResult();
            }
            catch (Exception)
            {
                lines.Add("error:download");
                return Text(string.Join('\n', lines));
            }
            lines.Insert(0, "count=" + result.DownloadedCount.ToString(CultureInfo.InvariantCulture));
            lines.AddRange(result.Artifacts.Select(item => item.Artifact.ID + "|" + item.ArchivePath.Replace(work, "<work>", StringComparison.Ordinal)));
            lines.Add("--");
            lines.AddRange(Directory.EnumerateFiles(downloads, "*", SearchOption.AllDirectories)
                .Select(path => (Path: path, Relative: Path.GetRelativePath(downloads, path)))
                .OrderBy(entry => entry.Relative, StringComparer.Ordinal)
                .Select(entry => Path.GetFileName(entry.Path) == "download-manifest.json"
                    ? "m:" + entry.Relative + ":" + DescribeManifest(File.ReadAllText(entry.Path), work)
                    : "f:" + entry.Relative + ":" + Convert.ToHexString(SHA256.HashData(File.ReadAllBytes(entry.Path)))));
            return Text(string.Join('\n', lines));
        }
        finally
        {
            AnsiConsole.Console = console;
            Directory.Delete(work, recursive: true);
        }
    }

    // The manifest's fields in file order, the clock masked: names and values are the on-disk contract.
    private static string DescribeManifest(string text, string work)
    {
        using JsonDocument document = JsonDocument.Parse(text);
        return string.Join(';', document.RootElement.EnumerateObject().Select(property => property.Name + "=" + (
            property.Name == "UpdatedAtUtc" ? "<time>"
            : property.Value.ValueKind == JsonValueKind.Null ? "null"
            : property.Value.ToString().Replace(work, "<work>", StringComparison.Ordinal))));
    }

    private static InstallOperation[] Operations(JsonElement operations) =>
    [
        ..operations.EnumerateArray().Select(operation => new InstallOperation(
            (InstallOperationKind)operation.GetProperty("kind").GetInt32(),
            operation.GetProperty("dest").GetString()!,
            OptionalString(operation, "source"),
            OptionalString(operation, "contents"),
            operation.TryGetProperty("allowed", out JsonElement allowed) && allowed.ValueKind == JsonValueKind.Array
                ? [..allowed.EnumerateArray().Select(value => value.GetString()!)]
                : null,
            operation.TryGetProperty("optional", out JsonElement optional) && optional.ValueKind == JsonValueKind.Array
                ? [..optional.EnumerateArray().Select(value => value.GetString()!)]
                : null)),
    ];

    private static ArchiveLayout? Layout(JsonElement layout) => layout.ValueKind == JsonValueKind.Null
        ? null
        : new ArchiveLayout(
            layout.TryGetProperty("required", out JsonElement required) && required.ValueKind == JsonValueKind.Array
                ? [..required.EnumerateArray().Select(value => value.GetString()!)]
                : null,
            layout.GetProperty("single").GetBoolean());

    private static string? OptionalString(JsonElement root, string name) =>
        root.TryGetProperty(name, out JsonElement value) && value.ValueKind == JsonValueKind.String ? value.GetString() : null;

    private static bool ValidArtifacts(JsonElement root) =>
        root.TryGetProperty("artifacts", out JsonElement artifacts) && artifacts.ValueKind == JsonValueKind.Array &&
        artifacts.EnumerateArray().All(ValidArtifact);

    private static ArtifactDefinition[] Artifacts(JsonElement root) =>
    [
        ..root.GetProperty("artifacts").EnumerateArray().Select((artifact, index) =>
            new ArtifactDefinition("a" + index.ToString(CultureInfo.InvariantCulture), artifact.GetProperty("name").GetString()!, "", "", null,
                Operations(artifact.GetProperty("operations")), ArtifactPriority.Homebrew, null, Layout(artifact.GetProperty("layout")))),
    ];

    // Stages each item's files under staging/<folder>, runs the operation on the staged list and
    // describes the staging tree afterwards. Every failure is reported alike, as the app shows it.
    private static string RunStaged(
        JsonElement root,
        IReadOnlyList<(ArtifactDefinition Artifact, string Folder, JsonElement Files)> items,
        Func<IReadOnlyList<(ArtifactDefinition Artifact, string StagingPath)>, string> operation)
    {
        string work = Directory.CreateTempSubdirectory("portoracle-").FullName;
        try
        {
            string stagingRoot = Path.Combine(work, "staging");
            List<(ArtifactDefinition Artifact, string StagingPath)> staged = [];
            foreach ((ArtifactDefinition artifact, string folder, JsonElement files) in items)
            {
                string staging = Path.Combine(stagingRoot, folder);
                Directory.CreateDirectory(staging);
                WriteFiles(staging, files, work);
                staged.Add((artifact, staging));
            }
            string result;
            try
            {
                result = operation(staged);
            }
            catch (Exception)
            {
                return "error:operation";
            }
            return Text(result.Replace(work, "<work>", StringComparison.Ordinal) + "\n--\n" + DescribeTree(stagingRoot));
        }
        finally
        {
            Directory.Delete(work, recursive: true);
        }
    }

    private static bool ValidInstallSettings(JsonElement root) =>
        root.TryGetProperty("extra", out JsonElement extra) && ValidOperations(extra) &&
        IntegerField(root, "capacity", wide: true) && root.GetProperty("capacity").GetInt64() >= 0 && BooleanField(root, "execute") &&
        StringField(root, "mount", nullable: true) &&
        (!root.TryGetProperty("mount", out JsonElement mount) || mount.ValueKind == JsonValueKind.Null ||
            mount.GetString() is "mounted" or "unmounted" or "lost");

    private static bool ValidOperations(JsonElement operations) =>
        operations.ValueKind == JsonValueKind.Array && operations.EnumerateArray().All(operation =>
            operation.ValueKind == JsonValueKind.Object &&
            operation.TryGetProperty("kind", out JsonElement kind) && kind.ValueKind == JsonValueKind.Number &&
            kind.TryGetInt32(out int number) && number is >= 0 and <= 3 &&
            StringField(operation, "dest", nullable: false) && StringField(operation, "source", nullable: true) &&
            StringField(operation, "contents", nullable: true) &&
            (!operation.TryGetProperty("allowed", out JsonElement allowed) || allowed.ValueKind == JsonValueKind.Null ||
                StringArray(operation, "allowed")) &&
            (!operation.TryGetProperty("optional", out JsonElement optional) || optional.ValueKind == JsonValueKind.Null ||
                StringArray(operation, "optional")));

    private static bool ValidArtifact(JsonElement artifact) =>
        artifact.ValueKind == JsonValueKind.Object && StringField(artifact, "name", nullable: false) &&
        artifact.TryGetProperty("operations", out JsonElement operations) && ValidOperations(operations) &&
        artifact.TryGetProperty("layout", out JsonElement layout) &&
        (layout.ValueKind == JsonValueKind.Null || layout.ValueKind == JsonValueKind.Object && BooleanField(layout, "single") &&
            (!layout.TryGetProperty("required", out JsonElement required) || required.ValueKind == JsonValueKind.Null ||
                StringArray(layout, "required"))) &&
        artifact.TryGetProperty("files", out JsonElement files) && ValidFiles(files);

    // Staged files are [relative path, text or null for a folder]; a path must stay inside its folder.
    private static bool ValidFiles(JsonElement files) =>
        files.ValueKind == JsonValueKind.Array && files.EnumerateArray().All(file =>
            file.ValueKind == JsonValueKind.Array && file.GetArrayLength() == 2 &&
            file[0].ValueKind == JsonValueKind.String && (file[1].ValueKind is JsonValueKind.String or JsonValueKind.Null) &&
            file[0].GetString()!.Length > 0 && !Path.IsPathRooted(file[0].GetString()) &&
            !file[0].GetString()!.Split('/').Any(part => part is "" or "." or ".."));

    // Earlier contents of the stick: the formatter keeps some of them and reads its geometry from them.
    private const int PrefillBytes = 128 * 1024;

    // Formats a sparse image and returns the metadata sectors a console reads, so any geometry
    // difference between formatters shows up as differing bytes.
    private static string FormatImage(long size, int? seed, string? mbr, int? gpt, bool erase)
    {
        string temporary = Path.GetTempFileName();
        try
        {
            using FileStream stream = new(temporary, FileMode.Open, FileAccess.ReadWrite, FileShare.None);
            if (DiskFormatter.IsSupportedDiskSize(size))
            {
                stream.SetLength(size);
                byte[] previous = new byte[PrefillBytes];
                if (seed is int value)
                {
                    for (int index = 0; index < previous.Length; index++)
                        previous[index] = (byte)((index * 167 + value * 31 + (index >> 9)) & 0xFF);
                }
                if (mbr is not null)
                    Convert.FromHexString(mbr).CopyTo(previous, 0);
                if (gpt is int offset)
                    "EFI PART"u8.CopyTo(previous.AsSpan(offset));
                stream.Write(previous);
                stream.Position = 0;
            }
            if (erase)
                DiskFormatter.EraseSignatures(stream, size);
            DiskFormatter.FormatFat32(stream, size);
            return "format:" + DescribeImage(stream);
        }
        finally
        {
            File.Delete(temporary);
        }
    }

    // Fills both ends of a sparse image with earlier contents, erases the signatures and returns
    // digests of both ends, so a difference in what is cleared shows up.
    private static string EraseImage(long size, int? seed)
    {
        const int Window = 3 * 1024 * 1024;
        string temporary = Path.GetTempFileName();
        try
        {
            using FileStream stream = new(temporary, FileMode.Open, FileAccess.ReadWrite, FileShare.None);
            long window = 0;
            if (DiskFormatter.IsSupportedDiskSize(size))
            {
                stream.SetLength(size);
                window = Math.Min(Window, size);
                byte[] previous = new byte[window];
                int value = seed ?? 1;
                for (int index = 0; index < previous.Length; index++)
                    previous[index] = (byte)((index * 167 + value * 31 + (index >> 9)) & 0xFF);
                stream.Position = 0;
                stream.Write(previous);
                stream.Position = size - window;
                stream.Write(previous);
            }
            DiskFormatter.EraseSignatures(stream, size);
            byte[] head = new byte[window];
            byte[] tail = new byte[window];
            stream.Position = 0;
            stream.ReadExactly(head);
            stream.Position = size - window;
            stream.ReadExactly(tail);
            return "erase:" + Convert.ToHexString(SHA256.HashData(head)) + ":" + Convert.ToHexString(SHA256.HashData(tail));
        }
        finally
        {
            File.Delete(temporary);
        }
    }

    private static string DescribeImage(Stream stream)
    {
        byte[] Sectors(long lba, long count)
        {
            byte[] sectors = new byte[checked(count * 512)];
            stream.Position = checked(lba * 512);
            stream.ReadExactly(sectors);
            return sectors;
        }
        byte[] mbr = Sectors(0, 1);
        long start = BinaryPrimitives.ReadUInt32LittleEndian(mbr.AsSpan(454, 4));
        byte[] boot = Sectors(start, 1);
        long perCluster = boot[13];
        long reserved = BinaryPrimitives.ReadUInt16LittleEndian(boot.AsSpan(14, 2));
        long fats = boot[16];
        long fatSize = BinaryPrimitives.ReadUInt32LittleEndian(boot.AsSpan(36, 4));
        long rootCluster = BinaryPrimitives.ReadUInt32LittleEndian(boot.AsSpan(44, 4));
        long info = BinaryPrimitives.ReadUInt16LittleEndian(boot.AsSpan(48, 2));
        long backup = BinaryPrimitives.ReadUInt16LittleEndian(boot.AsSpan(50, 2));
        long data = start + reserved + fats * fatSize;
        List<long> sectors = [0, start, start + info, start + backup, start + backup + info];
        for (long fat = 0; fat < fats; fat++)
            sectors.Add(start + reserved + fat * fatSize);
        sectors.Add(data + (rootCluster - 2) * perCluster);
        // The volume serial comes from the clock; everything else must match.
        long[] serials = [start * 512 + 67, (start + backup) * 512 + 67];
        byte[] Masked(long lba, long count)
        {
            byte[] bytes = Sectors(lba, count);
            foreach (long serial in serials)
            {
                long at = serial - lba * 512;
                if (at >= 0 && at + 4 <= bytes.Length)
                    bytes.AsSpan((int)at, 4).Clear();
            }
            return bytes;
        }
        string head = Convert.ToHexString(SHA256.HashData(Masked(0, start + reserved)));
        return string.Join(',', [
            "len=" + stream.Length.ToString(CultureInfo.InvariantCulture),
            "head=" + head,
            ..sectors.Select(lba => lba.ToString(CultureInfo.InvariantCulture) + "=" + Convert.ToHexString(Masked(lba, 1))),
        ]);
    }

    private static string Text(string? value)
    {
        if (value is null)
            return "null";
        // Encoding.Unicode.GetBytes replaces lone surrogates, while this oracle must retain every code unit.
        byte[] bytes = new byte[value.Length * 2];
        for (int index = 0; index < value.Length; index++)
        {
            bytes[index * 2] = (byte)value[index];
            bytes[index * 2 + 1] = (byte)(value[index] >> 8);
        }
        return "text:" + Convert.ToHexString(bytes);
    }

    private static bool StringField(JsonElement root, string name, bool nullable) =>
        root.TryGetProperty(name, out JsonElement value)
            ? value.ValueKind == JsonValueKind.String || nullable && value.ValueKind == JsonValueKind.Null
            : nullable;

    private static bool StringArray(JsonElement root, string name) =>
        root.TryGetProperty(name, out JsonElement array) && array.ValueKind == JsonValueKind.Array &&
        array.EnumerateArray().All(value => value.ValueKind == JsonValueKind.String);

    private static bool ByteArray(JsonElement root, string name) =>
        root.TryGetProperty(name, out JsonElement array) && array.ValueKind == JsonValueKind.Array &&
        array.EnumerateArray().All(value => value.ValueKind == JsonValueKind.Number && value.TryGetInt32(out int number) && number is >= 0 and <= 255);

    private static bool IntegerField(JsonElement root, string name, bool wide) =>
        root.TryGetProperty(name, out JsonElement value) && value.ValueKind == JsonValueKind.Number &&
        (wide ? value.TryGetInt64(out _) : value.TryGetInt32(out _));

    private static int? OptionalInt(JsonElement root, string name) =>
        root.TryGetProperty(name, out JsonElement value) && value.ValueKind == JsonValueKind.Number ? value.GetInt32() : null;

    private static bool NullableInteger(JsonElement root, string name, int minimum, int maximum) =>
        !root.TryGetProperty(name, out JsonElement value) || value.ValueKind == JsonValueKind.Null ||
        value.ValueKind == JsonValueKind.Number && value.TryGetInt32(out int number) && number >= minimum && number <= maximum;

    private static bool OptionalBoolean(JsonElement root, string name) =>
        !root.TryGetProperty(name, out JsonElement value) || value.ValueKind is JsonValueKind.Null or JsonValueKind.True or JsonValueKind.False;

    private static bool OptionalStringMap(JsonElement root, string name) =>
        !root.TryGetProperty(name, out JsonElement map) || map.ValueKind == JsonValueKind.Null ||
        map.ValueKind == JsonValueKind.Object &&
        map.EnumerateObject().All(item => item.Value.ValueKind is JsonValueKind.String or JsonValueKind.Null);

    // File modes for staged files, keyed by a path that ValidFiles would accept.
    private static bool OptionalModes(JsonElement root, string name) =>
        !root.TryGetProperty(name, out JsonElement map) || map.ValueKind == JsonValueKind.Null ||
        map.ValueKind == JsonValueKind.Object && map.EnumerateObject().All(item =>
            item.Name.Length > 0 && !Path.IsPathRooted(item.Name) &&
            !item.Name.Split('/').Any(part => part is "" or "." or "..") &&
            item.Value.ValueKind == JsonValueKind.Number && item.Value.TryGetInt32(out int mode) && mode is >= 0 and <= 4095);

    private static bool BooleanField(JsonElement root, string name) =>
        root.TryGetProperty(name, out JsonElement value) && value.ValueKind is JsonValueKind.True or JsonValueKind.False;
}
