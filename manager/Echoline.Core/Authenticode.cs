using System.Runtime.InteropServices;
using System.Security.Cryptography.X509Certificates;

namespace Echoline.Core;

/// <summary>
/// Checks Authenticode signatures (exe, sys, cat, ps1) with WinVerifyTrust, offline, and pins the signer.
/// Echoline is test-signed with its own "Echoline Test" certificate, so what makes a file trustworthy
/// here is that it is intact and signed by that exact certificate, not that Windows trusts the chain.
/// </summary>
public static class Authenticode
{
    private const int CERT_E_UNTRUSTEDROOT = unchecked((int)0x800B0109);

    /// <summary>Null when <paramref name="file"/> is intact and signed by <paramref name="thumbprint"/>; else why not.</summary>
    public static string? Verify(string file, string thumbprint)
    {
        var (status, signer) = Check(file);
        using (signer)
        {
            // The untrusted-root result still means the signature and file hash were checked; the pin below
            // decides trust. (After Install.cmd the certificate is in the machine's Root store, giving 0.)
            if (status != 0 && status != CERT_E_UNTRUSTEDROOT)
                return $"its signature is missing or broken (0x{status:X8}).";
            if (signer == null || !string.Equals(signer.Thumbprint, thumbprint, StringComparison.OrdinalIgnoreCase))
                return "it is signed by a different certificate.";
            return null;
        }
    }

    /// <summary>The thumbprint of the certificate that signed <paramref name="file"/>, or null when it has no intact signature.</summary>
    public static string? SignerThumbprint(string file)
    {
        var (status, signer) = Check(file);
        using (signer)
            return status is 0 or CERT_E_UNTRUSTEDROOT ? signer?.Thumbprint : null;
    }

    private static (int Status, X509Certificate2? Signer) Check(string file)
    {
        var action = new Guid("00AAC56B-CD44-11d0-8CC2-00C04FC295EE");   // WINTRUST_ACTION_GENERIC_VERIFY_V2
        IntPtr path = Marshal.StringToCoTaskMemUni(Path.GetFullPath(file));
        IntPtr fileInfo = IntPtr.Zero;
        var data = new WINTRUST_DATA();
        try
        {
            var fi = new WINTRUST_FILE_INFO { cbStruct = (uint)Marshal.SizeOf<WINTRUST_FILE_INFO>(), pcwszFilePath = path };
            fileInfo = Marshal.AllocCoTaskMem(Marshal.SizeOf<WINTRUST_FILE_INFO>());
            Marshal.StructureToPtr(fi, fileInfo, false);
            data.cbStruct = (uint)Marshal.SizeOf<WINTRUST_DATA>();
            data.dwUIChoice = 2;                       // WTD_UI_NONE
            data.fdwRevocationChecks = 0;              // WTD_REVOKE_NONE
            data.dwUnionChoice = 1;                    // WTD_CHOICE_FILE
            data.pFile = fileInfo;
            data.dwStateAction = 1;                    // WTD_STATEACTION_VERIFY
            data.dwProvFlags = 0x1000 | 0x10;          // WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE: no network

            int status = WinVerifyTrust(new IntPtr(-1), ref action, ref data);
            X509Certificate2? signer = null;
            if (data.hWVTStateData != IntPtr.Zero)
            {
                IntPtr prov = WTHelperProvDataFromStateData(data.hWVTStateData);
                IntPtr sgnr = prov == IntPtr.Zero ? IntPtr.Zero : WTHelperGetProvSignerFromChain(prov, 0, false, 0);
                IntPtr cert = sgnr == IntPtr.Zero ? IntPtr.Zero : WTHelperGetProvCertFromChain(sgnr, 0);
                // CRYPT_PROVIDER_CERT { DWORD cbStruct; PCCERT_CONTEXT pCert; ... }: the pointer is pointer-aligned.
                IntPtr ctx = cert == IntPtr.Zero ? IntPtr.Zero : Marshal.ReadIntPtr(cert, IntPtr.Size);
                if (ctx != IntPtr.Zero) signer = new X509Certificate2(ctx);   // copies the context
            }
            return (status, signer);
        }
        finally
        {
            if (data.hWVTStateData != IntPtr.Zero)
            {
                data.dwStateAction = 2;                // WTD_STATEACTION_CLOSE
                WinVerifyTrust(new IntPtr(-1), ref action, ref data);
            }
            if (fileInfo != IntPtr.Zero) Marshal.FreeCoTaskMem(fileInfo);
            Marshal.FreeCoTaskMem(path);
        }
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct WINTRUST_FILE_INFO
    {
        public uint cbStruct;
        public IntPtr pcwszFilePath;
        public IntPtr hFile;
        public IntPtr pgKnownSubject;
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct WINTRUST_DATA
    {
        public uint cbStruct;
        public IntPtr pPolicyCallbackData;
        public IntPtr pSIPClientData;
        public uint dwUIChoice;
        public uint fdwRevocationChecks;
        public uint dwUnionChoice;
        public IntPtr pFile;
        public uint dwStateAction;
        public IntPtr hWVTStateData;
        public IntPtr pwszURLReference;
        public uint dwProvFlags;
        public uint dwUIContext;
        public IntPtr pSignatureSettings;
    }

    [DllImport("wintrust.dll", ExactSpelling = true)]
    private static extern int WinVerifyTrust(IntPtr hwnd, ref Guid pgActionID, ref WINTRUST_DATA pWVTData);

    [DllImport("wintrust.dll", ExactSpelling = true)]
    private static extern IntPtr WTHelperProvDataFromStateData(IntPtr hStateData);

    [DllImport("wintrust.dll", ExactSpelling = true)]
    private static extern IntPtr WTHelperGetProvSignerFromChain(IntPtr pProvData, uint idxSigner,
        [MarshalAs(UnmanagedType.Bool)] bool fCounterSigner, uint idxCounterSigner);

    [DllImport("wintrust.dll", ExactSpelling = true)]
    private static extern IntPtr WTHelperGetProvCertFromChain(IntPtr pSgnr, uint idxCert);
}
