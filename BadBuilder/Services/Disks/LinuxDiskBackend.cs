using System.Reflection;
using System.Runtime.InteropServices;
using System.Text.Json;
using BadBuilder.Services;

namespace BadBuilder.Services.Disks;

internal static partial class LinuxNative
{
    [DllImport("libc", EntryPoint = "getuid")]
    internal static extern uint GetUserId();

    [DllImport("libc", EntryPoint = "geteuid")]
    internal static extern uint GetEffectiveUserId();

    [DllImport("libc", EntryPoint = "getgid")]
    internal static extern uint GetGroupId();

    [StructLayout(LayoutKind.Sequential)]
    internal struct PasswdEntry
    {
        public IntPtr Name;
        public IntPtr Password;
        public uint UserId;
        public uint GroupId;
        public IntPtr Gecos;
        public IntPtr Directory;
        public IntPtr Shell;
    }

    [DllImport("libc", EntryPoint = "getpwuid_r")]
    private static extern int GetPasswordEntryNative(uint uid, IntPtr passwd, IntPtr buffer, IntPtr bufferLength, out IntPtr result);

    internal static string? TryGetHomeDirectory(uint uid)
    {
        const int rangeError = 34;
        int bufferSize = 4096;
        while (bufferSize <= 1 << 20)
        {
            IntPtr buffer = Marshal.AllocHGlobal(bufferSize);
            IntPtr passwd = Marshal.AllocHGlobal(Marshal.SizeOf<PasswdEntry>());
            try
            {
                int status = GetPasswordEntryNative(uid, passwd, buffer, (IntPtr)bufferSize, out IntPtr entry);
                if (status == rangeError)
                {
                    bufferSize *= 2;
                    continue;
                }
                if (status != 0 || entry == IntPtr.Zero)
                    return null;

                PasswdEntry data = Marshal.PtrToStructure<PasswdEntry>(entry);
                return data.Directory == IntPtr.Zero ? null : Marshal.PtrToStringUTF8(data.Directory);
            }
            finally
            {
                Marshal.FreeHGlobal(passwd);
                Marshal.FreeHGlobal(buffer);
            }
        }

        return null;
    }

    [LibraryImport("libc", EntryPoint = "chown", SetLastError = true, StringMarshalling = StringMarshalling.Utf8)]
    private static partial int ChangeOwnerNative(string path, uint owner, uint group);

    [LibraryImport("libc", EntryPoint = "open", SetLastError = true, StringMarshalling = StringMarshalling.Utf8)]
    private static partial int OpenNative(string path, int flags);

    [LibraryImport("libc", EntryPoint = "ioctl", SetLastError = true)]
    private static partial int IoctlUInt64(int fd, nuint request, out ulong value);

    [LibraryImport("libc", EntryPoint = "ioctl", SetLastError = true)]
    private static partial int IoctlNoArgument(int fd, nuint request);

    private const int OpenReadWrite = 0x2;
    private const int OpenExclusive = 0x80;
    private const int OpenCloseOnExec = 0x80000;
    private const nuint BlockGetSize64 = 0x80081272;
    private const nuint BlockRereadPartitions = 0x125f;

    internal static int OpenDeviceExclusive(string path) =>
        OpenNative(path, OpenReadWrite | OpenExclusive | OpenCloseOnExec);

    internal static long GetDeviceSize(int fd)
    {
        if (IoctlUInt64(fd, BlockGetSize64, out ulong size) != 0)
            throw new IOException($"Could not read the device size. OS error {Marshal.GetLastPInvokeError()}.");
        return checked((long)size);
    }

    internal static int RereadPartitions(int fd) => IoctlNoArgument(fd, BlockRereadPartitions);

    [StructLayout(LayoutKind.Explicit, Size = 256)]
    private struct StatxBuffer
    {
        [FieldOffset(0)] public uint Mask;
        [FieldOffset(4)] public uint BlockSize;
        [FieldOffset(8)] public ulong Attributes;
        [FieldOffset(16)] public uint LinkCount;
        [FieldOffset(20)] public uint Uid;
        [FieldOffset(24)] public uint Gid;
        [FieldOffset(28)] public ushort Mode;
    }

