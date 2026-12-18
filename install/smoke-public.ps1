# SPDX-License-Identifier: AGPL-3.0-only
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidatePattern('\A[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+\z')][string]$Repository,
    [Parameter(Mandatory = $true)][string]$Tag,
    [Parameter(Mandatory = $true)][ValidatePattern('\A[A-Za-z0-9_-]+\z')][string]$Command,
    [Parameter(Mandatory = $true)][ValidatePattern('\A[A-Za-z0-9_-][A-Za-z0-9_.-]*\z')][string]$Manifest,
    [Parameter(Mandatory = $true)][ValidatePattern('\A[A-Z][A-Z0-9_]*\z')][string]$Prefix
)
$ErrorActionPreference = 'Stop'
if ($Tag -cnotmatch '\Av(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\z') {
    Write-Output "Public install smoke applies to stable release tags; skipped $Tag."
    return
}

function Save-PublicAsset([string]$Uri, [string]$Destination) {
    & curl.exe --proto '=https' --proto-redir '=https' --fail --silent --show-error --location --retry 3 --connect-timeout 15 --max-time 60 --output $Destination $Uri
    if ($LASTEXITCODE -ne 0) { throw "Cannot download $Uri." }
}

$work = Join-Path ([IO.Path]::GetTempPath()) ('installer-public-smoke-' + [guid]::NewGuid().ToString('N'))
[void][IO.Directory]::CreateDirectory($work)
$saved = @{}
try {
    $release = "https://github.com/$Repository/releases/download/$Tag"
    $installer = Join-Path $work 'install.ps1'
    $checksums = Join-Path $work 'checksums'
    Save-PublicAsset "$release/install.ps1" $installer
    Save-PublicAsset "$release/$Manifest" $checksums
    $entries = @(Get-Content -LiteralPath $checksums | Where-Object { $_ -cmatch '(?:^|\s)\*?install\.ps1\z' })
    if ($entries.Count -ne 1 -or $entries[0] -cnotmatch '\A([0-9A-Fa-f]{64}) [ *]install\.ps1\z') {
        throw 'Expected exactly one valid install.ps1 checksum in the public manifest.'
    }
    $expected = $Matches[1]
    if ((Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash -ine $expected) {
        throw "Published Windows installer does not match the manifest for $Tag."
    }

    foreach ($suffix in 'VERSION', 'INSTALL_DIR', 'NO_MODIFY_PATH', 'UNINSTALL', 'DOWNLOAD_BASE') {
        $name = $Prefix + '_' + $suffix
        $saved[$name] = [Environment]::GetEnvironmentVariable($name)
        [Environment]::SetEnvironmentVariable($name, $null)
    }
    $installDir = Join-Path $work 'test tools'
    $version = $Tag.Substring(1)
    Write-Output "Testing public Windows installer for $Tag."
    & $installer -Version $version -InstallDir $installDir -NoModifyPath
    if (-not $?) { throw 'The public Windows installer failed.' }
    $exe = Join-Path $installDir ($Command + '.exe')
    $programVersion = & $exe --version
    $versionPattern = '\A' + [regex]::Escape("$Command $version") + '(?: |\z)'
    if ($LASTEXITCODE -ne 0 -or @($programVersion).Count -ne 1 -or $programVersion -cnotmatch $versionPattern) {
        throw "Unexpected installed version: $programVersion"
    }

    # An absent local release directory makes the final operation independent of a release server.
    [Environment]::SetEnvironmentVariable($Prefix + '_DOWNLOAD_BASE', (Join-Path $work 'unavailable mirror'))
    & $installer -Uninstall -InstallDir $installDir -NoModifyPath
    if (-not $?) { throw 'Offline uninstall failed.' }
    if (Test-Path -LiteralPath $installDir) {
        throw 'Offline uninstall left the install directory behind.'
    }
    Write-Output "Public Windows install and offline uninstall passed for $Tag."
} finally {
    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }
    Remove-Item -LiteralPath $work -Recurse -Force
}
