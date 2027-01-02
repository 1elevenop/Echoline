using System.Globalization;
using System.IO.Compression;
using System.Net.Http;
using System.Security.Cryptography;
using System.Text.Json;

namespace Echoline.Core;

/// <summary>A published Echoline release and the installer zip that belongs to it.</summary>
public sealed record ReleaseInfo(
    Version Version,
    string Tag,
    string PageUrl,
    string ZipName,
    string ZipUrl,
    long ZipSize,
    string? Sha256,          // from the asset's "digest", lower-case hex; null when GitHub has none
    string? Sha256FileUrl);  // "<zip>.sha256" asset, used when there is no digest

/// <summary>
/// Finds newer releases on GitHub (https://github.com/1elevenop/Echoline/releases), downloads the
/// installer zip and checks it. Anonymous HTTPS only: no token, nothing about the user is sent.
/// The parsing and checking parts are pure so they can be tested without a network.
/// </summary>
public static class Updates
{
    public const string Repo = "1elevenop/Echoline";
    public const string LatestApi = "https://api.github.com/repos/" + Repo + "/releases/latest";
    public const string ReleasesPage = "https://github.com/" + Repo + "/releases";

    /// <summary>"v1.2.3" or "1.2" -> a Version; null for anything else, including pre-releases ("1.2.0-rc1").</summary>
    public static Version? ParseVersion(string? tag)
    {
        if (string.IsNullOrWhiteSpace(tag)) return null;
        string s = tag.Trim();
        if (s.StartsWith('v') || s.StartsWith('V')) s = s[1..];
        if (s.Length == 0 || !s.All(c => char.IsAsciiDigit(c) || c == '.')) return null;
        if (!Version.TryParse(s, out var v)) return null;
        return Normalize(v);
    }

    /// <summary>Missing parts count as 0, so 1.1 equals 1.1.0 and 1.1.0.0.</summary>
    public static Version Normalize(Version v) =>
        new(v.Major, v.Minor, Math.Max(v.Build, 0), Math.Max(v.Revision, 0));

    public static bool IsNewer(Version candidate, Version current) => Normalize(candidate) > Normalize(current);

    /// <summary>The installer zip's name for a version, as tools\make-release.ps1 writes it.</summary>
    public static string ZipName(Version v) => $"Echoline-{v.ToString(3)}.zip";

    /// <summary>
    /// Reads the GitHub "latest release" JSON. Returns null when it is a draft or pre-release, the tag is
    /// not a plain version, or the release has no "Echoline-&lt;version&gt;.zip" asset.
    /// </summary>
    public static ReleaseInfo? ParseRelease(string json)
    {
        using var doc = JsonDocument.Parse(json);
        var r = doc.RootElement;
        if (r.ValueKind != JsonValueKind.Object) return null;
        if (Bool(r, "draft") || Bool(r, "prerelease")) return null;
        string tag = Str(r, "tag_name") ?? "";
        var version = ParseVersion(tag);
        if (version == null) return null;
        string page = Str(r, "html_url") ?? ReleasesPage;
        if (!r.TryGetProperty("assets", out var assets) || assets.ValueKind != JsonValueKind.Array) return null;

        string zipName = ZipName(version);
        JsonElement? zip = null;
        string? shaUrl = null;
        foreach (var a in assets.EnumerateArray())
        {
            if (a.ValueKind != JsonValueKind.Object) continue;
            string? name = Str(a, "name");
            if (string.Equals(name, zipName, StringComparison.OrdinalIgnoreCase)) zip = a;
            else if (string.Equals(name, zipName + ".sha256", StringComparison.OrdinalIgnoreCase)) shaUrl = Str(a, "browser_download_url");
        }
        if (zip is not JsonElement z) return null;
        string? url = Str(z, "browser_download_url");
        if (url == null || !IsHttps(url)) return null;
        if (shaUrl != null && !IsHttps(shaUrl)) shaUrl = null;
        long size = z.TryGetProperty("size", out var sz) && sz.TryGetInt64(out long n) ? n : 0;
        return new ReleaseInfo(version, tag, page, zipName, url, size, ParseDigest(Str(z, "digest")), shaUrl);
    }

    /// <summary>"sha256:ABC..." (GitHub's asset digest) -> lower-case hex, or null.</summary>
    public static string? ParseDigest(string? digest)
    {
        if (digest == null || !digest.StartsWith("sha256:", StringComparison.OrdinalIgnoreCase)) return null;
        return HexOrNull(digest[7..]);
    }