    [LibraryImport("libc", EntryPoint = "statx", SetLastError = true, StringMarshalling = StringMarshalling.Utf8)]
    private static partial int Statx(int dirfd, string path, int flags, uint mask, out StatxBuffer buffer);

    /// <summary>
    /// Reads owner, group, and mode through statx, whose layout is identical on
    /// every 64-bit Linux architecture.
    /// </summary>
    internal static bool TryGetOwner(string path, out uint uid, out uint gid, out ushort mode)
    {
        const int AtFdCwd = -100;
        const uint StatxBasicStats = 0x7ff;

        if (Statx(AtFdCwd, path, 0, StatxBasicStats, out StatxBuffer buffer) != 0)
        {
            uid = 0;
            gid = 0;
            mode = 0;
            return false;
        }

        uid = buffer.Uid;
        gid = buffer.Gid;
        mode = buffer.Mode;
        return true;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct StatVfsBuffer
    {
        public ulong BlockSize;
        public ulong FragmentSize;
        public ulong Blocks;
        public ulong BlocksFree;
        public ulong BlocksAvailable;
        public ulong Files;
        public ulong FilesFree;
        public ulong FilesAvailable;
        public ulong FileSystemId;
        public ulong Flags;
        public ulong NameMax;
        public ulong Type;
        public ulong Spare0;
        public ulong Spare1;
        public ulong Spare2;
        public ulong Spare3;
        public ulong Spare4;
    }

    [LibraryImport("libc", EntryPoint = "statvfs", SetLastError = true, StringMarshalling = StringMarshalling.Utf8)]
    private static partial int StatVfs(string path, out StatVfsBuffer buffer);

    internal static long GetAvailableBytes(string path)
    {
        if (StatVfs(path, out StatVfsBuffer stats) != 0)
            throw new IOException($"Could not read free space for {path}. OS error {Marshal.GetLastPInvokeError()}.");

        ulong available = stats.BlocksAvailable * stats.FragmentSize;
        return available > long.MaxValue ? long.MaxValue : (long)available;
    }

    internal static bool IsMountPoint(string fullPath)
    {
        try
        {
            foreach (string line in File.ReadLines("/proc/self/mountinfo"))
            {
                string[] fields = line.Split(' ');
                if (fields.Length < 5)
                    continue;

                string mountPoint = UnescapeMountInfo(fields[4]).TrimEnd('/');
                if (string.Equals(mountPoint, fullPath, StringComparison.Ordinal))
                    return true;
            }
        }
        catch (Exception ex) when (ex is IOException or UnauthorizedAccessException)
        {
            return false;
        }

        return false;
    }

    private static string UnescapeMountInfo(string value) =>
        value.Replace("\\040", " ", StringComparison.Ordinal)
            .Replace("\\011", "\t", StringComparison.Ordinal)
            .Replace("\\012", "\n", StringComparison.Ordinal)
            .Replace("\\134", "\\", StringComparison.Ordinal);

    internal static void ChangeOwner(string path, uint owner, uint group)
    {
        if (ChangeOwnerNative(path, owner, group) != 0)
            throw new IOException($"Could not assign ownership of {path}. OS error {System.Runtime.InteropServices.Marshal.GetLastPInvokeError()}.");
    }
}

internal static class LinuxDiskEnumerator
{
    internal static readonly string[] LsblkArguments =
    [
        "--json", "--bytes", "--paths",
        // util-linux lsblk has no MD_UUID column and rejects the whole command for it; a RAID
        // member's UUID column already carries the array UUID.
        "--output", "NAME,KNAME,PATH,PKNAME,TYPE,SIZE,MODEL,SERIAL,WWN,TRAN,RM,HOTPLUG,RO,FSTYPE,LABEL,UUID,MOUNTPOINTS",
    ];

