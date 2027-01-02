using System.IO.Compression;
using Echoline.Core;

namespace Echoline.Tests;

public class UpdatesTests
{
    [Theory]
    [InlineData("v1.1.0", "1.1.0.0")]
    [InlineData("1.2", "1.2.0.0")]
    [InlineData("V2.0.3", "2.0.3.0")]
    [InlineData(" v10.0.1 ", "10.0.1.0")]
    public void ParsesPlainVersionTags(string tag, string expected) =>
        Assert.Equal(Version.Parse(expected), Updates.ParseVersion(tag));

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    [InlineData("v")]
    [InlineData("v1.2.0-rc1")]
    [InlineData("latest")]
    [InlineData("1")]
    [InlineData("1.2.3.4.5")]
    public void RejectsOtherTags(string? tag) => Assert.Null(Updates.ParseVersion(tag));

    [Fact]
    public void ComparesVersionsWithMissingParts()
    {
        Assert.True(Updates.IsNewer(new Version(1, 1), new Version(1, 0, 0)));
        Assert.True(Updates.IsNewer(new Version(1, 0, 1), new Version(1, 0, 0, 0)));
        Assert.False(Updates.IsNewer(new Version(1, 0), new Version(1, 0, 0)));
        Assert.False(Updates.IsNewer(new Version(1, 0, 0), new Version(1, 1, 0)));
    }

    private const string Hash = "cd091ef231ef818006139e680eab99e501dd2c281c27f9495ce9356ea720c903";

    private static string ReleaseJson(string tag = "v1.1.0", bool prerelease = false, string zip = "Echoline-1.1.0.zip",
        string? digest = "sha256:" + Hash, bool shaAsset = false) => $$"""
        {
          "tag_name": "{{tag}}", "draft": false, "prerelease": {{(prerelease ? "true" : "false")}},
          "html_url": "https://github.com/1elevenop/Echoline/releases/tag/{{tag}}",
          "assets": [
            { "name": "notes.txt", "browser_download_url": "https://example.com/notes.txt", "size": 5 },
            { "name": "{{zip}}", "browser_download_url": "https://github.com/1elevenop/Echoline/releases/download/{{tag}}/{{zip}}",
              "size": 98750042 {{(digest == null ? "" : $", \"digest\": \"{digest}\"")}} }
            {{(shaAsset ? $", {{ \"name\": \"{zip}.sha256\", \"browser_download_url\": \"https://github.com/x/{zip}.sha256\", \"size\": 90 }}" : "")}}
          ]
        }
        """;

    [Fact]
    public void ReadsTheLatestRelease()
    {
        var r = Updates.ParseRelease(ReleaseJson())!;
        Assert.Equal(new Version(1, 1, 0, 0), r.Version);
        Assert.Equal("Echoline-1.1.0.zip", r.ZipName);
        Assert.EndsWith("/v1.1.0/Echoline-1.1.0.zip", r.ZipUrl);
        Assert.Equal(98750042, r.ZipSize);
        Assert.Equal(Hash, r.Sha256);
        Assert.Null(r.Sha256FileUrl);
    }

    [Fact]
    public void FallsBackToTheChecksumAsset()
    {
        var r = Updates.ParseRelease(ReleaseJson(digest: null, shaAsset: true))!;
        Assert.Null(r.Sha256);
        Assert.EndsWith("Echoline-1.1.0.zip.sha256", r.Sha256FileUrl);
    }

    [Fact]
    public void IgnoresPreReleasesAndReleasesWithoutTheZip()
    {
        Assert.Null(Updates.ParseRelease(ReleaseJson(prerelease: true)));
        Assert.Null(Updates.ParseRelease(ReleaseJson(zip: "Echoline-1.0.9.zip")));    // name must match the tag
        Assert.Null(Updates.ParseRelease(ReleaseJson(tag: "nightly")));
    }

    [Fact]
    public void ToleratesOddJson()
    {
        Assert.Null(Updates.ParseRelease("[]"));
        Assert.Null(Updates.ParseRelease("\"hello\""));
        Assert.Null(Updates.ParseRelease("""{ "tag_name": "v1.1.0", "assets": "none" }"""));
        var r = Updates.ParseRelease(ReleaseJson().Replace("\"assets\": [", "\"assets\": [ 42, null,"));
        Assert.NotNull(r);
    }