    /// <summary>
    /// Reads a .sha256 file: "hex", "hex  name" or "hex *name" lines (sha256sum and Get-FileHash style).
    /// Returns the hash for <paramref name="fileName"/>, or the only hash in the file when no line names one.
    /// </summary>
    public static string? ParseShaFile(string text, string fileName)
    {
        string? unnamed = null;
        foreach (var raw in text.Split('\n'))
        {
            string line = raw.Trim();
            if (line.Length == 0) continue;
            int sp = line.IndexOfAny([' ', '\t']);
            string hash = sp < 0 ? line : line[..sp];
            string name = sp < 0 ? "" : line[sp..].Trim().TrimStart('*');
            if (HexOrNull(hash) is not string h) continue;
            if (name.Length == 0) unnamed ??= h;
            else if (string.Equals(name, fileName, StringComparison.OrdinalIgnoreCase)) return h;
        }
        return unnamed;
    }

    private static string? HexOrNull(string s)
    {
        s = s.Trim();
        return s.Length == 64 && s.All(char.IsAsciiHexDigit) ? s.ToLowerInvariant() : null;
    }

    private static bool IsHttps(string url) =>
        Uri.TryCreate(url, UriKind.Absolute, out var u) && u.Scheme == Uri.UriSchemeHttps;

    private static string? Str(JsonElement e, string name) =>
        e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() : null;

    private static bool Bool(JsonElement e, string name) =>
        e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.True;

    // ---------------------------------------------------------------- network

    /// <summary>One shared client. GitHub's API needs a User-Agent; this one names only the app.</summary>
    public static HttpClient CreateClient(Version current)
    {
        var http = new HttpClient(new SocketsHttpHandler { AllowAutoRedirect = true, MaxAutomaticRedirections = 5 })
        {
            Timeout = Timeout.InfiniteTimeSpan,    // the download can take minutes; callers pass a token
        };
        http.DefaultRequestHeaders.UserAgent.ParseAdd($"Echoline-Updater/{current.ToString(3)}");
        return http;
    }

    /// <summary>The newest published release, or null when there is none usable. Throws on network errors.</summary>
    public static async Task<ReleaseInfo?> GetLatestAsync(HttpClient http, CancellationToken ct)
    {
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(TimeSpan.FromSeconds(30));
        using var req = new HttpRequestMessage(HttpMethod.Get, LatestApi);
        req.Headers.Accept.ParseAdd("application/vnd.github+json");
        req.Headers.Add("X-GitHub-Api-Version", "2022-11-28");
        using var resp = await http.SendAsync(req, cts.Token).ConfigureAwait(false);
        if (resp.StatusCode == System.Net.HttpStatusCode.NotFound) return null;     // no release yet
        if ((int)resp.StatusCode is 403 or 429)
            throw new HttpRequestException("GitHub is limiting update checks right now. Try again in an hour.");
        resp.EnsureSuccessStatusCode();
        return ParseRelease(await resp.Content.ReadAsStringAsync(cts.Token).ConfigureAwait(false));
    }

    /// <summary>The expected SHA-256: the asset digest, else the .sha256 asset. Null when the release has neither.</summary>
    public static async Task<string?> GetExpectedHashAsync(HttpClient http, ReleaseInfo r, CancellationToken ct)
    {
        if (r.Sha256 != null) return r.Sha256;
        if (r.Sha256FileUrl == null) return null;
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        cts.CancelAfter(TimeSpan.FromSeconds(30));
        using var resp = await http.GetAsync(r.Sha256FileUrl, cts.Token).ConfigureAwait(false);
        CheckFinalUrl(resp);
        resp.EnsureSuccessStatusCode();
        return ParseShaFile(await resp.Content.ReadAsStringAsync(cts.Token).ConfigureAwait(false), r.ZipName);
    }