    internal static readonly string[] FindmntArguments = ["--json", "--real", "--output", "SOURCE,TARGET"];

    internal static async Task<LinuxInventory> ReadAsync(IEnumerable<string> protectedPaths, CancellationToken cancellationToken)
    {
        string lsblk = ProcessRunner.RequireExecutable("lsblk");
        string findmnt = ProcessRunner.RequireExecutable("findmnt");

        Task<ProcessResult> lsblkTask = ProcessRunner.RunAsync(lsblk, LsblkArguments, cancellationToken);
        Task<ProcessResult> findmntTask = ProcessRunner.RunAsync(findmnt, FindmntArguments, cancellationToken);
        await Task.WhenAll(lsblkTask, findmntTask);

        ProcessResult lsblkResult = await lsblkTask;
        ProcessResult findmntResult = await findmntTask;
        lsblkResult.EnsureSuccess("Disk enumeration (lsblk)");
        findmntResult.EnsureSuccess("Mounted-filesystem enumeration (findmnt)");

        string swaps = File.Exists("/proc/swaps")
            ? await File.ReadAllTextAsync("/proc/swaps", cancellationToken)
            : string.Empty;

        return LinuxDiskInventory.Parse(
            lsblkResult.StandardOutput,
            findmntResult.StandardOutput,
            swaps,
            protectedPaths,
            LinuxStableId.TryGet);
    }
}

internal sealed class LinuxDiskBackend : IDiskBackend
{
    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web);

    public async Task<IReadOnlyList<DiskInfo>> EnumerateAsync(CancellationToken cancellationToken)
    {
        EnsureLinux();
        LinuxInventory inventory = await LinuxDiskEnumerator.ReadAsync(GetProtectedPaths(), cancellationToken);
        return inventory.EligibleDisks;
    }

    public async Task<DiskInfo> RevalidateAsync(DiskIdentity selected, CancellationToken cancellationToken)
    {
        IReadOnlyList<DiskInfo> current = await EnumerateAsync(cancellationToken);
        DiskInfo? match = current.FirstOrDefault(disk =>
            string.Equals(disk.DevicePath, selected.DevicePath, StringComparison.Ordinal));

        if (match is null)
            throw new DiskSafetyException($"The selected USB disk {selected.DevicePath} is disconnected, read-only, or no longer safe to use.");
        if (!selected.IsExactMatch(match.Identity))
            throw new DiskSafetyException($"The identity of {selected.DevicePath} changed. Select the disk again before formatting.");

        return match;
    }

    public async Task<PreparedTarget> PrepareAsync(DiskIdentity selected, CancellationToken cancellationToken)
    {
        await RevalidateAsync(selected, cancellationToken);
        string token = Convert.ToHexString(Guid.NewGuid().ToByteArray()).ToLowerInvariant();
        uint uid = LinuxNative.GetUserId();
        uint gid = LinuxNative.GetGroupId();

        List<string> helperArguments =
        [
            "--disk-helper", "prepare",
            "--device", selected.DevicePath,
            "--fingerprint", selected.Fingerprint,
            "--uid", uid.ToString(System.Globalization.CultureInfo.InvariantCulture),
            "--gid", gid.ToString(System.Globalization.CultureInfo.InvariantCulture),
            "--workspace", AppPaths.WorkspaceRoot,
            "--cache", AppPaths.CacheRoot,
        ];

        LinuxHelperResponse response = await InvokeHelperAsync(helperArguments, token, cancellationToken);
        if (!response.Success || string.IsNullOrWhiteSpace(response.MountRoot))
            throw new DiskSafetyException(response.Error ?? "The privileged disk helper did not prepare the USB disk.");

        return new PreparedTarget(response.MountRoot, selected, "linux", token, RequiresFinalize: true);
    }

