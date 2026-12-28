# Run on a clean Windows runner. Never replace a developer's existing installation.
param(
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$Payload
)
$ErrorActionPreference = 'Stop'
if ($env:RUNNER_ENVIRONMENT -ne 'github-hosted' -or !$IsWindows) {
    throw 'Only run the installer test on a hosted Windows runner.'
}

$root = "$env:LOCALAPPDATA\Programs\honeyamp"
$exe = "$root\honeyamp.exe"
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'honeyamp.lnk'
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\archhaze24.honeyamp'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
if ((Test-Path $entry) -or (Test-Path $root) -or (Test-Path $link) -or
    (Get-ItemProperty $run -Name honeyamp -ErrorAction SilentlyContinue)) {
    throw 'Found an existing copy of honeyamp.'
}

function Invoke-Setup([string]$File, [int]$Expected = 0) {
    $result = Start-Process -FilePath $File -ArgumentList '/S' -Wait -PassThru
    if ($result.ExitCode -ne $Expected) {
        throw "$File returned $($result.ExitCode), expected $Expected"
    }
}

function Test-Installation {
    foreach ($name in 'honeyamp.exe', 'README.md', 'LICENSE', 'THIRD-PARTY.txt') {
        if ((Get-FileHash "$root\$name").Hash -ne (Get-FileHash "$Payload\$name").Hash) {
            throw "Installed $name differs from the zip."
        }
    }
    $app = Get-ItemProperty $entry
    if ($app.DisplayVersion -ne $Version -or $app.InstallLocation -ne $root -or
        $app.DisplayName -ne 'honeyamp' -or $app.Publisher -ne 'archhaze24' -or
        $app.QuietUninstallString -ne ('"' + $root + '\Uninstall.exe" /S')) {
        throw 'Unexpected entry in Installed apps.'
    }
    $shell = New-Object -ComObject WScript.Shell
    if (!(Test-Path $link) -or $shell.CreateShortcut($link).TargetPath -ne $exe) {
        throw 'Start menu shortcut does not point to the installed player.'
    }
    $reported = & $exe --version | Out-String
    if ($LASTEXITCODE -ne 0 -or !$reported.Contains($Version)) {
        throw "Installed player returned $reported"
    }
}

Invoke-Setup $Installer
Test-Installation
$profileMarker = "$env:APPDATA\honeyamp\setup-test.txt"
New-Item $profileMarker -ItemType File -Value 'keep' -Force | Out-Null
Set-Content "$root\keep.txt" 'unrelated'
if (!(Test-Path $run)) { New-Item $run -Force | Out-Null }
$login = '"' + $exe + '" --background'
Set-ItemProperty $run -Name honeyamp -Value $login

$lock = [IO.File]::OpenRead($exe)
try { Invoke-Setup $Installer 32 } finally { $lock.Dispose() }
Test-Installation
Set-Content "$root\README.md" 'old copy'
Set-ItemProperty $entry -Name DisplayVersion -Value '0.0.0'
Invoke-Setup $Installer
Test-Installation
if ((Get-ItemPropertyValue $run honeyamp) -ne $login) { throw 'Upgrade changed the login item.' }

Invoke-Setup "$root\Uninstall.exe"
if ((Test-Path $entry) -or (Test-Path $link) -or (Get-ItemProperty $run -Name honeyamp -ErrorAction SilentlyContinue)) {
    throw 'Uninstall left a registration behind.'
}
if ((Get-ChildItem $root -Force).Name -ne 'keep.txt' -or (Get-Content $profileMarker) -ne 'keep') {
    throw 'Uninstall removed the wrong files.'
}
