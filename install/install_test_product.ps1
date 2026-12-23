# SPDX-License-Identifier: AGPL-3.0-only
# Product expectations and smoke inputs for the shared Windows installer harness.
@{
    Command = 'emlattachmentremover'
    Environment = 'EMLATTACHMENTREMOVER'
    Checksums = 'SHA256SUMS'
    BlockingArguments = '--request -'
    Smoke = {
        param([string]$Executable, [string]$Workspace)
        $corpus = Join-Path (Split-Path -Parent $PSScriptRoot) 'tests/contract/mime'
        $fixture = Join-Path $corpus 'inputs/01-gmail-attachment.eml'
        $golden = Join-Path $corpus 'golden/01-gmail-attachment.eml'
        $source = Join-Path $Workspace 'source.eml'
        $copy = Join-Path $Workspace 'source.attachments-removed.eml'
        $inputBytes = [Convert]::ToBase64String([IO.File]::ReadAllBytes($fixture))
        $expectedBytes = [Convert]::ToBase64String([IO.File]::ReadAllBytes($golden))
        [IO.File]::Copy($fixture, $source)
        & $Executable -- $source | Out-Null
        Check 'installed CLI preserves the original and creates the exact attachment-removal copy' (
            $LASTEXITCODE -eq 0 -and [IO.File]::Exists($copy) -and
            [Convert]::ToBase64String([IO.File]::ReadAllBytes($copy)) -ceq $expectedBytes -and
            [Convert]::ToBase64String([IO.File]::ReadAllBytes($source)) -ceq $inputBytes
        )
    }
}
