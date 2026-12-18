# Deliberately restricted to disposable, hosted Windows runners. No user apps.
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_ACTIONS -ne 'true') { throw 'Requires hosted Actions desktop' }
Add-Type -AssemblyName System.Windows.Forms, System.Drawing, PresentationCore
Add-Type -ReferencedAssemblies System.Drawing @'
using System;
using System.Runtime.InteropServices;
public class DesktopFixture {
    [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern IntPtr WindowFromPoint(System.Drawing.Point pt);
    [DllImport("user32.dll")] public static extern void keybd_event(byte key, byte scan, uint flags, UIntPtr extra);
    [DllImport("user32.dll")] public static extern bool GetLayeredWindowAttributes(IntPtr hwnd, out uint color, out byte alpha, out uint flags);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern void mouse_event(uint flags, uint x, uint y, uint data, UIntPtr extra);
}
'@
[void][DesktopFixture]::SetProcessDPIAware()
New-Item -ItemType Directory -Force evidence,fixture-settings | Out-Null
if (Get-Command Set-DisplayResolution -ErrorAction SilentlyContinue) {
    try { Set-DisplayResolution -Width 1920 -Height 1080 -Force -ErrorAction Stop } catch { Write-Host 'Using current display mode' }
}
$work = [Windows.Forms.Screen]::PrimaryScreen.WorkingArea
Write-Host "Work area $work"
$back = New-Object Windows.Forms.Form
$back.FormBorderStyle = 'None'
$back.StartPosition = 'Manual'
$back.Bounds = $work
$back.BackColor = [Drawing.Color]::FromArgb(34,54,78)
$back.Show()
$forms = @()
$gif = New-Object Windows.Media.Imaging.GifBitmapEncoder
function Pump([int]$ms) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do { [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 8 } while ($timer.ElapsedMilliseconds -lt $ms)
}
function Frame([string]$name = '') {
    $bmp = New-Object Drawing.Bitmap $work.Width,$work.Height
    $g = [Drawing.Graphics]::FromImage($bmp)
    try {
        $g.CopyFromScreen($work.Location,[Drawing.Point]::Empty,$work.Size)
        if ($name) { $bmp.Save("$pwd\evidence\$name.png",[Drawing.Imaging.ImageFormat]::Png) }
        $stream = New-Object IO.MemoryStream
        $bmp.Save($stream,[Drawing.Imaging.ImageFormat]::Png)
        $stream.Position = 0
        $source = [Windows.Media.Imaging.BitmapFrame]::Create($stream,0,1)
        $meta = New-Object Windows.Media.Imaging.BitmapMetadata 'gif'
        $meta.SetQuery('/grctlext/Delay',[uint16]10)
        $gif.Frames.Add([Windows.Media.Imaging.BitmapFrame]::Create($source,$null,$meta,$null))
        $stream.Dispose()
    } finally { $g.Dispose(); $bmp.Dispose() }
}
function ClickStrip($form, $offset) {
    [void][DesktopFixture]::SetCursorPos(($form.Left+$offset),($form.Top-13))
    Pump 180
    Write-Host "Click $offset on $($form.Text) at $([Windows.Forms.Cursor]::Position), target $([DesktopFixture]::WindowFromPoint([Windows.Forms.Cursor]::Position))"
    [DesktopFixture]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
    Pump 50
    [DesktopFixture]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
}
function ClickDocument($window) {
    [void][DesktopFixture]::SetCursorPos(($window.Left+100),($window.Top+110))
    Pump 100
    [DesktopFixture]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
    Pump 50
    [DesktopFixture]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
    Pump 250
    if ([DesktopFixture]::GetForegroundWindow() -ne $window.Handle) { throw 'Fixture lost focus' }
}
function ToggleFloat($window) {
    if ([DesktopFixture]::GetForegroundWindow() -ne $window.Handle) { throw 'Unexpected shortcut target' }
    foreach ($vk in 17,18,70) { [DesktopFixture]::keybd_event($vk,0,0,[UIntPtr]::Zero) }
    foreach ($vk in 70,18,17) { [DesktopFixture]::keybd_event($vk,0,2,[UIntPtr]::Zero) }
    Pump 900
}
try {
    1..5 | ForEach-Object {
        $form = New-Object Windows.Forms.Form
        $form.StartPosition = 'Manual'
        $form.SetBounds((20+40*$_),(55+20*$_),640,480)
        $form.Text = "Test document $_"
        $field = New-Object Windows.Forms.TextBox
        $field.Multiline = $true
        $field.Dock = 'Fill'
        $field.Text = "Editable test document $_"
        $form.Controls.Add($field)
        $form.Show()
        $forms += $form
    }
    Pump 300
    $before = @($forms | ForEach-Object { $_.Bounds })
    $info = New-Object Diagnostics.ProcessStartInfo
    $info.FileName = "$pwd\target\debug\examples\hyperfloat_probe.exe"
    $info.Arguments = ($forms | ForEach-Object { $_.Handle.ToInt64() }) -join ' '
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $probe = [Diagnostics.Process]::Start($info)
    Pump 2000
    Frame 'five'
    $probe.StandardInput.WriteLine('status')
    $probe.StandardInput.Flush()
    $status = $probe.StandardOutput.ReadLineAsync()
    for ($n = 0; $n -lt 30 -and !$status.IsCompleted; $n++) { Pump 100 }
    $registered = $status.IsCompleted -and $status.Result -eq 'shortcut_failed=false'
    if ($status.IsCompleted) { Write-Host "Probe response [$($status.Result)]" }
    if ($probe.HasExited) { throw "Probe stopped before controls, exit $($probe.ExitCode)" }
    foreach ($form in $forms) {
        Write-Host $form.Bounds
        if ($form.Width -ne 300 -or $form.Height -ne 450) { throw 'Unexpected dimensions at 96 DPI' }
    }
    $positions = @($forms | ForEach-Object { $_.Left } | Sort-Object)
    for ($i = 1; $i -lt 5; $i++) {
        if ($positions[$i] - $positions[$i-1] -lt 312) { throw "Overlapping windows $positions" }
    }
    ClickStrip $forms[4] 33
    1..10 | ForEach-Object { Pump 65; Frame }
    Frame 'collapsed'
    if (![DesktopFixture]::IsIconic($forms[4].Handle)) { throw 'Yellow control' }
    $focusBefore = [DesktopFixture]::GetForegroundWindow()
    [void][DesktopFixture]::SetCursorPos(($work.Right-12),($work.Top+$work.Height/2))
    1..9 | ForEach-Object { Pump 65; Frame }
    $hovered = ![DesktopFixture]::IsIconic($forms[4].Handle)
    $focusKept = $focusBefore -eq [DesktopFixture]::GetForegroundWindow()
    Write-Host "Hover expanded $hovered, foreground preserved $focusKept"
    if ($hovered) {
        Frame 'expanded'
        ClickStrip $forms[4] 33
        Pump 500
    }
    ClickStrip $forms[2] 15
    Pump 1000
    $closed = $forms[2].IsDisposed
    Write-Host "Closed $closed"
    Frame 'close'
    ClickStrip $forms[3] 51
    Pump 800
    $restored = $forms[3].Bounds.Equals($before[3])
    Write-Host "Green restored $restored"
    Frame 'green'
    ClickDocument $forms[0]
    [Windows.Forms.SendKeys]::SendWait('floatcheck')
    Pump 100
    if (!$forms[0].Controls[0].Text.Contains('floatcheck')) { throw 'Keyboard input' }
    Write-Host 'Native text editing passed'
    [uint32]$key = 0
    [byte]$alpha = 0
    [uint32]$flags = 0
    if (![DesktopFixture]::GetLayeredWindowAttributes($forms[1].Handle,[ref]$key,[ref]$alpha,[ref]$flags) -or $alpha -ne 242) {
        throw "Expected inactive opacity 242, read $alpha"
    }
    Write-Host "Inactive opacity $alpha"
    ToggleFloat $forms[0]
    if (!$forms[0].Bounds.Equals($before[0])) { throw 'Ctrl+Alt+F restore' }
    ToggleFloat $forms[0]
    if ($forms[0].Width -ne 300 -or $forms[0].Height -ne 450) { throw 'Ctrl+Alt+F float' }
    Write-Host 'Ctrl+Alt+F restored and re-floated the foreground fixture'
    $dragY = $forms[0].Top - 13
    [void][DesktopFixture]::SetCursorPos(($forms[0].Left + 150),$dragY)
    Pump 150
    [DesktopFixture]::mouse_event(2,0,0,0,[UIntPtr]::Zero)
    Pump 120
    [void][DesktopFixture]::SetCursorPos(165,$dragY)
    Pump 220
    [DesktopFixture]::mouse_event(4,0,0,0,[UIntPtr]::Zero)
    Pump 400
    if ($forms[0].Left -ne 12) { throw "Snap at $($forms[0].Left)" }
    Write-Host 'Magnetic snap to 12 px'
    $probe.StandardInput.WriteLine('retract')
    $probe.StandardInput.Flush()
    ClickDocument $forms[1]
    [void][DesktopFixture]::SetCursorPos(800,150)
    Pump 1400
    if ([DesktopFixture]::IsIconic($forms[1].Handle)) { throw 'Retracted foreground document' }
    $forms[3].Activate()
    Pump 1600
    if (![DesktopFixture]::IsIconic($forms[1].Handle)) { throw 'Did not retract inactive document' }
    Frame 'stack'
    $icons = @(-29,29 | ForEach-Object {
        $pt = New-Object Drawing.Point ($work.Right-12),([int]($work.Height/2)+$_)
        [DesktopFixture]::WindowFromPoint($pt)
    })
    if ($icons[0] -eq $icons[1]) { throw 'Expected two distinct stacked icons' }
    Write-Host "Auto-retraction and two edge handles $icons"
    $probe.StandardInput.WriteLine('manual')
    $probe.StandardInput.Flush()
    Pump 150
    $probe.StandardInput.WriteLine('disable')
    $probe.StandardInput.Flush()
    for ($n = 0; $n -lt 40; $n++) {
        Pump 100
        $pending = @(0,1,4 | Where-Object { !$forms[$_].Bounds.Equals($before[$_]) -or [DesktopFixture]::IsIconic($forms[$_].Handle) })
        if ($pending.Count -eq 0) { break }
    }
    Frame 'restored'
    foreach ($i in 0,1,4) {
        Write-Host "Restore $i expected $($before[$i]) actual $($forms[$i].Bounds), minimized $([DesktopFixture]::IsIconic($forms[$i].Handle))"
    }
    if ($pending.Count) { throw "Restore $pending" }
    if (!$closed) { throw 'Red control' }
    if (!$restored) { throw 'Green control' }
    if (!$focusKept) { throw 'Focus changed on hover' }
    if (!$registered) { throw 'No successful registration response' }
    if (!$hovered) { throw 'Hover did not expand' }
} finally {
    if ($probe -and !$probe.HasExited) { $probe.StandardInput.Close(); Pump 300 }
    foreach ($form in $forms) { $form.Dispose() }
    $back.Dispose()
    if ($gif.Frames.Count) {
        $file = [IO.File]::Create("$pwd\evidence\desktop.gif")
        try { $gif.Save($file) } finally { $file.Dispose() }
    }
}
