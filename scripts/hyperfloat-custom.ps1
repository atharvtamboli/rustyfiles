# Runs only on an isolated GitHub-hosted Windows desktop.
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or $env:GITHUB_ACTIONS -ne 'true') { throw 'Requires hosted desktop' }
Add-Type -AssemblyName System.Windows.Forms,System.Drawing
function Pump([int]$ms) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do { [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 10 } while ($clock.ElapsedMilliseconds -lt $ms)
}
$form = New-Object Windows.Forms.Form
$form.FormBorderStyle = 'None'
$form.MinimumSize = New-Object Drawing.Size 390,480
$form.SetBounds(80,80,640,520)
$form.Text = 'Custom frame fixture'
$form.Show()
$before = $form.Bounds
Pump 200
$info = New-Object Diagnostics.ProcessStartInfo
$info.FileName = "$pwd\target\debug\examples\hyperfloat_probe.exe"
$info.Arguments = $form.Handle.ToInt64().ToString()
$info.UseShellExecute = $false
$info.RedirectStandardInput = $true
$probe = [Diagnostics.Process]::Start($info)
try {
    Pump 2000
    Write-Host "Custom frame: $($form.Bounds)"
    if ($form.Width -lt 390 -or $form.Width -ge $before.Width) { throw 'Native minimum was not respected' }
    if ($probe.HasExited) { throw 'Probe stopped' }
    $probe.StandardInput.WriteLine('disable')
    $probe.StandardInput.Flush()
    for ($i=0; $i -lt 40 -and !$form.Bounds.Equals($before); $i++) { Pump 100 }
    if (!$form.Bounds.Equals($before)) { throw "Custom restore: $($form.Bounds)" }
    Write-Host 'Custom frame, native minimum and restore passed'
} finally {
    if (!$probe.HasExited) { $probe.StandardInput.Close(); Pump 300 }
    $form.Dispose()
}
