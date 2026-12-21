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
        $keep = "Subject: Installer smoke`r`nContent-Type: multipart/mixed; boundary=B`r`n`r`n--B`r`n`r`nBody retained`r`n"
        $close = "--B--`r`n"
        $inputText = $keep + "--B`r`nContent-Disposition: attachment`r`n`r`nAttached file`r`n" + $close
        [IO.File]::WriteAllBytes($source, [Text.Encoding]::ASCII.GetBytes($inputText))
        & $Executable -- $source | Out-Null
        $copy = Join-Path $Workspace 'source.attachments-removed.eml'
        Check 'installed CLI preserves the original and creates the exact attachment-removal copy' ($LASTEXITCODE -eq 0 -and (Test-Path -LiteralPath $copy) -and [IO.File]::ReadAllText($copy) -ceq ($keep + $close) -and [IO.File]::ReadAllText($source) -ceq $inputText)
    }
}
