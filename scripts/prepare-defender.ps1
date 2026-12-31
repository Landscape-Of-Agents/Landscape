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
Set-MpPreference -DisableArchiveScanning $false
foreach ($excluded in (Get-MpPreference).ExclusionPath) {
    if ($excluded -in @('C:\', 'D:\')) { Remove-MpPreference -ExclusionPath $excluded }
}
try {
    Update-MpSignature -UpdateSource MMPC
} catch {
    Update-MpSignature
}
$status = Get-MpComputerStatus
if (!$status.AntivirusEnabled -or $status.DefenderSignaturesOutOfDate) {
    throw 'Microsoft Defender must be active and up to date before packaging.'
}
Write-Host "Defender signatures $($status.AntivirusSignatureVersion)"

