param(
  [string]$Out = "src-gpui/runtime-shot.png",
  [int]$WaitMs = 2600,
  [string]$Exe = "",
  [int]$ClientWidth = 0,
  [int]$ClientHeight = 0
)
# 启动 mihome-gpui，等窗口标题出现后，用 PrintWindow(PW_RENDERFULLCONTENT)
# 抓取客户区（1440×900）。不依赖屏幕抓取，被别的窗口挡住也能拿到内容。
$ErrorActionPreference = "Stop"
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class WinCap {
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int Left, Top, Right, Bottom; }
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT r);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hWnd, IntPtr hdcBlt, uint nFlags);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr hWnd, IntPtr after, int x, int y, int cx, int cy, uint flags);
}
"@
$root = Split-Path $PSScriptRoot -Parent
if ([string]::IsNullOrWhiteSpace($Exe)) { $Exe = Join-Path $root "target\debug\mihome-gpui.exe" }
if (!(Test-Path $Exe)) { Write-Output "MISSING EXE: $Exe"; exit 2 }
$log = Join-Path $PSScriptRoot "run.log"
$proc = Start-Process -FilePath $Exe -PassThru -RedirectStandardOutput $log -RedirectStandardError ($log + ".err")
$deadline = (Get-Date).AddSeconds(20)
$hwnd = [IntPtr]::Zero
while ((Get-Date) -lt $deadline) {
  Start-Sleep -Milliseconds 300
  $proc.Refresh()
  if ($proc.HasExited) { Write-Output "EXITED code=$($proc.ExitCode)"; if (Test-Path ($log + ".err")) { Get-Content ($log + ".err") -Tail 15 }; exit 3 }
  if ($proc.MainWindowHandle -ne [IntPtr]::Zero -and $proc.MainWindowTitle -like "米家设备*") { $hwnd = $proc.MainWindowHandle; break }
}
if ($hwnd -eq [IntPtr]::Zero) { Write-Output "NO GPUI HWND (title=$($proc.MainWindowTitle))"; if (!$proc.HasExited) { $proc.Kill() }; exit 4 }
# 置顶但不移动，保证首帧已呈现；PrintWindow 本身不依赖屏幕可见性。
[WinCap]::SetWindowPos($hwnd, [IntPtr](-1), 0, 0, 0, 0, 0x0001 -bor 0x0002 -bor 0x0040) | Out-Null
if ($ClientWidth -gt 0 -and $ClientHeight -gt 0) {
  $cr = New-Object WinCap+RECT; [WinCap]::GetClientRect($hwnd, [ref]$cr) | Out-Null
  $wr = New-Object WinCap+RECT; [WinCap]::GetWindowRect($hwnd, [ref]$wr) | Out-Null
  $dw = ($wr.Right - $wr.Left) - ($cr.Right - $cr.Left)
  $dh = ($wr.Bottom - $wr.Top) - ($cr.Bottom - $cr.Top)
  [WinCap]::SetWindowPos($hwnd, [IntPtr](-1), 30, 24, $ClientWidth + $dw, $ClientHeight + $dh, 0x0002 -bor 0x0004 -bor 0x0040) | Out-Null
  Start-Sleep -Milliseconds 900
}
Start-Sleep -Milliseconds $WaitMs
$rc = New-Object WinCap+RECT
[WinCap]::GetClientRect($hwnd, [ref]$rc) | Out-Null
$w = $rc.Right - $rc.Left
$h = $rc.Bottom - $rc.Top
$bmp = New-Object System.Drawing.Bitmap($w, $h)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$hdc = $g.GetHdc()
$ok = [WinCap]::PrintWindow($hwnd, $hdc, 2)
$g.ReleaseHdc($hdc)
$g.Dispose()
$outPath = if ([System.IO.Path]::IsPathRooted($Out)) { $Out } else { Join-Path $root $Out }
$bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
$bmp.Dispose()
Write-Output "hwnd=$hwnd client=${w}x${h} PrintWindow=$ok saved=$outPath"
if ($proc -and !$proc.HasExited) { $proc.Kill() }
