#Requires -Version 7
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory)][string]$Installer,
    [Parameter(Mandatory)][string]$UI,
    [Parameter(Mandatory)][string]$Output
)
$ErrorActionPreference = 'Stop'
$icon = (Resolve-Path "$PSScriptRoot\..\..\crates\kiln-app\assets\kiln.ico").Path
$ui = (Resolve-Path -LiteralPath $UI).Path
$installer = (Resolve-Path -LiteralPath $Installer).Path
if ([Diagnostics.FileVersionInfo]::GetVersionInfo("$ui\KilnSetup.exe").ProductVersion -ne $Version) {
    throw 'Setup and the release version must match.'
}
$wi = New-Object -ComObject WindowsInstaller.Installer
$db = $wi.OpenDatabase($installer, 0)
$view = $db.OpenView("SELECT Value FROM Property WHERE Property='ProductVersion'")
$view.Execute()
if ($view.Fetch().StringData(1) -ne $Version) { throw 'MSI and setup versions differ.' }
$view.Close()
wix build "$PSScriptRoot\Bundle.wxs" -arch x64 -d "Version=$Version" -d "Installer=$installer" -d "UI=$ui" -d "Icon=$icon" -o $Output
if ($LASTEXITCODE -ne 0) { throw 'WiX bundle build failed.' }

# Inspect the actual bundle without starting it. A working standalone MSI
# and a compiled window alone do not verify that Setup carries both.
$check = Join-Path ([IO.Path]::GetTempPath()) ("kiln-bundle-" + [guid]::NewGuid().ToString('N'))
wix burn extract $Output -o "$check\payloads" -oba "$check\ui"
if ($LASTEXITCODE) { throw 'Could not read the finished Setup bundle.' }
$embedded = @(Get-ChildItem "$check\payloads" -File -Recurse)
if ($embedded.Count -ne 1 -or (Get-FileHash $embedded[0].FullName).Hash -ne (Get-FileHash $installer).Hash) {
    throw 'Setup must contain the exact standalone MSI.'
}
foreach ($file in 'KilnSetup.exe', 'WixToolset.BootstrapperApplicationApi.dll', 'mbanative.dll') {
    if ((Get-FileHash "$check\ui\$file").Hash -ne (Get-FileHash "$ui\$file").Hash) {
        throw "Setup payload mismatch: $file"
    }
}
[xml]$manifest = Get-Content -Raw "$check\ui\manifest.xml"
$chain = $manifest.BurnManifest.Chain.MsiPackage
if ($chain.Id -ne 'KilnMsi' -or $chain.Version -ne $Version -or $chain.PerMachine -ne 'yes' -or
    $chain.UpgradeCode -ne '{B09BECC6-3B59-4CBB-AA13-8B59EA7E77F6}' -or
    !($chain.MsiProperty | Where-Object { $_.Id -eq 'ARPSYSTEMCOMPONENT' -and $_.Value -eq '1' })) {
    throw 'Setup does not preserve the Kiln MSI upgrade and registration rules.'
}
Write-Host "Verified $Output against the standalone MSI and setup files."