    [Fact]
    public void ReadsDigests()
    {
        Assert.Equal(Hash, Updates.ParseDigest("sha256:" + Hash.ToUpperInvariant()));
        Assert.Null(Updates.ParseDigest("sha512:" + Hash));
        Assert.Null(Updates.ParseDigest("sha256:1234"));
        Assert.Null(Updates.ParseDigest(null));
    }

    [Fact]
    public void ReadsChecksumFiles()
    {
        Assert.Equal(Hash, Updates.ParseShaFile(Hash + "\r\n", "Echoline-1.1.0.zip"));
        Assert.Equal(Hash, Updates.ParseShaFile($"{new string('a', 64)}  other.zip\n{Hash} *Echoline-1.1.0.zip\n", "Echoline-1.1.0.zip"));
        Assert.Null(Updates.ParseShaFile($"{Hash}  other.zip\n", "Echoline-1.1.0.zip"));
        Assert.Null(Updates.ParseShaFile("not a hash\n", "Echoline-1.1.0.zip"));
    }

    [Fact]
    public void RefusesAPackageWithTheWrongVersion()
    {
        string tmp = Path.Combine(Path.GetTempPath(), "echoline-test-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            string zip = Path.Combine(tmp, "p.zip");
            using (var z = ZipFile.Open(zip, ZipArchiveMode.Create))
            using (var w = new StreamWriter(z.CreateEntry("VERSION.txt").Open()))
                w.Write("1.0.9\r\nCommit: x\r\n");
            string? why = Updates.ExtractAndVerify(zip, Path.Combine(tmp, "x"), new Version(1, 1, 0), new string('0', 40));
            Assert.Contains("1.0.9", why);
        }
        finally { Directory.Delete(tmp, recursive: true); }
    }

    // The driver build's signed files, when present (after .\build.ps1 -Configuration Release, as in CI).
    private static string? Package(string name)
    {
        for (var d = new DirectoryInfo(AppContext.BaseDirectory); d != null; d = d.Parent)
        {
            string p = Path.Combine(d.FullName, "driver", "x64", "Release", "package", name);
            if (File.Exists(p)) return p;
        }
        return null;
    }

    [Fact]
    public void PinsTheSignerOfSignedFiles()
    {
        if (Package("echoline.sys") is not string sys || Package("echoline.cat") is not string cat) return;
        string? thumb = Authenticode.SignerThumbprint(sys);
        Assert.NotNull(thumb);
        Assert.Equal(thumb, Authenticode.SignerThumbprint(cat));
        Assert.Null(Authenticode.Verify(sys, thumb!));
        Assert.Null(Authenticode.Verify(cat, thumb!));
        Assert.Contains("different certificate", Authenticode.Verify(sys, new string('0', 40)));

        string tampered = Path.Combine(Path.GetTempPath(), $"echoline-{Guid.NewGuid():N}.sys");
        try
        {
            var bytes = File.ReadAllBytes(sys);
            bytes[bytes.Length / 3] ^= 0xFF;                   // a byte inside the code, not the signature
            File.WriteAllBytes(tampered, bytes);
            Assert.Contains("missing or broken", Authenticode.Verify(tampered, thumb!));
        }
        finally { File.Delete(tampered); }
    }

