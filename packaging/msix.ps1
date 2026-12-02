#Requires -Version 7
<#
.SYNOPSIS
  Build dist\Kiln-<version>-x64.msix, the package for the Microsoft Store,
  from the files package.ps1 -Stage put in dist\stage.

.DESCRIPTION
  The Store signs an MSIX itself, so this one is not signed, here or in
  release.yml. It is not a package people can install from GitHub either:
  its identity is the Store's, so Windows refuses it without the Store's
  signature. It goes to Partner Center as it is.

  The identity comes from the parameters (release.yml passes the repository
  variables KILN_MSIX_NAME, KILN_MSIX_PUBLISHER and
  KILN_MSIX_PUBLISHER_DISPLAY_NAME, all three from Partner Center's
  Product identity page). With none given, the package gets a local test
  identity whose Publisher carries the OID Windows asks of an unsigned
  package, so it can be tried with
    Add-AppxPackage -AllowUnsigned dist\Kiln-<version>-x64.msix
  (an elevated prompt; Windows 11). That is for testing only: the OID is
  never in a package for the Store. Source:
  https://learn.microsoft.com/windows/msix/package/unsigned-package

  kiln_shell.dll is Windows 11's right-click Convert to menu (the kiln-shell
  crate). Only this package registers it, so it is built here, with
  cargo --release --locked, and added beside kiln-app.exe: package.ps1 never
  stages it, and so it is in neither the MSI nor the portable ZIP, and the
  signing rounds and signature checks of the staged files never see it. It goes
  unsigned, as everything else in the package does: the Store signs the
  package. -ShellDll uses a DLL already built instead.

  The manifest is packaging\msix\AppxManifest.xml. The logos are made here
  from crates\kiln-app\assets\kiln-256.png. makeappx (Windows SDK) checks
  the manifest against its schema as it packs.
#>
[CmdletBinding()]
param(
    [string]$StageDir,
    [string]$IdentityName,
    [string]$Publisher,
    [string]$PublisherDisplayName,
    [string]$MakeAppx,
    [string]$ShellDll
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+)"' |
    Select-Object -First 1).Matches[0].Groups[1].Value
# An MSIX version is four numbers, and the Store keeps the last for itself
# (it must be 0): 0.1.0 is 0.1.0.0, and 0.1.0-rc.1 is 0.1.0.0 too.
$msixVersion = (($version -replace '-.*$', '') + '.0')

$dist = Join-Path $root 'dist'
if (-not $StageDir) { $StageDir = Join-Path $dist 'stage' }
if (-not (Test-Path (Join-Path $StageDir 'kiln-app.exe'))) {
    throw "Nothing is staged in $StageDir. Run package.ps1 -Stage first."
}

$given = @($IdentityName, $Publisher, $PublisherDisplayName) | Where-Object { $_ }
if ($given.Count -ne 0 -and $given.Count -ne 3) {
    throw "Give all three of -IdentityName, -Publisher and -PublisherDisplayName, or none."
}
if ($given.Count -eq 0) {
    $IdentityName = 'Kiln.LocalTest'
    $Publisher = 'CN=Kiln Local Test, OID.2.25.311729368913984317654407730594956997722=1'
    $PublisherDisplayName = 'Kiln Local Test'
    Write-Warning "No Store identity given: the package gets the local test identity, which only Add-AppxPackage -AllowUnsigned accepts."
}

if (-not $MakeAppx) {
    $found = Get-Command makeappx.exe -ErrorAction SilentlyContinue
    if ($found) {
        $MakeAppx = $found.Source
    } else {
        # The Windows SDK, newest first: GitHub's windows runner has it.
        $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
        $MakeAppx = Get-ChildItem $kits -Directory -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match '^10\.' } |
            Sort-Object { [version]$_.Name } -Descending |
            ForEach-Object { Join-Path $_.FullName 'x64\makeappx.exe' } |
            Where-Object { Test-Path $_ } |
            Select-Object -First 1
    }
}
if (-not $MakeAppx -or -not (Test-Path $MakeAppx)) {
    throw "makeappx.exe wasn't found. Install the Windows SDK, or pass -MakeAppx."
}

# The menu's DLL: built here unless one is given.
if (-not $ShellDll) {
    cargo build --release --locked -p kiln-shell
    if ($LASTEXITCODE -ne 0) { throw "cargo build of kiln_shell.dll failed." }
    $target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
    if ($LASTEXITCODE -ne 0 -or -not $target) { throw "cargo metadata failed." }
    $ShellDll = Join-Path $target 'release\kiln_shell.dll'
}
if (-not (Test-Path $ShellDll)) { throw "The menu's DLL isn't at $ShellDll." }

# The folder the package is made from: dist\msix, in the project, made new.
$layout = Join-Path $dist 'msix'
if (Test-Path $layout) { Remove-Item -Recurse -Force (Resolve-Path $layout).Path }
New-Item -ItemType Directory -Force $layout | Out-Null

# The programs and everything beside them, as in the MSI. Its icon and
# licence page are not needed.
Get-ChildItem $StageDir -Exclude kiln.ico, License.rtf | Copy-Item -Destination $layout -Recurse
Copy-Item $ShellDll (Join-Path $layout 'kiln_shell.dll')

# The logos, from the 256 px icon. The wide tile has the icon in its middle.
Add-Type -AssemblyName System.Drawing
$assets = Join-Path $layout 'Assets'
New-Item -ItemType Directory -Force $assets | Out-Null
$icon = [System.Drawing.Image]::FromFile((Join-Path $root 'crates\kiln-app\assets\kiln-256.png'))
function New-Logo([string]$name, [int]$width, [int]$height, [int]$mark) {
    $bmp = [System.Drawing.Bitmap]::new($width, $height, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.DrawImage($icon, [int](($width - $mark) / 2), [int](($height - $mark) / 2), $mark, $mark)
    $g.Dispose()
    $bmp.Save((Join-Path $assets $name), [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}
New-Logo 'Square44x44Logo.png' 44 44 44
New-Logo 'Square150x150Logo.png' 150 150 150
New-Logo 'StoreLogo.png' 50 50 50
New-Logo 'Wide310x150Logo.png' 310 150 150
$icon.Dispose()

$manifest = Get-Content (Join-Path $PSScriptRoot 'msix\AppxManifest.xml') -Raw
$values = @{
    IDENTITY_NAME          = $IdentityName
    PUBLISHER              = $Publisher
    VERSION                = $msixVersion
    PUBLISHER_DISPLAY_NAME = $PublisherDisplayName
}
foreach ($key in $values.Keys) {
    $manifest = $manifest.Replace("{{$key}}", [Security.SecurityElement]::Escape($values[$key]))
}
if ($manifest -match '\{\{[A-Z_]+\}\}') { throw "The manifest still has a value to fill in: $($Matches[0])." }
[IO.File]::WriteAllText((Join-Path $layout 'AppxManifest.xml'), $manifest, [Text.UTF8Encoding]::new($false))

$msix = Join-Path $dist "Kiln-$version-x64.msix"
if (Test-Path $msix) { Remove-Item -Force $msix }
& $MakeAppx pack /d $layout /p $msix /o
if ($LASTEXITCODE -ne 0) { throw "makeappx pack failed." }
Remove-Item -Recurse -Force (Resolve-Path $layout).Path
Write-Host "Wrote $msix"
