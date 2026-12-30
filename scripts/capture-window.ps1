# Saves a picture of Zipline's window, even when other windows cover it.
# Example: .\capture-window.ps1 -Out shot.png -Width 1080 -Height 680 -Click 400,200
param(
    [Parameter(Mandatory)] [string] $Out,
    [int] $Width, [int] $Height,
    # Position inside the window to click first, in screen pixels.
    [int[]] $Click,
    [switch] $RightClick,
    # A virtual key code to press, such as 46 for Delete.
    [int] $Key,
    [int] $Wait = 700,
    # Copies the screen, which includes menus that reach outside the window.
    [switch] $Screen
)
Add-Type -AssemblyName System.Drawing
Add-Type @'
using System; using System.Runtime.InteropServices;
public class Win {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rt, B; }
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out R r, int s);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [StructLayout(LayoutKind.Sequential)] public struct P { public int X, Y; }
  [DllImport("user32.dll")] public static extern bool ScreenToClient(IntPtr h, ref P p);
  [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
}
'@
[Win]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$h = (Get-Process zipline -ErrorAction Stop | Where-Object MainWindowHandle -ne 0 | Select-Object -First 1).MainWindowHandle
if (-not $h) { throw 'Zipline has no window open.' }
if ($Width) { [Win]::SetWindowPos($h, [IntPtr]::Zero, 0, 0, $Width, $Height, 0x16) | Out-Null }
$r = New-Object Win+R
[Win]::GetWindowRect($h, [ref] $r) | Out-Null
if ($Click) {
    # Sent to the window itself, so the real pointer and the window in front
    # stay as they are. Hover effects from the real pointer don't appear.
    $c = New-Object Win+P; $c.X = $r.L + $Click[0]; $c.Y = $r.T + $Click[1]
    [Win]::ScreenToClient($h, [ref] $c) | Out-Null
    $at = [IntPtr] (($c.Y -shl 16) -bor ($c.X -band 0xffff))
    $down, $up, $held = if ($RightClick) { 0x204, 0x205, 2 } else { 0x201, 0x202, 1 }
    [Win]::PostMessage($h, 0x200, [IntPtr]::Zero, $at) | Out-Null
    Start-Sleep -Milliseconds 60
    [Win]::PostMessage($h, $down, [IntPtr] $held, $at) | Out-Null
    Start-Sleep -Milliseconds 60
    [Win]::PostMessage($h, $up, [IntPtr]::Zero, $at) | Out-Null
}
if ($Key) {
    [Win]::PostMessage($h, 0x100, [IntPtr] $Key, [IntPtr]::Zero) | Out-Null
    [Win]::PostMessage($h, 0x101, [IntPtr] $Key, [IntPtr]::Zero) | Out-Null
}
Start-Sleep -Milliseconds $Wait
$w, $t = ($r.Rt - $r.L), ($r.B - $r.T)
$all = New-Object System.Drawing.Bitmap $w, $t
$g = [System.Drawing.Graphics]::FromImage($all)
if ($Screen) { $g.CopyFromScreen($r.L, $r.T, 0, 0, $all.Size) }
else { $dc = $g.GetHdc(); [Win]::PrintWindow($h, $dc, 2) | Out-Null; $g.ReleaseHdc($dc) }
# Leave out the invisible resize border.
$v = New-Object Win+R
[Win]::DwmGetWindowAttribute($h, 9, [ref] $v, 16) | Out-Null
$area = New-Object System.Drawing.Rectangle ($v.L - $r.L), ($v.T - $r.T), ($v.Rt - $v.L), ($v.B - $v.T)
$all.Clone($area, $all.PixelFormat).Save($Out)
"$($area.Width) x $($area.Height) at $([Win]::GetDpiForWindow($h)) dpi"
