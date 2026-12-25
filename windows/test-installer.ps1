# Builds the installer with the debug yagura.exe of `cargo test`, and installs and
# updates yagura with it, by hand and as a yagura does that updates itself.
#
#   cargo test --locked --target x86_64-pc-windows-msvc
#   windows\test-installer.ps1
#
# Only for CI: it would replace the yagura that is installed for you, and remove it in
# the end.
param([string] $Script = "$PSScriptRoot\yagura.iss")

$ErrorActionPreference = 'Stop'
if (-not $env:CI) { throw 'This is for CI: it replaces and removes the installed yagura.' }

$work = Join-Path ([IO.Path]::GetTempPath()) "yagura-installer-$PID"
New-Item -ItemType Directory $work | Out-Null
& "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe" /Q /DProfile=debug "/O$work" $Script
if ($LASTEXITCODE) { throw 'ISCC failed' }
$setup = "$work\yagura-windows-setup.exe"

$user = 'yagura-test'

# With a space, as a folder of one's own may have.
$dir = "$work\in here"
$exe = "$dir\yagura.exe"
$new = (Get-FileHash "$PSScriptRoot\..\target\x86_64-pc-windows-msvc\debug\yagura.exe").Hash

function Check($what, $ok) {
    if (-not $ok) { throw "Not so: $what" }
    "  ok: $what"
}

# What yagura has written down for the user (src/update/store.rs, src/project_colors.rs),
# with a new version that waits, and the settings.
$data = "$env:LOCALAPPDATA\yagura"
$updates = 'state', 'running', 'install.log', 'ready\yagura-update.txt',
    'ready\yagura-windows-setup.exe' | ForEach-Object { "$data\updates\$_" }
$others = "$data\project-colors", "$env:USERPROFILE\.config\yagura\yagura.toml"
foreach ($file in $updates + $others) {
    if (-not (Test-Path $file)) { New-Item $file -Force -Value "# made up`n" | Out-Null }
}
function Get-Hashes($files) {
    ($files | ForEach-Object { (Get-FileHash $_ -ErrorAction Ignore).Hash }) -join ' '
}
$kept = Get-Hashes $updates

# Who notifications are from, for Windows.
$identity = 'HKCU:\Software\Classes\AppUserModelId\BettaLab.yagura'

# What is installed before an update: something at the end of the file makes it another
# one, and it still runs.
function Set-Old {
    [IO.File]::AppendAllText($exe, 'old')
    $script:old = (Get-FileHash $exe).Hash
}
function Test-Exe($hash) { (Get-FileHash $exe).Hash -eq $hash }

function Get-Yagura { @(Get-Process yagura -ErrorAction Ignore | Where-Object Path -eq $exe) }
function Start-Yagura {
    $process = Start-Process $exe -PassThru
    Start-Sleep 2
    if ($process.HasExited) { throw "yagura does not run here: $($process.ExitCode)" }
    $process
}
function Stop-Yagura {
    Get-Yagura | ForEach-Object { $_.Kill(); $_.WaitForExit() }
}

# Starts the installer as somebody does who wants no questions.
function Start-Setup($name, $more) {
    "$name $more" | Out-Host
    $arguments = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/SP-', '/NORESTART', '/NOCANCEL',
        '/NOCLOSEAPPLICATIONS', '/CURRENTUSER', "/DIR=`"$dir`"", "/LOG=`"$work\$name.log`"") + $more
    $script:start = Get-Date
    Start-Process $setup -ArgumentList $arguments -PassThru
}
# Its exit code, and in $seconds how long it took.
function Wait-Setup($process) {
    if (-not $process.WaitForExit(90000)) { $process.Kill($true); throw 'Setup does not end' }
    $script:seconds = ((Get-Date) - $start).TotalSeconds
    if ((Get-Hashes $updates) -ne $kept) { throw 'Setup has changed what is kept for updates' }
    $process.ExitCode
}
function Invoke-Setup($name, $more) { Wait-Setup (Start-Setup $name $more) }

