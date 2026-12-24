# Build the Windows application and its taskbar recovery helper.
[CmdletBinding()]
param(
    [switch]$Release,
    [switch]$Offline
)
$ErrorActionPreference = 'Stop'
$manifest = Join-Path $PSScriptRoot 'minimalistic_gpui\Cargo.toml'
$common = @('--manifest-path', $manifest, '--locked')
if ($Offline) { $common += '--offline' }
$info = cargo metadata @common --format-version 1 --no-deps | ConvertFrom-Json
if ($LASTEXITCODE -ne 0) { throw 'Could not locate the Cargo target directory.' }

$profile = 'debug'
if ($Release) {
    $profile = 'release'
    $common += '--release'
}
cargo build @common --bins
if ($LASTEXITCODE -ne 0) { throw 'Cargo build failed.' }

$output = Join-Path $info.target_directory $profile
$application = Join-Path $output 'Minimalistic Desktop.exe'
$helper = Join-Path $output 'minimalistic_taskbar_restore.exe'
if (!(Test-Path -LiteralPath $helper -PathType Leaf)) { throw 'Missing taskbar recovery helper.' }
Copy-Item -LiteralPath (Join-Path $output 'minimalistic_gpui.exe') -Destination $application -Force
Write-Output "Built $application"
Write-Output "Keep $helper beside the application."
