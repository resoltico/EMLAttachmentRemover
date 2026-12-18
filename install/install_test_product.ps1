# SPDX-License-Identifier: AGPL-3.0-only
# Product expectations and smoke inputs for the shared Windows installer harness.
@{
    Command = 'emlattachmentremover'
    Environment = 'EMLATTACHMENTREMOVER'
    Checksums = 'SHA256SUMS'
    BlockingArguments = '--request -'
    Smoke = {
        param([string]$Executable, [string]$Workspace)
        $source = Join-Path $Workspace 'source.eml'
        [IO.File]::WriteAllBytes($source, [Text.Encoding]::ASCII.GetBytes("Subject: Installer smoke`r`n`r`nBody retained`r`n"))
        & $Executable -- $source | Out-Null
        $copy = Join-Path $Workspace 'source.no-attachments.eml'
        Check 'installed CLI creates the exact body copy' ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $copy) -and [Convert]::ToBase64String([IO.File]::ReadAllBytes($copy)) -ceq [Convert]::ToBase64String([IO.File]::ReadAllBytes($source)))
    }
}