try {
    # By hand, without the two parameters: it neither waits nor starts anything.
    $code = Invoke-Setup 'first' @()
    Check 'it is installed' (($code -eq 0) -and (Test-Exe $new))
    Check 'nothing was started' ((Get-Yagura).Count -eq 0)
    $shown = Get-ItemProperty $identity
    Check 'Windows knows its name and its icon' (
        ($shown.DisplayName -eq 'yagura') -and (Test-Path $shown.IconUri))

    foreach ($none in @(), @('/UPDATE=0', '/RELAUNCH=0')) {
        Set-Old
        $yagura = Start-Yagura
        $code = Invoke-Setup 'in-use' $none
        Check 'it gives up at once' (($code -eq 5) -and ($seconds -lt 20))
        Check 'the old one is still there and runs' ((Test-Exe $old) -and -not $yagura.HasExited)
        Check 'nothing else was started' ((Get-Yagura).Count -eq 1)
        Stop-Yagura

        $code = Invoke-Setup 'over-it' $none
        Check 'the new one is there' (($code -eq 0) -and (Test-Exe $new))
        Check 'nothing was started' ((Get-Yagura).Count -eq 0)
    }

    # As an update: yagura still runs for a moment.
    Set-Old
    $yagura = Start-Yagura
    $process = Start-Setup 'update' @('/UPDATE=1')
    Start-Sleep 8
    Check 'it waits' (-not $process.HasExited -and (Test-Exe $old))
    Stop-Yagura
    $code = Wait-Setup $process
    Check 'then the new one is there' (($code -eq 0) -and (Test-Exe $new))
    Check 'nothing was started' ((Get-Yagura).Count -eq 0)

    # The same, and back again at once.
    Set-Old
    $yagura = Start-Yagura
    $process = Start-Setup 'relaunch' @('/UPDATE=1', '/RELAUNCH=1')
    Start-Sleep 3
    Stop-Yagura
    $code = Wait-Setup $process
    Check 'the new one is there' (($code -eq 0) -and (Test-Exe $new))
    Start-Sleep 2
    Check 'and it runs' ((Get-Yagura).Count -eq 1)
    Stop-Yagura

    # The power went off at the wrong moment.
    Remove-Item $exe
    $code = Invoke-Setup 'missing' @('/UPDATE=1')
    Check 'it is there again' (($code -eq 0) -and (Test-Exe $new) -and ($seconds -lt 20))

    # yagura does not end.
    Set-Old
    $yagura = Start-Yagura
    $code = Invoke-Setup 'too-long' @('/UPDATE=1', '/RELAUNCH=1')
    Check 'it gives up after 30 seconds' (($code -eq 7) -and ($seconds -ge 29))
    Check 'the old one is still there and runs' ((Test-Exe $old) -and -not $yagura.HasExited)
    Start-Sleep 2
    Check 'and another one was started' ((Get-Yagura).Count -eq 2)
    Stop-Yagura

    # What yagura itself does to get there (tests/update/windows.rs).
    $env:YAGURA_TEST_SETUP = $setup
    $env:YAGURA_TEST_FOLDER = $dir
    cargo test --locked --target x86_64-pc-windows-msvc --bin yagura -- `
        --ignored --nocapture the_installer_takes_over | Tee-Object -Variable lines
    Check 'yagura hands over to it' (($LASTEXITCODE -eq 0) -and ($lines -match 'ok\. 1 passed'))
    Stop-Yagura
    Check 'what is kept for updates is still there' ((Get-Hashes $updates) -eq $kept)

    # Whether yagura would do that at all. It decides by the folder that it runs from, what
    # the installer has written down, and who runs it. So this starts the tests from there.
    $build = cargo test --locked --target x86_64-pc-windows-msvc --bin yagura --no-run --message-format json
    $test = ($build | ForEach-Object { $_ | ConvertFrom-Json } | Where-Object executable).executable
    $ask = '--ignored', '--nocapture', 'what_is_installed_can_be_replaced'
    Copy-Item $test "$dir\test.exe"
    $env:YAGURA_TEST_WHY_NOT = 'it runs as administrator'
    & "$dir\test.exe" @ask | Tee-Object -Variable lines
    Check 'an administrator has to do it by hand' (($LASTEXITCODE -eq 0) -and ($lines -match 'ok\. 1 passed'))
    Remove-Item "$dir\test.exe", Env:\YAGURA_TEST_WHY_NOT

    # In CI, this script runs as an administrator. Most people are not.
    $theirs = "$work\theirs"
    New-Item -ItemType Directory $theirs | Out-Null
    Copy-Item $setup, $test $theirs
    @"
    start "" /wait "%~dp0yagura-windows-setup.exe" /VERYSILENT /SUPPRESSMSGBOXES /SP- /CURRENTUSER "/DIR=%~dp0app" "/LOG=%~dp0theirs.log"
    echo Setup has ended with %ERRORLEVEL%
    copy "%~dp0$(Split-Path -Leaf $test)" "%~dp0app\test.exe"
    "%~dp0app\test.exe" $ask
"@ | Set-Content "$theirs\ask.cmd" -Encoding ascii
    $password = ConvertTo-SecureString "$(New-Guid)aA1!" -AsPlainText -Force
    New-LocalUser $user -Password $password | Out-Null
    icacls $theirs /grant "${user}:(OI)(CI)M" | Out-Null
    # Not with Start-Process: it hands over the environment of this script, and with that
    # the folders of the wrong user. Like this, Windows makes a new one.
    $start = [Diagnostics.ProcessStartInfo]::new('cmd.exe', "/c $theirs\ask.cmd > $theirs\ask.log 2>&1")
    $start.UserName = $user
    $start.Domain = $env:COMPUTERNAME
    $start.Password = $password
    $start.LoadUserProfile = $true
    $start.WorkingDirectory = $theirs
    $process = [Diagnostics.Process]::Start($start)
    if (-not $process.WaitForExit(90000)) { $process.Kill($true) }
    Get-Content "$theirs\ask.log" | Tee-Object -Variable lines
    Check 'for anybody else, yagura does it' ([bool] ($lines -match 'ok\. 1 passed'))

    # Of what yagura has written down, only that goes away with it, and what was open. A
    # yagura from above has done the latter.
    $before = Get-Hashes $others
    Check 'what was open is written down' (Test-Path "$data\restore\*.lock")
    $process = Start-Process "$dir\unins000.exe" -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES' -PassThru
    $process.WaitForExit()
    Check 'it is gone' (($process.ExitCode -eq 0) -and -not (Test-Path $exe))
    Check 'Windows does not know it any more' (-not (Test-Path $identity))
    Check 'the settings and the colors are still there' ((Get-Hashes $others) -eq $before)
    Check 'what was kept for updates is gone' (-not (Test-Path "$data\updates"))
    Check 'what was open is gone' (-not (Test-Path "$data\restore"))
} catch {
    Get-ChildItem "$work\*.log", "$work\theirs\theirs.log" -ErrorAction Ignore | ForEach-Object { "--- $($_.Name)"; Get-Content $_ | Select-Object -Last 30 }
    throw
} finally {
    Stop-Yagura
    Remove-LocalUser $user -ErrorAction Ignore
}
