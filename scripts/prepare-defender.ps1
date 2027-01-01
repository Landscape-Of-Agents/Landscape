# The disposable Windows Actions image can start Defender in passive mode with drive exclusions.
$ErrorActionPreference = 'Stop'
$policy = 'HKLM:\SOFTWARE\Policies\Microsoft\Windows Advanced Threat Protection'
if (Test-Path $policy) {
    Set-ItemProperty -Path $policy -Name ForceDefenderPassiveMode -Type DWord -Value 0
}
$service = Get-Service WinDefend
if ($service.Status -ne 'Running') {
    Set-Service WinDefend -StartupType Automatic
    Start-Service WinDefend
}
try {
    Set-MpPreference -DisableArchiveScanning $false
} catch {
    Write-Warning "Could not change Defender archive scanning preferences: $($_.Exception.Message)"
    Write-Warning 'The release scan will still run; publication requires Defender to report active, current signatures and a successful file scan.'
}
$preferences = $null
for ($attempt = 1; $attempt -le 3; $attempt++) {
    try {
        $preferences = Get-MpPreference
        break
    } catch {
        if ($attempt -eq 3) {
            throw "Could not read Defender preferences after $attempt attempts: $($_.Exception.Message)"
        }
        Write-Warning "Defender preference provider is not ready (attempt $attempt); retrying in 10 seconds."
        Start-Sleep -Seconds 10
    }
}
foreach ($excluded in $preferences.ExclusionPath) {
    if ($excluded -in @('C:\', 'D:\')) { Remove-MpPreference -ExclusionPath $excluded }
}
# On fresh runner VMs the Defender WMI provider can take a few seconds to initialize.
for ($attempt = 1; $attempt -le 3; $attempt++) {
    try {
        Update-MpSignature -UpdateSource MMPC
        $status = Get-MpComputerStatus
        break
    } catch {
        if ($attempt -eq 3) {
            Update-MpSignature
            $status = Get-MpComputerStatus
        } else {
            Start-Sleep -Seconds 10
        }
    }
}
if (!$status.AntivirusEnabled -or $status.DefenderSignaturesOutOfDate) {
    throw 'Microsoft Defender must be active and up to date before packaging.'
}
Write-Host "Defender signatures $($status.AntivirusSignatureVersion)"

