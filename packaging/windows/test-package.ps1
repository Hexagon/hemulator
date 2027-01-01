# Starts Hemulator from a zip and from an MSI, as a user gets them, and checks that it
# comes as far as its settings. Meant for CI: it removes %APPDATA%\Hemulator afterwards.
param(
    [Parameter(Mandatory)][string]$Zip,
    [Parameter(Mandatory)][string]$Msi,
    # What `hemu --version` must contain. Not checked if it is left out.
    [string]$Version
)
$ErrorActionPreference = 'Stop'

function Assert($condition, $message) {
    if (-not $condition) { throw "FAILED: $message" }
    Write-Host "ok: $message"
}

function Start-Hemulator($name, $program, $data) {
    # `&` does not wait for a program with a window
    $out = Join-Path $work 'version.txt'
    $p = Start-Process "$program\hemu.exe" '--version' -Wait -PassThru -RedirectStandardOutput $out
    $text = (Get-Content $out) -join ', '
    Assert ($p.ExitCode -eq 0) "$name starts: $text"
    if ($Version) { Assert ($text.Contains($Version)) "$name has version $Version" }

    # config.json is written before the window opens, which may fail without a GPU.
    $p = Start-Process "$program\hemu.exe" -PassThru
    for ($i = 0; $i -lt 60 -and -not (Test-Path "$data\config.json"); $i++) { Start-Sleep -Milliseconds 500 }
    Start-Sleep -Seconds 5
    $p.Refresh()
    if ($p.HasExited) {
        Write-Host "$name ended with $($p.ExitCode), probably because there is no GPU"
    } else {
        Write-Host "$name runs, with the window '$($p.MainWindowTitle)'"
        $p.Kill()
        $p.WaitForExit()
    }
    Assert (Test-Path "$data\config.json") "$name writes its settings in $data"
}

function Msiexec($action) {
    $p = Start-Process msiexec -ArgumentList $action, "`"$((Resolve-Path $Msi).Path)`"", '/qn' -Wait -PassThru
    Assert ($p.ExitCode -eq 0) "msiexec $action gives 0"
}

$work = Join-Path ([IO.Path]::GetTempPath()) "hemu-package-test-$PID"
$data = "$env:APPDATA\Hemulator"
Assert (-not (Test-Path $data)) 'no data from before'

Expand-Archive $Zip $work
Start-Hemulator 'the zip' $work $work

Msiexec '/i'
Start-Hemulator 'the MSI' "$env:LOCALAPPDATA\Programs\Hemulator" $data
Msiexec '/x'

Remove-Item $data, $work -Recurse -Force
