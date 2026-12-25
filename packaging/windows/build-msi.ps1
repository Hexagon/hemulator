# Builds the Windows installer from a folder with hemu.exe, SDL2.dll, LICENSE,
# THIRD-PARTY-LICENSES.txt and README.md.
#
# Needs WiX 5 (from version 6 on, WiX has a maintenance fee):
#   dotnet tool install --global wix --version 5.0.2
#   wix extension add --global WixToolset.UI.wixext/5.0.2
param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][ValidateSet('x86_64', 'i686')][string]$Arch,
    [Parameter(Mandatory)][string]$FilesDir,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'

$repo = (Resolve-Path "$PSScriptRoot/../..").Path
$msiVersion = & "$PSScriptRoot/msi-version.ps1" $Version
$staging = Join-Path ([IO.Path]::GetTempPath()) "hemu-msi-$([Guid]::NewGuid())"
New-Item -ItemType Directory $staging | Out-Null
try {
    foreach ($name in 'hemu.exe', 'SDL2.dll', 'LICENSE', 'THIRD-PARTY-LICENSES.txt', 'README.md') {
        Copy-Item (Join-Path $FilesDir $name) $staging
    }
    Copy-Item "$PSScriptRoot/installed.txt" $staging

    # The license dialog shows only RTF.
    $license = (Get-Content "$repo/LICENSE" -Raw) -replace '\r', '' -replace '([\\{}])', '\$1'
    $license = $license -replace '\n\n', "\par\par`n" -replace '(?<!\\par)\n', ' '
    $rtf = Join-Path $staging 'license.rtf'
    Set-Content $rtf "{\rtf1\ansi\deff0{\fonttbl{\f0 Segoe UI;}}\fs18 $license}" -Encoding ascii

    wix build "$PSScriptRoot/hemulator.wxs" `
        -arch ($Arch -eq 'x86_64' ? 'x64' : 'x86') `
        -ext WixToolset.UI.wixext `
        -d "AppVersion=$Version" -d "MsiVersion=$msiVersion" `
        -d "RepoDir=$repo" -d "FilesDir=$staging" -d "LicenseRtf=$rtf" `
        -pdbtype none -o $Output
    if ($LASTEXITCODE -ne 0) { throw 'wix build failed.' }
}
finally {
    Remove-Item $staging -Recurse -Force
}