    /// <summary>
    /// Downloads the zip to <paramref name="file"/> and checks its SHA-256. Deletes the file and throws
    /// when the hash or size is wrong. Progress goes from 0 to 1.
    /// </summary>
    public static async Task DownloadAsync(HttpClient http, ReleaseInfo r, string expectedSha256, string file,
        IProgress<double>? progress, CancellationToken ct)
    {
        try
        {
            using var resp = await http.GetAsync(r.ZipUrl, HttpCompletionOption.ResponseHeadersRead, ct).ConfigureAwait(false);
            CheckFinalUrl(resp);
            resp.EnsureSuccessStatusCode();
            long total = resp.Content.Headers.ContentLength ?? r.ZipSize;
            long limit = Math.Max(total, r.ZipSize);
            if (limit <= 0) limit = 1L << 30;                       // 1 GB: far above any real release

            using var hash = IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            await using (var src = await resp.Content.ReadAsStreamAsync(ct).ConfigureAwait(false))
            await using (var dst = new FileStream(file, FileMode.Create, FileAccess.Write, FileShare.None, 1 << 16, useAsync: true))
            {
                var buf = new byte[1 << 16];
                long done = 0;
                int n;
                while ((n = await src.ReadAsync(buf, ct).ConfigureAwait(false)) > 0)
                {
                    done += n;
                    if (done > limit) throw new InvalidDataException("The download is larger than the release says.");
                    hash.AppendData(buf, 0, n);
                    await dst.WriteAsync(buf.AsMemory(0, n), ct).ConfigureAwait(false);
                    if (total > 0) progress?.Report((double)done / total);
                }
                if (r.ZipSize > 0 && done != r.ZipSize)
                    throw new InvalidDataException($"The download is incomplete ({done:N0} of {r.ZipSize:N0} bytes).");
            }
            string got = Convert.ToHexString(hash.GetHashAndReset()).ToLowerInvariant();
            if (!CryptographicOperations.FixedTimeEquals(
                    System.Text.Encoding.ASCII.GetBytes(got), System.Text.Encoding.ASCII.GetBytes(expectedSha256)))
                throw new InvalidDataException("The download does not match the release's SHA-256 checksum.");
            progress?.Report(1);
        }
        catch
        {
            try { File.Delete(file); } catch (IOException) { } catch (UnauthorizedAccessException) { }
            throw;
        }
    }

    private static void CheckFinalUrl(HttpResponseMessage resp)
    {
        if (resp.RequestMessage?.RequestUri is not Uri u || u.Scheme != Uri.UriSchemeHttps)
            throw new HttpRequestException("The download was redirected away from HTTPS.");
    }

    // ---------------------------------------------------------------- package check

    /// <summary>Files in the installer zip that run with admin rights, and the mixer engine; each must carry our signature.</summary>
    public static readonly string[] SignedFiles =
    [
        "Install.ps1", "Uninstall.ps1", "echoline.exe", "EcholineManager.exe", "echoline-engine.exe", "echoline-asio.dll",
        @"driver\echoline.cat", @"driver\echoline.sys",
    ];

    /// <summary>
    /// Unpacks <paramref name="zip"/> into <paramref name="dir"/> (emptied first) and checks it:
    /// VERSION.txt names <paramref name="version"/>, every file in <see cref="SignedFiles"/> is signed
    /// by the certificate with <paramref name="thumbprint"/>, and echoline-test.cer is that certificate
    /// (the installer adds it to the trusted roots). Returns null when it is good, else the reason.
    /// </summary>
    public static string? ExtractAndVerify(string zip, string dir, Version version, string thumbprint)
    {
        if (Directory.Exists(dir)) Directory.Delete(dir, recursive: true);
        Directory.CreateDirectory(dir);
        ZipFile.ExtractToDirectory(zip, dir);      // refuses entries that point outside dir

        string verFile = Path.Combine(dir, "VERSION.txt");
        if (!File.Exists(verFile)) return "The package has no VERSION.txt.";
        var inPackage = ParseVersion(File.ReadLines(verFile).FirstOrDefault());
        if (inPackage == null || inPackage != Normalize(version))
            return $"The package says it is version {inPackage?.ToString(3) ?? "?"}, not {version.ToString(3)}.";

        string cer = Path.Combine(dir, "echoline-test.cer");
        if (!File.Exists(cer)) return "The package has no echoline-test.cer.";
        string cerThumb;
        try
        {
            using var c = new System.Security.Cryptography.X509Certificates.X509Certificate2(cer);
            cerThumb = c.Thumbprint;
        }
        catch (CryptographicException) { return "The package's certificate file cannot be read."; }
        if (!string.Equals(cerThumb, thumbprint, StringComparison.OrdinalIgnoreCase))
            return "The package's certificate is not the one this copy of Echoline was signed with.";

        foreach (var f in SignedFiles)
        {
            string path = Path.Combine(dir, f);
            if (!File.Exists(path)) return $"The package has no {f}.";
            if (Authenticode.Verify(path, thumbprint) is string why) return $"{f}: {why}";
        }
        return null;
    }

    /// <summary>Formats a byte count for people ("98.8 MB").</summary>
    public static string Size(long bytes) =>
        bytes >= 1_000_000 ? (bytes / 1e6).ToString("0.0", CultureInfo.CurrentCulture) + " MB"
                           : (bytes / 1e3).ToString("0", CultureInfo.CurrentCulture) + " KB";
}
