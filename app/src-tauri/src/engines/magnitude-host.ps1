# Nakhla AI: runs "magnitude.exe serve" inside a kill-on-close job object.
param([Parameter(Mandatory = $true)][string]$Exe)
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class NakhlaJob {
  [StructLayout(LayoutKind.Sequential)] struct BASIC { public long a; public long b; public uint LimitFlags; public UIntPtr c; public UIntPtr d; public uint e; public UIntPtr f; public uint g; public uint h; }
  [StructLayout(LayoutKind.Sequential)] struct IO { public ulong a, b, c, d, e, f; }
  [StructLayout(LayoutKind.Sequential)] struct EXT { public BASIC Basic; public IO Io; public UIntPtr p1, p2, p3, p4; }
  [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr CreateJobObjectW(IntPtr a, IntPtr n);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool SetInformationJobObject(IntPtr job, int cls, ref EXT info, int size);
  [DllImport("kernel32.dll", SetLastError = true)] static extern bool AssignProcessToJobObject(IntPtr job, IntPtr process);
  [DllImport("kernel32.dll")] static extern IntPtr GetCurrentProcess();
  static IntPtr job;
  public static void Enter() {
    job = CreateJobObjectW(IntPtr.Zero, IntPtr.Zero);
    if (job == IntPtr.Zero) throw new Exception("CreateJobObject " + Marshal.GetLastWin32Error());
    EXT info = new EXT();
    info.Basic.LimitFlags = 0x2000;
    if (!SetInformationJobObject(job, 9, ref info, Marshal.SizeOf(typeof(EXT)))) throw new Exception("SetInformationJobObject " + Marshal.GetLastWin32Error());
    if (!AssignProcessToJobObject(job, GetCurrentProcess())) throw new Exception("AssignProcessToJobObject " + Marshal.GetLastWin32Error());
  }
}
'@
[NakhlaJob]::Enter()
$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $Exe
$psi.Arguments = 'serve'
$psi.WorkingDirectory = Split-Path -Parent $Exe
$psi.UseShellExecute = $false
$psi.CreateNoWindow = $true
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.StandardOutputEncoding = [Text.Encoding]::UTF8
$psi.StandardErrorEncoding = [Text.Encoding]::UTF8
$psi.EnvironmentVariables['MAGNITUDE_CLI_LAUNCHER_PROTOCOL'] = '1'
# Magnitude's data folder is Nakhla AI's; PowerShell itself keeps the user's own profile.
$psi.EnvironmentVariables['HOME'] = $env:NAKHLA_MAGNITUDE_HOME
$psi.EnvironmentVariables['USERPROFILE'] = $env:NAKHLA_MAGNITUDE_HOME
$p = [System.Diagnostics.Process]::Start($psi)
[Console]::Out.WriteLine("nakhla-host: magnitude pid $($p.Id)")
[Console]::Out.Flush()
$o = $p.StandardOutput; $e = $p.StandardError
$t1 = $o.ReadLineAsync(); $t2 = $e.ReadLineAsync()
while ($true) {
  if ($t1 -ne $null -and $t1.IsCompleted) { $l = $t1.Result; if ($l -eq $null) { $t1 = $null } else { [Console]::Out.WriteLine($l); [Console]::Out.Flush(); $t1 = $o.ReadLineAsync() } }
  if ($t2 -ne $null -and $t2.IsCompleted) { $l = $t2.Result; if ($l -eq $null) { $t2 = $null } else { [Console]::Out.WriteLine($l); [Console]::Out.Flush(); $t2 = $e.ReadLineAsync() } }
  if ($t1 -eq $null -and $t2 -eq $null) { break }
  Start-Sleep -Milliseconds 50
}
$p.WaitForExit()
exit $p.ExitCode
