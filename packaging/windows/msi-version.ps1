# Prints the MSI version for a release version.
#
# Windows Installer compares only three numbers, and the last one is at most 65535.
# The pre-release number therefore goes into the last two digits, and the finished
# release comes after its pre-releases:
#
#   0.0.40-5 -> 0.0.4005
#   0.0.40   -> 0.0.4099
#   0.0.41-1 -> 0.0.4101
param([Parameter(Mandatory)][string]$Version)
$ErrorActionPreference = 'Stop'

if ($Version -notmatch '^(\d{1,3})\.(\d{1,3})\.(\d{1,3})(?:-(\d{1,2}))?$') {
    throw "'$Version' cannot be made into an MSI version. Expected e.g. 0.0.40 or 0.0.40-1."
}
$major, $minor, $patch = [int]$Matches[1], [int]$Matches[2], [int]$Matches[3]
$pre = if ($Matches[4]) { [int]$Matches[4] } else { 99 }
if ($Matches[4] -and $pre -eq 99) { throw "Pre-release numbers go up to 98: '$Version'." }
if ($major -gt 255 -or $minor -gt 255 -or $patch -gt 654) { throw "'$Version' is too high for an MSI version." }

"$major.$minor.$($patch * 100 + $pre)"
