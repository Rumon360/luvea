# Saves a picture of Zipline's window, even when other windows cover it.
# Example: .\capture-window.ps1 -Out shot.png -Width 1080 -Height 680 -Click 400,200
param(
    [Parameter(Mandatory)] [string] $Out,
    [int] $Width, [int] $Height,
    # Position inside the window to click first, in screen pixels.
    [int[]] $Click,
    [switch] $RightClick,
    [string] $Keys,
    [int] $Wait = 700,
    # Copies the screen, which includes menus that reach outside the window.
    [switch] $Screen
)
Add-Type -AssemblyName System.Drawing, System.Windows.Forms
Add-Type @'
using System; using System.Runtime.InteropServices;
public class Win {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Rt, B; }
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("dwmapi.dll")] public static extern int DwmGetWindowAttribute(IntPtr h, int a, out R r, int s);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int w, int t, uint f);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr dc, uint f);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, int x, int y, int d, IntPtr e);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
}
'@
[Win]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null
$h = (Get-Process zipline -ErrorAction Stop | Where-Object MainWindowHandle -ne 0 | Select-Object -First 1).MainWindowHandle
if (-not $h) { throw 'Zipline has no window open.' }
if ($Width) { [Win]::SetWindowPos($h, [IntPtr]::Zero, 0, 0, $Width, $Height, 0x16) | Out-Null }
$r = New-Object Win+R
[Win]::GetWindowRect($h, [ref] $r) | Out-Null
if ($Click -or $Keys) {
    [Win]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Milliseconds 150
    # Never send input to somebody else's window.
    if ([Win]::GetForegroundWindow() -ne $h) { throw 'Zipline is not in front.' }
    if ($Click) {
        [Win]::SetCursorPos($r.L + $Click[0], $r.T + $Click[1]) | Out-Null
        $down, $up = if ($RightClick) { 8, 16 } else { 2, 4 }
        [Win]::mouse_event($down, 0, 0, 0, [IntPtr]::Zero)
        [Win]::mouse_event($up, 0, 0, 0, [IntPtr]::Zero)
        Start-Sleep -Milliseconds 150
    }
    if ($Keys) { [System.Windows.Forms.SendKeys]::SendWait($Keys) }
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