    /// <summary>
    /// Opt-in: set ECHOLINE_RELEASE_ZIP to a zip from tools\make-release.ps1. Checks that it passes the
    /// updater's check, and that a changed Install.ps1 inside it does not.
    /// </summary>
    [Fact]
    public void ARealReleasePassesAndATamperedOneFails()
    {
        if (Environment.GetEnvironmentVariable("ECHOLINE_RELEASE_ZIP") is not string zip || !File.Exists(zip)) return;
        string tmp = Path.Combine(Path.GetTempPath(), "echoline-test-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(tmp);
        try
        {
            string first;
            using (var z = ZipFile.OpenRead(zip))
            using (var r = new StreamReader(z.GetEntry("VERSION.txt")!.Open()))
                first = r.ReadLine()!;
            var version = Updates.ParseVersion(first)!;
            string thumb = Authenticode.SignerThumbprint(Path.Combine(Package("echoline.cat")!))!;
            Assert.Null(Updates.ExtractAndVerify(zip, Path.Combine(tmp, "good"), version, thumb));

            string bad = Path.Combine(tmp, "bad.zip");
            File.Copy(zip, bad);
            using (var z = ZipFile.Open(bad, ZipArchiveMode.Update))
            {
                var e = z.GetEntry("Install.ps1")!;
                string text;
                using (var r = new StreamReader(e.Open())) text = r.ReadToEnd();
                e.Delete();
                using var w = new StreamWriter(z.CreateEntry("Install.ps1").Open());
                w.Write(text.Replace("Step 'Done'", "Step 'Done'; Write-Host evil"));
            }
            Assert.Contains("Install.ps1: its signature is missing or broken", Updates.ExtractAndVerify(bad, Path.Combine(tmp, "bad"), version, thumb));

            // The mixer engine: signed, not signed, missing.
            // Reject a missing or unsigned virtual driver before elevation.
            string asio = Path.Combine(tmp, "asio.zip");
            File.Copy(zip, asio);
            using (var z = ZipFile.Open(asio, ZipArchiveMode.Update))
            {
                z.GetEntry("echoline-asio.dll")!.Delete();
                using var w = new StreamWriter(z.CreateEntry("echoline-asio.dll").Open());
                w.Write("unsigned");
            }
            Assert.StartsWith("echoline-asio.dll: ", Updates.ExtractAndVerify(asio, Path.Combine(tmp, "asio-bad"), version, thumb));
            using (var z = ZipFile.Open(asio, ZipArchiveMode.Update)) z.GetEntry("echoline-asio.dll")!.Delete();
            Assert.Contains("no echoline-asio.dll", Updates.ExtractAndVerify(asio, Path.Combine(tmp, "asio-missing"), version, thumb));

            string engine = Path.Combine(tmp, "engine.zip");
            File.Copy(zip, engine);
            using (var z = ZipFile.Open(engine, ZipArchiveMode.Update))
            {
                z.GetEntry("echoline-engine.exe")!.Delete();
                using var w = new StreamWriter(z.CreateEntry("echoline-engine.exe").Open());
                w.Write("not signed");
            }
            Assert.StartsWith("echoline-engine.exe: ", Updates.ExtractAndVerify(engine, Path.Combine(tmp, "engine"), version, thumb));
            using (var z = ZipFile.Open(engine, ZipArchiveMode.Update)) z.GetEntry("echoline-engine.exe")!.Delete();
            Assert.Contains("no echoline-engine.exe", Updates.ExtractAndVerify(engine, Path.Combine(tmp, "engine"), version, thumb));
        }
        finally { Directory.Delete(tmp, recursive: true); }
    }

    /// <summary>Opt-in (ECHOLINE_NETWORK_TESTS=1): reads the real latest release from GitHub.</summary>
    [Fact]
    public async Task ReadsTheRealLatestRelease()
    {
        if (Environment.GetEnvironmentVariable("ECHOLINE_NETWORK_TESTS") != "1") return;
        using var http = Updates.CreateClient(new Version(0, 0, 1));
        var r = await Updates.GetLatestAsync(http, CancellationToken.None);
        Assert.NotNull(r);
        Assert.True(r!.Version >= new Version(1, 0, 0, 0));
        Assert.NotNull(await Updates.GetExpectedHashAsync(http, r, CancellationToken.None));
    }

    [Fact]
    public void UnsignedFilesHaveNoSigner()
    {
        string f = Path.Combine(Path.GetTempPath(), $"echoline-{Guid.NewGuid():N}.ps1");
        try
        {
            File.WriteAllText(f, "Write-Host hi\r\n");
            Assert.Null(Authenticode.SignerThumbprint(f));
            Assert.NotNull(Authenticode.Verify(f, new string('0', 40)));
        }
        finally { File.Delete(f); }
    }
}
