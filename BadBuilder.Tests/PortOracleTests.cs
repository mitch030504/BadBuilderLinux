using System.Text.Json;
using BadBuilder.Verification;

namespace BadBuilder.Tests;

public sealed class PortOracleTests
{
    [Theory]
    [InlineData("null")]
    [InlineData("[]")]
    [InlineData("{")]
    [InlineData("{\"op\":\"unknown\"}")]
    [InlineData("{\"op\":\"launch\",\"bytes\":[256],\"default\":\"x\"}")]
    public void Execute_RejectsMalformedInputsBeforeCallingTheReference(string input)
    {
        Assert.Equal("invalid-input", PortOracle.Execute(input));
    }

    [Theory]
    [InlineData("{\"op\":\"normalize\",\"path\":\"../escape\"}", "error:System.IO.InvalidDataException")]
    [InlineData("{\"op\":\"sanitize\",\"value\":null}", "error:System.NullReferenceException")]
    [InlineData("{\"op\":\"digest\",\"value\":null}", "null")]
    [InlineData("{\"op\":\"disk_size\",\"size\":1073741824}", "bool:True")]
    [InlineData("{\"op\":\"fat_path\",\"path\":\"Apps/default.xex\"}", "ok")]
    public void Execute_PreservesRealReferenceResultsAndErrorTypes(string input, string expected)
    {
        Assert.Equal(expected, PortOracle.Execute(input));
    }

    [Fact]
    public void Execute_RetainsALoneSurrogateCreatedByTheReferenceTruncation()
    {
        string input = JsonSerializer.Serialize(new { op = "sanitize", value = new string('a', 119) + "😀" });
        string output = PortOracle.Execute(input);
        Assert.StartsWith("text:", output, StringComparison.Ordinal);
        Assert.EndsWith("3DD8", output, StringComparison.Ordinal);
        Assert.Equal(5 + 120 * 4, output.Length);
    }

    [Fact]
    public void Execute_UsesTheRealEncodingPreservingLaunchIniService()
    {
        string input = JsonSerializer.Serialize(new { op = "launch", bytes = Array.Empty<int>(), @default = "x" });
        Assert.Equal("bytes:5B50617468735D0D0A44656661756C74203D2078", PortOracle.Execute(input));
    }
}
