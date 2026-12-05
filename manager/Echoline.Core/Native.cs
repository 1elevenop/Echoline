using System.Runtime.InteropServices;
using Microsoft.Win32.SafeHandles;

namespace Echoline.Core;

/// <summary>P/Invoke declarations for SetupAPI, newdev and CfgMgr32 (Windows SDK headers).</summary>
internal static class Native
{
    // ---------------------------------------------------------------- constants
    public const int DIGCF_PRESENT = 0x02;
    public const int DIGCF_ALLCLASSES = 0x04;
    public const int DICD_GENERATE_ID = 0x01;
    public const int SPDRP_HARDWAREID = 0x01;
    public const int SPDRP_FRIENDLYNAME = 0x0C;
    public const int DIF_REGISTERDEVICE = 0x19;
    public const int DIF_PROPERTYCHANGE = 0x12;
    public const int DICS_ENABLE = 0x01;
    public const int DICS_DISABLE = 0x02;
    public const int DICS_PROPCHANGE = 0x03;
    public const int DICS_FLAG_CONFIGSPECIFIC = 0x02;
    public const int DICS_FLAG_GLOBAL = 0x01;
    public const int DIREG_DEV = 0x01;
    public const int KEY_READ = 0x20019;
    public const int DI_NEEDRESTART = 0x80;
    public const int DI_NEEDREBOOT = 0x100;
    public const int CR_SUCCESS = 0;
    public const int DN_STARTED = 0x08;
    public const int DN_HAS_PROBLEM = 0x400;
    public const int ERROR_NO_MORE_ITEMS = 259;
    public const int ERROR_NO_SUCH_DEVINST = unchecked((int)0xE000020B);
    public const int ERROR_NO_DRIVER_SELECTED = unchecked((int)0xE0000203);
    public const int ERROR_NO_COMPAT_DRIVERS = unchecked((int)0xE0000228);
    public static readonly IntPtr INVALID_HANDLE_VALUE = new(-1);

    /// <summary>Media class {4d36e96c-e325-11ce-bfc1-08002be10318}, as in the INF.</summary>
    public static readonly Guid MediaClassGuid = new("4d36e96c-e325-11ce-bfc1-08002be10318");

    // ---------------------------------------------------------------- structs
    [StructLayout(LayoutKind.Sequential)]
    public struct SP_DEVINFO_DATA
    {
        public int cbSize;
        public Guid ClassGuid;
        public int DevInst;
        public IntPtr Reserved;
        public static SP_DEVINFO_DATA Create() => new() { cbSize = Marshal.SizeOf<SP_DEVINFO_DATA>() };
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct SP_CLASSINSTALL_HEADER
    {
        public int cbSize;
        public int InstallFunction;
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct SP_PROPCHANGE_PARAMS
    {
        public SP_CLASSINSTALL_HEADER ClassInstallHeader;
        public int StateChange;
        public int Scope;
        public int HwProfile;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    public struct SP_DEVINSTALL_PARAMS
    {
        public int cbSize;
        public int Flags;
        public int FlagsEx;
        public IntPtr hwndParent;
        public IntPtr InstallMsgHandler;
        public IntPtr InstallMsgHandlerContext;
        public IntPtr FileQueue;
        public IntPtr ClassInstallReserved;
        public int Reserved;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 260)]
        public string DriverPath;
    }

    // ---------------------------------------------------------------- setupapi
    public sealed class DevInfoSet : SafeHandleZeroOrMinusOneIsInvalid
    {
        public DevInfoSet() : base(true) { }
        protected override bool ReleaseHandle() => SetupDiDestroyDeviceInfoList(handle);
    }

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern DevInfoSet SetupDiGetClassDevsW(IntPtr classGuid, string? enumerator, IntPtr hwndParent, int flags);

    [DllImport("setupapi.dll", SetLastError = true)]
    public static extern DevInfoSet SetupDiCreateDeviceInfoList(ref Guid classGuid, IntPtr hwndParent);

    [DllImport("setupapi.dll", SetLastError = true)]
    public static extern bool SetupDiDestroyDeviceInfoList(IntPtr set);

    [DllImport("setupapi.dll", SetLastError = true)]
    public static extern bool SetupDiEnumDeviceInfo(DevInfoSet set, int index, ref SP_DEVINFO_DATA data);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool SetupDiGetDeviceInstanceIdW(DevInfoSet set, ref SP_DEVINFO_DATA data, char[] buffer, int size, out int required);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool SetupDiGetDeviceRegistryPropertyW(DevInfoSet set, ref SP_DEVINFO_DATA data, int property,
        out int regType, byte[]? buffer, int size, out int required);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool SetupDiSetDeviceRegistryPropertyW(DevInfoSet set, ref SP_DEVINFO_DATA data, int property, byte[] buffer, int size);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool SetupDiCreateDeviceInfoW(DevInfoSet set, string deviceName, ref Guid classGuid, string? description,
        IntPtr hwndParent, int flags, ref SP_DEVINFO_DATA data);

    [DllImport("setupapi.dll", SetLastError = true)]
    public static extern bool SetupDiCallClassInstaller(int installFunction, DevInfoSet set, ref SP_DEVINFO_DATA data);

    [DllImport("setupapi.dll", SetLastError = true)]
    public static extern bool SetupDiSetClassInstallParamsW(DevInfoSet set, ref SP_DEVINFO_DATA data, ref SP_PROPCHANGE_PARAMS p, int size);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool SetupDiGetDeviceInstallParamsW(DevInfoSet set, ref SP_DEVINFO_DATA data, ref SP_DEVINSTALL_PARAMS p);

