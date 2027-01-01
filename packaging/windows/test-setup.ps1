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
$custom = Join-Path $env:RUNNER_TEMP 'Мои приложения\Музыкальный плеер'
$exe = "$root\honeyamp.exe"
$link = Join-Path ([Environment]::GetFolderPath('Programs')) 'honeyamp.lnk'
$desktop = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'honeyamp.lnk'
$entry = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\archhaze24.honeyamp'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
if ((Test-Path $entry) -or (Test-Path $root) -or (Test-Path $custom) -or
    (Test-Path $link) -or (Test-Path $desktop) -or
    (Get-ItemProperty $run -Name honeyamp -ErrorAction SilentlyContinue)) {
    throw 'Found an existing copy of honeyamp.'
}

function Invoke-Setup([string]$File, [int]$Expected = 0, [string]$Destination) {
    # NSIS reads the entire unquoted tail after /D=, including spaces.
    $options = if ($Destination) { "/S /D=$Destination" } else { '/S' }
    $result = Start-Process -FilePath $File -ArgumentList $options -Wait -PassThru
    if ($result.ExitCode -ne $Expected) {
        throw "$File returned $($result.ExitCode), expected $Expected"
    }
}

function Assert-Shortcut([string]$Path, [string]$Expected) {
    if (!(Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "Missing shortcut '$Path' for '$Expected'."
    }
    # Read the target as a Shell item so the system code page cannot alter its name.
    $file = Get-Item -LiteralPath $Path
    $shell = New-Object -ComObject Shell.Application
    $item = $shell.NameSpace($file.DirectoryName).ParseName($file.Name)
    $actual = $item.GetLink.Target.Path
    if (![string]::Equals($actual, $Expected, [StringComparison]::OrdinalIgnoreCase)) {
        throw "Shortcut '$Path' points to '$actual', expected '$Expected'."
    }
}

function Test-Installation([switch]$DesktopShortcut) {
    Write-Host "Checking '$exe' with desktop shortcut $($DesktopShortcut.IsPresent)"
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
    Assert-Shortcut $link $exe
    if ($DesktopShortcut) {
        Assert-Shortcut $desktop $exe
    } elseif (Test-Path -LiteralPath $desktop) {
        throw "Unexpected desktop shortcut '$desktop'."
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

$shell = New-Object -ComObject WScript.Shell
$startLink = $shell.CreateShortcut($link)
$startLink.Arguments = '--background'
$startLink.Save()
# Run a copy in place to observe the uninstaller's own exit code.
$remove = Join-Path $env:RUNNER_TEMP 'test-honeyamp-uninstall.exe'
Copy-Item "$root\Uninstall.exe" $remove
foreach ($name in 'honeyamp.exe', 'README.md', 'LICENSE', 'THIRD-PARTY.txt', 'Uninstall.exe') {
    $lock = [IO.File]::OpenRead("$root\$name")
    try {
        Invoke-Setup $Installer 32
        $result = Start-Process -FilePath $remove -ArgumentList "/S _?=$root" -Wait -PassThru
        if ($result.ExitCode -ne 32) { throw "Uninstall did not stop for locked $name." }
    } finally { $lock.Dispose() }
    Test-Installation
    if ((Get-ItemPropertyValue $run honeyamp) -ne $login) { throw "Changed the login item with $name in use." }
}
Set-Content "$root\README.md" 'old copy'
Set-ItemProperty $entry -Name DisplayVersion -Value '0.0.0'
Invoke-Setup $Installer -Destination $custom
Test-Installation
if ($shell.CreateShortcut($link).Arguments -ne '--background') { throw 'Upgrade reset the Start menu shortcut.' }
if (Test-Path $custom) { throw 'Upgrade moved the app.' }
if ((Get-ItemPropertyValue $run honeyamp) -ne $login) { throw 'Upgrade changed the login item.' }

Invoke-Setup "$root\Uninstall.exe"
if ((Test-Path $entry) -or (Test-Path $link) -or (Get-ItemProperty $run -Name honeyamp -ErrorAction SilentlyContinue)) {
    throw 'Uninstall left a registration behind.'
}
if ((Get-ChildItem $root -Force).Name -ne 'keep.txt' -or (Get-Content $profileMarker) -ne 'keep') {
    throw 'Uninstall removed the wrong files.'
}

# Reinstall in a different folder. A collision must not overwrite a portable copy.
$root = $custom
$exe = "$root\honeyamp.exe"
New-Item $root -ItemType Directory -Force | Out-Null
Set-Content "$root\README.md" 'unrelated'
Invoke-Setup $Installer -Destination $root -Expected 183
if ((Get-Content "$root\README.md") -ne 'unrelated' -or (Test-Path $exe) -or (Test-Path $entry)) {
    throw 'Setup replaced existing files.'
}
Rename-Item "$root\README.md" 'notes.md'
Invoke-Setup $Installer -Destination $root
Test-Installation

if (Get-ItemProperty $run -Name honeyamp -ErrorAction SilentlyContinue) { throw 'Setup enabled login after uninstall.' }

# Simulate a user adding a desktop shortcut and turning login back on.
Copy-Item $link $desktop
$login = '"' + $exe + '" --background'
Set-ItemProperty $run -Name honeyamp -Value $login
Invoke-Setup $Installer
Test-Installation -DesktopShortcut
if ((Get-ItemPropertyValue $run honeyamp) -ne $login) { throw 'Upgrade changed the custom login item.' }
Invoke-Setup "$root\Uninstall.exe"
if ((Test-Path $entry) -or (Test-Path $link) -or (Test-Path $desktop) -or
    (Get-ItemProperty $run -Name honeyamp -ErrorAction SilentlyContinue)) {
    throw 'Uninstall left a shortcut or registration behind.'
}
if ((Get-Content "$root\notes.md") -ne 'unrelated' -or (Get-Content $profileMarker) -ne 'keep') {
    throw 'Moving the app removed unrelated files or settings.'
}
