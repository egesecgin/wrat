# What the unit tests cannot show, on a real Windows desktop:
#   the installer, the login service, the hotkey opening a window, the paste.
#
#   scripts/ci/windows-smoke.ps1 -Exe target\debug\wrat.exe
#
# Changes the user's PATH, Run key and clipboard and presses keys: for a CI
# runner or a throwaway machine.
param([Parameter(Mandatory)][string]$Exe)
$ErrorActionPreference = 'Stop'
$exe = (Resolve-Path $Exe).Path
$work = Join-Path ([IO.Path]::GetTempPath()) "wrat smoke $PID"
New-Item -ItemType Directory $work | Out-Null
$env:WRAT_HOME = Join-Path $work 'home'
$env:WRAT_NO_UPDATE_CHECK = '1'
$data = Join-Path $env:WRAT_HOME 'data\wrat'
$log = Join-Path $data 'daemon.log'

function Step($name) { Write-Host "== $name" }
function Await($what, [scriptblock]$test, $seconds = 15) {
    $end = (Get-Date).AddSeconds($seconds)
    while ((Get-Date) -lt $end) {
        if (& $test) { Write-Host "ok: $what"; return }
        Start-Sleep -Milliseconds 200
    }
    if (Test-Path $log) { Write-Host '-- daemon.log'; Get-Content $log }
    throw "did not happen: $what"
}
function Wrat {
    & $script:exe @args
    if ($LASTEXITCODE -ne 0) { throw "wrat $args exited with $LASTEXITCODE" }
}

Step 'the installer, with a pretend release in place of GitHub'
$release = Join-Path $work 'release'
New-Item -ItemType Directory $release | Out-Null
$zip = Join-Path $release 'wrat-x86_64-pc-windows-msvc.zip'
Compress-Archive -Path $exe -DestinationPath $zip
$hash = (Get-FileHash $zip).Hash.ToLower()
# A function goes before the cmdlet of the same name.
function global:Invoke-WebRequest {
    param([switch]$UseBasicParsing, $Uri, $OutFile)
    Copy-Item (Join-Path $global:wratRelease (Split-Path $Uri -Leaf)) $OutFile
}
$global:wratRelease = $release
$env:WRAT_BIN_DIR = Join-Path $work 'bin dir'
$env:WRAT_NO_SETUP = '1'
$installer = Join-Path $PSScriptRoot '..\..\install.ps1'
Set-Content (Join-Path $release 'SHA256SUMS') "$('0' * 64)  wrat-x86_64-pc-windows-msvc.zip"
$refused = $false
try { & $installer } catch { $refused = "$_" -match 'checksum mismatch' }
if (-not $refused) { throw 'a wrong checksum was not refused' }
Set-Content (Join-Path $release 'SHA256SUMS') "$hash  wrat-x86_64-pc-windows-msvc.zip"
& $installer
& $installer
Remove-Item function:global:Invoke-WebRequest
$exe = Join-Path $env:WRAT_BIN_DIR 'wrat.exe'
Wrat --version
$path = [Environment]::GetEnvironmentVariable('Path', 'User') -split ';'
if (@($path | Where-Object { $_ -eq $env:WRAT_BIN_DIR }).Count -ne 1) { throw 'not on the PATH once' }

Step 'the listener, from a path with a space in it'
$settings = Join-Path $env:WRAT_HOME 'config\wrat'
New-Item -ItemType Directory $settings -Force | Out-Null
[IO.File]::WriteAllText((Join-Path $settings 'config.json'), '{"hotkey": "ctrl+alt+f9", "setup_done": true}')
Wrat service install
Await 'the listener says what it listens for' { (Test-Path $log) -and ((Get-Content $log -Raw) -match 'listening for ctrl\+alt\+f9') }
$first = Get-Content (Join-Path $data 'daemon.pid')
Wrat service restart
Await 'a restart is a new process' { (Get-Content (Join-Path $data 'daemon.pid')) -ne $first }
if (Get-Process -Id $first -ErrorAction SilentlyContinue) { throw 'the old listener still runs' }
Start-Sleep 2

Step 'the hotkey opens a window'
Add-Type -Namespace Smoke -Name Keys -MemberDefinition @'
[DllImport("user32.dll")] public static extern void keybd_event(byte vk, byte scan, uint flags, System.UIntPtr extra);
'@
foreach ($vk in 0x11, 0x12, 0x78) { [Smoke.Keys]::keybd_event($vk, 0, 0, [UIntPtr]::Zero) }
Start-Sleep -Milliseconds 60
foreach ($vk in 0x78, 0x12, 0x11) { [Smoke.Keys]::keybd_event($vk, 0, 2, [UIntPtr]::Zero) }
$instance = Join-Path $data 'instance.pid'
Await 'wrat --hotkey is running' { (Test-Path $instance) -and (Get-Process -Id (Get-Content $instance) -ErrorAction SilentlyContinue) }
Stop-Process -Id (Get-Content $instance)
Wrat service uninstall
$left = @(Get-CimInstance Win32_Process -Filter "Name = 'wrat.exe'")
if ($left.Count) { throw "still running: $($left.CommandLine)" }

Step 'text is pasted into another window'
$got = Join-Path $work 'pasted.txt'
$form = Join-Path $work 'form.ps1'
Set-Content $form @'
param($got)
Add-Type -AssemblyName System.Windows.Forms
$form = New-Object Windows.Forms.Form
$box = New-Object Windows.Forms.TextBox
$form.Controls.Add($box)
$box.Add_TextChanged({ [IO.File]::WriteAllText($got, $box.Text) })
$form.Add_Shown({ [IO.File]::WriteAllText("$got.window", "$($form.Handle)") })
[void]$form.ShowDialog()
'@
$target = Start-Process powershell -PassThru -WindowStyle Hidden -ArgumentList @(
    '-NoProfile', '-STA', '-ExecutionPolicy', 'Bypass', '-File', "`"$form`"", "`"$got`"")
try {
    Await 'the window to paste into is open' { (Test-Path "$got.window") -and (Get-Content "$got.window") } 30
    $env:WRAT_PASTE_TEST = Get-Content "$got.window"
    cargo test -p wrat-core --locked pasted_into_a_real_window -- --ignored --nocapture
    if ($LASTEXITCODE -ne 0) { throw 'the paste test failed' }
    Await 'the text arrived' { (Test-Path $got) -and ((Get-Content $got -Raw) -eq 'wrat was here') }
} finally {
    Stop-Process -Id $target.Id -ErrorAction SilentlyContinue
}
Write-Host 'all of it works'