    public async Task<FinalizeResult> FinalizeAsync(PreparedTarget target, CancellationToken cancellationToken)
    {
        List<string> helperArguments =
        [
            "--disk-helper", "finalize",
            "--device", target.Identity.DevicePath,
            "--fingerprint", target.Identity.Fingerprint,
            "--uid", LinuxNative.GetUserId().ToString(System.Globalization.CultureInfo.InvariantCulture),
            "--gid", LinuxNative.GetGroupId().ToString(System.Globalization.CultureInfo.InvariantCulture),
            "--mount", target.MountRoot,
            "--workspace", AppPaths.WorkspaceRoot,
            "--cache", AppPaths.CacheRoot,
        ];

        try
        {
            LinuxHelperResponse response = await InvokeHelperAsync(helperArguments, target.CleanupToken, cancellationToken);
            return new FinalizeResult(response.Success, response.StillMounted, response.Error);
        }
        catch (Exception ex) when (ex is IOException or JsonException)
        {
            return new FinalizeResult(Success: false, StillMounted: true, Error: ex.Message);
        }
    }

    internal static (string FileName, IReadOnlyList<string> Arguments) BuildSudoInvocation(
        string sudoPath,
        IReadOnlyList<string> helperArguments,
        string? processPath = null,
        string? entryAssemblyPath = null)
    {
        processPath ??= Environment.ProcessPath
            ?? throw new InvalidOperationException("The current executable path is unavailable.");
        entryAssemblyPath ??= GetEntryAssemblyPath();

        List<string> arguments = ["--", processPath];
        if (string.Equals(Path.GetFileNameWithoutExtension(processPath), "dotnet", StringComparison.OrdinalIgnoreCase))
        {
            if (string.IsNullOrWhiteSpace(entryAssemblyPath))
                throw new InvalidOperationException("The BadBuilder assembly path is unavailable for helper invocation.");
            arguments.Add(entryAssemblyPath);
        }

        arguments.AddRange(helperArguments);
        return (sudoPath, arguments);
    }

    private static string? GetEntryAssemblyPath()
    {
        string? assemblyName = Assembly.GetEntryAssembly()?.GetName().Name;
        if (string.IsNullOrWhiteSpace(assemblyName))
            return null;

        // Assembly.Location is empty in a single-file publish. The helper is
        // only invoked through a .dll when the current process is dotnet, so
        // locate that assembly next to the app base directory instead.
        string candidate = Path.Combine(AppContext.BaseDirectory, assemblyName + ".dll");
        return File.Exists(candidate) ? candidate : null;
    }

    private static async Task<LinuxHelperResponse> InvokeHelperAsync(
        IReadOnlyList<string> helperArguments,
        string cleanupToken,
        CancellationToken cancellationToken)
    {
        string sudo = ProcessRunner.RequireSystemExecutable("sudo");
        (string fileName, IReadOnlyList<string> arguments) = BuildSudoInvocation(sudo, helperArguments);
        ProcessResult process = await ProcessRunner.RunAsync(
            fileName,
            arguments,
            cancellationToken,
            standardInput: cleanupToken + "\n");

        LinuxHelperResponse? response;
        try
        {
            response = JsonSerializer.Deserialize<LinuxHelperResponse>(process.StandardOutput.Trim(), JsonOptions);
        }
        catch (JsonException ex)
        {
            string diagnostic = string.IsNullOrWhiteSpace(process.StandardError) ? "no diagnostics" : process.StandardError.Trim();
            throw new IOException($"The privileged disk helper returned invalid output ({diagnostic}).", ex);
        }

        if (response is null)
            throw new IOException("The privileged disk helper returned no result.");
        if (process.ExitCode != 0 && response.Success)
            throw new IOException($"The privileged disk helper exited with code {process.ExitCode}.");

        return response;
    }

    private static IReadOnlyList<string> GetProtectedPaths() => LinuxProtectedPaths.ForApplication();

    private static void EnsureLinux()
    {
        if (!OperatingSystem.IsLinux())
            throw new PlatformNotSupportedException("The Linux disk backend can only run on Linux.");
    }
}

internal sealed record LinuxHelperResponse(
    bool Success,
    string? MountRoot = null,
    bool StillMounted = false,
    string? Error = null);
