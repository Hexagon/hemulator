# Installs, upgrades and uninstalls the MSI on this computer and checks the result.
# Meant for CI: it removes %APPDATA%\Hemulator afterwards.
param([Parameter(Mandatory)][string]$FilesDir)
$ErrorActionPreference = 'Stop'

function Assert($condition, $message) {
    if (-not $condition) { throw "FAILED: $message" }
    Write-Host "ok: $message"
}

# Exit code of msiexec. The log is printed if it is not the expected one.
function Msiexec($action, $msi, $expected) {
    $log = Join-Path $work 'msi.log'
    $p = Start-Process msiexec -ArgumentList $action, "`"$msi`"", '/qn', '/l*v', "`"$log`"" -Wait -PassThru
    if ($p.ExitCode -ne $expected) { Get-Content $log -Tail 80 | Write-Host }
    Assert ($p.ExitCode -eq $expected) "msiexec $action $(Split-Path $msi -Leaf) gives $expected"
}

# The names of the installed versions, as Windows Installer knows them, and whether
# they are installed for one user (0) or for all (1)
function Installed {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $upgradeCode = ([xml](Get-Content "$PSScriptRoot/hemulator.wxs")).Wix.Package.UpgradeCode
    foreach ($product in $installer.RelatedProducts("{$upgradeCode}")) {
        "$($installer.ProductInfo($product, 'ProductName')) ($($installer.ProductInfo($product, 'AssignmentType')))"
    }
}

# The names in the list of installed apps. An installation for one user is in HKLM when
# the installer ran as administrator, as it does in CI.
function Listed {
    foreach ($root in 'HKCU:\Software', 'HKLM:\Software', 'HKLM:\Software\WOW6432Node') {
        foreach ($key in Get-ChildItem "$root\Microsoft\Windows\CurrentVersion\Uninstall" -ErrorAction SilentlyContinue) {
            $name = $key.GetValue('DisplayName')
            if ($name -like 'Hemulator*') { $name }
        }
    }
}

# Versions sort in the order of the releases
$order = '0.0.40-1', '0.0.40-5', '0.0.40-10', '0.0.40', '0.0.41-1', '0.0.41', '0.1.0-1', '1.0.0'
$versions = $order | ForEach-Object { [version](& "$PSScriptRoot/msi-version.ps1" $_) }
for ($i = 1; $i -lt $versions.Count; $i++) {
    Assert ($versions[$i - 1] -lt $versions[$i]) "$($order[$i - 1]) ($($versions[$i - 1])) < $($order[$i]) ($($versions[$i]))"
}

$work = Join-Path ([IO.Path]::GetTempPath()) "hemu-msi-test-$PID"
New-Item -ItemType Directory $work | Out-Null
$program = "$env:LOCALAPPDATA\Programs\Hemulator"
$data = "$env:APPDATA\Hemulator"
$shortcut = "$env:APPDATA\Microsoft\Windows\Start Menu\Programs\Hemulator.lnk"
Assert (-not (Test-Path $data)) 'no data from before'

# The builds differ in README.md, so that it shows which one is installed.
$msi = @{}
foreach ($version in '0.0.40-9', '0.0.40-10', '0.0.40') {
    $files = Join-Path $work $version
    Copy-Item $FilesDir $files -Recurse
    Set-Content "$files\README.md" $version
    $msi[$version] = "$work\hemu-$version.msi"
    & "$PSScriptRoot/build-msi.ps1" -Version $version -Arch x86_64 -FilesDir $files -Output $msi[$version]
}

Msiexec '/i' $msi['0.0.40-9'] 0
foreach ($name in 'hemu.exe', 'SDL2.dll', 'LICENSE', 'THIRD-PARTY-LICENSES.txt', 'README.md', 'installed.txt') {
    Assert (Test-Path "$program\$name") "$name is installed"
}
Assert (Test-Path $shortcut) 'the Start menu has a shortcut'
# `&` does not wait for a program with a window
$p = Start-Process "$program\hemu.exe" '--version' -Wait -PassThru
Assert ($p.ExitCode -eq 0) 'the installed program starts'

# config.json is written before the window opens, which may fail without a GPU.
$p = Start-Process "$program\hemu.exe" -PassThru
for ($i = 0; $i -lt 60 -and -not (Test-Path "$data\config.json"); $i++) { Start-Sleep -Milliseconds 500 }
if (-not $p.HasExited) { $p.Kill(); $p.WaitForExit() }
Assert (Test-Path "$data\config.json") 'the settings are in %APPDATA%\Hemulator'
Assert (-not (Test-Path "$program\config.json")) 'the settings are not in the program folder'
New-Item -ItemType Directory "$data\saves\game" -Force | Out-Null
Set-Content "$data\saves\game\state1.json" 'save'

foreach ($version in '0.0.40-10', '0.0.40') {
    Msiexec '/i' $msi[$version] 0
    Assert ((Get-Content "$program\README.md") -eq $version) "$version replaced the older files"
    foreach ($name in 'hemu.exe', 'SDL2.dll', 'installed.txt') {
        Assert (Test-Path "$program\$name") "$name is still there"
    }
    $installed, $listed = @(Installed), @(Listed)
    Write-Host "installed: $($installed -join ', '); listed: $($listed -join ', ')"
    Assert (($installed -join ', ') -eq "Hemulator $version (0)") "only $version is installed, for one user"
    Assert (($listed -join ', ') -eq "Hemulator $version") "only $version is in the list of apps"
}

Msiexec '/i' $msi['0.0.40-9'] 1603
Assert ((Get-Content "$program\README.md") -eq '0.0.40') 'an older version does not replace a newer one'

Msiexec '/x' $msi['0.0.40'] 0
Assert (-not (Test-Path $program)) 'the program folder is gone'
Assert (-not (Test-Path $shortcut)) 'the shortcut is gone'
Assert (@(Installed).Count -eq 0 -and @(Listed).Count -eq 0) 'nothing is listed as installed'
Assert ((Get-Content "$data\saves\game\state1.json") -eq 'save') 'the saved games are still there'

Remove-Item $data, $work -Recurse -Force
