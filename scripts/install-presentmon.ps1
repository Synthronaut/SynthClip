$ErrorActionPreference = 'Stop'

$destinationDirectory = 'D:\SynthClip\tools'
$destination = Join-Path $destinationDirectory 'PresentMon-2.6.1-x64.exe'
$downloadUrl = 'https://github.com/GameTechDev/PresentMon/releases/download/v2.6.1/PresentMon-2.6.1-x64.exe'
$expectedSha256 = '809C339627136CB618B1C702A330045614D90BED42A9A4C74F0D817D8142845A'

New-Item -ItemType Directory -Path $destinationDirectory -Force | Out-Null
Invoke-WebRequest -Uri $downloadUrl -OutFile $destination
$actualSha256 = (Get-FileHash -LiteralPath $destination -Algorithm SHA256).Hash
if ($actualSha256 -ne $expectedSha256) {
    Remove-Item -LiteralPath $destination -Force
    throw "PresentMon checksum mismatch: expected $expectedSha256, received $actualSha256"
}

Write-Output "Installed PresentMon 2.6.1 to $destination"
