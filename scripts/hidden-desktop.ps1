# Runs a program on a Windows desktop of its own, which is never shown. Servo's tests open windows
# that would otherwise cover the screen and take the keyboard. Prints what the program says, and ends
# with its exit code.
#
#   powershell -NoProfile -ExecutionPolicy Bypass -File scripts/hidden-desktop.ps1 "cargo test ..."
param([Parameter(Mandatory)][string]$Command, [int]$Minutes = 30)

$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class HiddenDesktop {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Startup {
        public int size; public string reserved, desktop, title;
        public int x, y, width, height, columns, rows, fill, flags;
        public short show, more; public IntPtr moreData, input, output, error;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct Started { public IntPtr process, thread; public int processId, threadId; }

    [DllImport("user32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr CreateDesktopW(string name, IntPtr device, IntPtr mode, int flags, uint access, IntPtr security);
    [DllImport("user32.dll")]
    static extern bool CloseDesktop(IntPtr desktop);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool CreateProcessW(string app, StringBuilder command, IntPtr process, IntPtr thread, bool inherit,
        uint flags, IntPtr environment, string directory, ref Startup startup, out Started started);
    [DllImport("kernel32.dll")]
    static extern uint WaitForSingleObject(IntPtr handle, uint milliseconds);
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool GetExitCodeProcess(IntPtr process, out int code);
    [DllImport("kernel32.dll")]
    static extern bool CloseHandle(IntPtr handle);

    const uint AllAccess = 0x10000000, NoConsoleWindow = 0x08000000, BelowNormal = 0x4000;

    /// The exit code, or null if the program took too long. Then it still runs, as `processId`.
    public static int? Run(string command, string directory, int minutes, out int processId) {
        string name = "blitz-tests-" + System.Diagnostics.Process.GetCurrentProcess().Id;
        IntPtr desktop = CreateDesktopW(name, IntPtr.Zero, IntPtr.Zero, 0, AllAccess, IntPtr.Zero);
        if (desktop == IntPtr.Zero) throw new Win32Exception();
        try {
            var startup = new Startup { desktop = "WinSta0\\" + name };
            startup.size = Marshal.SizeOf(startup);
            Started started;
            if (!CreateProcessW(null, new StringBuilder(command), IntPtr.Zero, IntPtr.Zero, false,
                NoConsoleWindow | BelowNormal, IntPtr.Zero, directory, ref startup, out started))
                throw new Win32Exception();
            processId = started.processId;
            uint waited = WaitForSingleObject(started.process, (uint)minutes * 60000);
            int code;
            // Without this, a run that nobody knows the end of would pass for a good one.
            var failure = GetExitCodeProcess(started.process, out code) ? null : new Win32Exception();
            CloseHandle(started.thread);
            CloseHandle(started.process);
            if (failure != null) throw failure;
            return waited == 0 ? code : (int?)null;
        } finally { CloseDesktop(desktop); }
    }
}
'@

$log = [IO.Path]::GetTempFileName()
try {
    $id = 0
    $code = [HiddenDesktop]::Run("cmd /d /s /c `"$Command > `"$log`" 2>&1`"", (Get-Location).Path, $Minutes, [ref]$id)
    Get-Content -LiteralPath $log -Encoding UTF8
    if ($null -eq $code) {
        # Only what was started here, with everything it started.
        taskkill /T /F /PID $id | Out-Null
        Write-Output "error: not done after $Minutes minutes"
        exit 1
    }
    exit $code
} finally {
    Remove-Item -LiteralPath $log -ErrorAction SilentlyContinue
}