    [DllImport("setupapi.dll", SetLastError = true)]
    public static extern SafeRegistryHandle SetupDiOpenDevRegKey(DevInfoSet set, ref SP_DEVINFO_DATA data, int scope, int hwProfile,
        int keyType, int samDesired);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern SafeRegistryHandle SetupDiCreateDevRegKeyW(DevInfoSet set, ref SP_DEVINFO_DATA data, int scope, int hwProfile,
        int keyType, IntPtr infHandle, IntPtr infSectionName);

    // ---------------------------------------------------------------- newdev
    [DllImport("newdev.dll", SetLastError = true)]
    public static extern bool DiInstallDevice(IntPtr hwndParent, DevInfoSet set, ref SP_DEVINFO_DATA data, IntPtr driverInfo, int flags,
        out bool needReboot);

    [DllImport("newdev.dll", SetLastError = true)]
    public static extern bool DiUninstallDevice(IntPtr hwndParent, DevInfoSet set, ref SP_DEVINFO_DATA data, int flags, out bool needReboot);

    [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool DiInstallDriverW(IntPtr hwndParent, string infPath, int flags, out bool needReboot);

    public const int SUOI_FORCEDELETE = 1;
    public const int DIIRFLAG_FORCE_INF = 0x02;

    /// <summary>Deletes a published oemNN.inf package from the driver store.</summary>
    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool SetupUninstallOEMInfW(string infFileName, int flags, IntPtr reserved);

    // ---------------------------------------------------------------- device interfaces + KS
    public const int DIGCF_DEVICEINTERFACE = 0x10;
    public const uint GENERIC_READ = 0x80000000, GENERIC_WRITE = 0x40000000;
    public const uint FILE_SHARE_READ = 1, FILE_SHARE_WRITE = 2, OPEN_EXISTING = 3;

    [StructLayout(LayoutKind.Sequential)]
    public struct SP_DEVICE_INTERFACE_DATA
    {
        public int cbSize;
        public Guid InterfaceClassGuid;
        public int Flags;
        public IntPtr Reserved;
    }

    [DllImport("setupapi.dll", SetLastError = true)]
    public static extern bool SetupDiEnumDeviceInterfaces(DevInfoSet set, IntPtr devInfo, ref Guid interfaceClass, int index,
        ref SP_DEVICE_INTERFACE_DATA data);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern bool SetupDiGetDeviceInterfaceDetailW(DevInfoSet set, ref SP_DEVICE_INTERFACE_DATA data, IntPtr detail,
        int detailSize, out int required, IntPtr devInfo);

    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    public static extern SafeFileHandle CreateFileW(string path, uint access, uint share, IntPtr security, uint creation,
        uint flags, IntPtr template);

    [DllImport("kernel32.dll", SetLastError = true)]
    public static extern bool DeviceIoControl(SafeFileHandle device, uint code, byte[] inBuf, int inSize, byte[] outBuf, int outSize,
        out int returned, IntPtr overlapped);

    // ---------------------------------------------------------------- cfgmgr32
    [DllImport("cfgmgr32.dll")]
    public static extern int CM_Get_DevNode_Status(out int status, out int problem, int devInst, int flags);

    [StructLayout(LayoutKind.Sequential)]
    public struct DEVPROPKEY
    {
        public Guid fmtid;
        public int pid;
    }

    public const int DEVPROP_TYPE_FILETIME = 0x10;

    /// <summary>DEVPKEY_Device_LastArrivalDate: when Windows last started (arrived) the device, as a FILETIME.</summary>
    public static readonly DEVPROPKEY DEVPKEY_Device_LastArrivalDate = new() { fmtid = new Guid("83da6326-97a6-4088-9453-a1923f573b29"), pid = 102 };

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    public static extern int CM_Get_DevNode_PropertyW(int devInst, ref DEVPROPKEY key, out int type, byte[]? buffer, ref int size, int flags);

    // Device events for an open handle (CM_Register_Notification, cfgmgr32.h).
    public const int CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE = 1;
    public const int CM_NOTIFY_ACTION_DEVICEQUERYREMOVE = 2;
    public const int CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED = 3;
    public const int CM_NOTIFY_ACTION_DEVICEREMOVEPENDING = 4;
    public const int CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE = 5;

    /// <summary>CM_NOTIFY_FILTER for a device handle; the native struct is 416 bytes (its union holds a 200-char ID).</summary>
    [StructLayout(LayoutKind.Explicit, Size = 416)]
    public struct CM_NOTIFY_FILTER_HANDLE
    {
        [FieldOffset(0)] public int cbSize;
        [FieldOffset(4)] public int Flags;
        [FieldOffset(8)] public int FilterType;
        [FieldOffset(12)] public int Reserved;
        [FieldOffset(16)] public IntPtr hTarget;
    }

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    public delegate int CmNotifyCallback(IntPtr notify, IntPtr context, int action, IntPtr eventData, int eventDataSize);

    [DllImport("cfgmgr32.dll")]
    public static extern int CM_Register_Notification(ref CM_NOTIFY_FILTER_HANDLE filter, IntPtr context, CmNotifyCallback callback,
        out IntPtr notifyContext);

    [DllImport("cfgmgr32.dll")]
    public static extern int CM_Unregister_Notification(IntPtr notifyContext);
}
