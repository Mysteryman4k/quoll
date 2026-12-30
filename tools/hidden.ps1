# Runs a command on its own hidden desktop, so its windows never show or take the keyboard.
# Example: tools\hidden.ps1 "node test.mjs" C:\path\out.txt
# taskkill cannot close windows there, so close Quoll with the toolbar's `quit` command.
param([string]$Command, [string]$Out)
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class Hidden {
  [StructLayout(LayoutKind.Sequential, CharSet=CharSet.Unicode)] public struct SI { public int cb; public string r, desktop, title; public int x,y,w,h,cx,cy,fill,flags; public short show, r2; public IntPtr r3, i, o, e; }
  [StructLayout(LayoutKind.Sequential)] public struct PI { public IntPtr p, t; public int pid, tid; }
  [DllImport("user32", CharSet=CharSet.Unicode, SetLastError=true)] public static extern IntPtr CreateDesktopW(string n, IntPtr a, IntPtr b, int f, uint access, IntPtr s);
  [DllImport("user32")] public static extern bool CloseDesktop(IntPtr d);
  [DllImport("kernel32", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool CreateProcessW(string a, string c, IntPtr p, IntPtr t, bool inherit, int flags, IntPtr env, string dir, ref SI si, out PI pi);
  [DllImport("kernel32")] public static extern uint WaitForSingleObject(IntPtr h, uint ms);
  [DllImport("kernel32")] public static extern bool GetExitCodeProcess(IntPtr h, out int code);
  public static int Run(string command, string dir) {
    string name = "QuollTests" + System.Diagnostics.Process.GetCurrentProcess().Id;
    IntPtr d = CreateDesktopW(name, IntPtr.Zero, IntPtr.Zero, 0, 0x01FF, IntPtr.Zero);
    if (d == IntPtr.Zero) throw new Exception("no desktop: " + Marshal.GetLastWin32Error());
    var si = new SI(); si.cb = Marshal.SizeOf(si); si.desktop = "winsta0\\" + name; PI pi;
    if (!CreateProcessW(null, command, IntPtr.Zero, IntPtr.Zero, false, 0x08000000, IntPtr.Zero, dir, ref si, out pi)) throw new Exception("not started: " + Marshal.GetLastWin32Error());
    WaitForSingleObject(pi.p, 0xFFFFFFFF); int code; GetExitCodeProcess(pi.p, out code); CloseDesktop(d); return code;
  }
}
'@
exit [Hidden]::Run("cmd /c $Command > `"$Out`" 2>&1", $PSScriptRoot)
