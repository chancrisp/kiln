#Requires -Version 7
# Compile the WiX 5 out-of-process BA without installing a runtime on the user's PC.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$Version,
    [Parameter(Mandatory)][string]$Destination,
    [string]$ApiArchive,
    [switch]$TestUI
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path "$PSScriptRoot\..\..").Path
$destination = [IO.Path]::GetFullPath($Destination)
$build = Join-Path ([IO.Path]::GetTempPath()) ("kiln-ba-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $build | Out-Null
if (!$ApiArchive) {
    $ApiArchive = Join-Path $build 'api.zip'
    $id = 'wixtoolset.bootstrapperapplicationapi'
    Invoke-WebRequest -Uri "https://api.nuget.org/v3-flatcontainer/$id/5.0.2/$id.5.0.2.nupkg" -OutFile $ApiArchive
}
if ((Get-FileHash -LiteralPath $ApiArchive -Algorithm SHA256).Hash -ne '6E0D3C68A68DCEDDE4A3A68DE896F124A7B19C4A823FAC49856E2EE77CB16256') {
    throw 'Unexpected WiX bootstrapper API package. Check the source and version.'
}
[IO.Compression.ZipFile]::ExtractToDirectory((Resolve-Path -LiteralPath $ApiArchive).Path, "$build\api")
$api = "$build\api\lib\net462\WixToolset.BootstrapperApplicationApi.dll"
$framework = "$env:WINDIR\Microsoft.NET\Framework64\v4.0.30319"
$compiler = "$framework\csc.exe"
$icon = "$root\crates\kiln-app\assets\kiln.ico"
$meta = "$build\Version.cs"
@"
using System.Reflection;
[assembly: AssemblyVersion("$Version.0")]
[assembly: AssemblyFileVersion("$Version.0")]
[assembly: AssemblyInformationalVersion("$Version")]
[assembly: AssemblyProduct("Kiln")]
[assembly: AssemblyTitle("Kiln Setup")]
[assembly: AssemblyCompany("Chandler Crisp")]
"@ | Set-Content $meta -Encoding utf8NoBOM
$flags = @('/nologo','/utf8output','/codepage:65001','/optimize+','/warnaserror+','/platform:x64',
    "/reference:$api", "/reference:$framework\WPF\WindowsBase.dll",
    "/reference:$framework\WPF\PresentationFramework.dll", "/reference:$framework\WPF\PresentationCore.dll",
    "/reference:$framework\System.Xaml.dll", "/win32icon:$icon",
    "/resource:$root\LICENSE,License", "/resource:$PSScriptRoot\Window.xaml,Window",
    "/resource:$PSScriptRoot\NOTICE.txt,Notice", $meta,
    "$PSScriptRoot\Setup.cs", "$PSScriptRoot\Window.cs", "$PSScriptRoot\Theme.cs")
if ($TestUI) {
    $flags = @('/target:exe','/main:Kiln.Setup.Checks',"/out:$build\Checks.exe") + $flags + "$PSScriptRoot\Checks.cs"
} else {
    $flags = @('/target:winexe',"/out:$build\KilnSetup.exe") + $flags
}
& $compiler @flags
if ($LASTEXITCODE) { throw 'Kiln setup compilation failed.' }
if ($TestUI) {
    Copy-Item -LiteralPath $api -Destination $build
    & "$build\Checks.exe" $Destination
    if ($LASTEXITCODE) { throw 'Setup checks failed.' }
} else {
    [IO.Directory]::CreateDirectory($Destination) | Out-Null
    Copy-Item -LiteralPath "$build\KilnSetup.exe",$api,"$build\api\runtimes\win-x64\native\mbanative.dll" -Destination $Destination
}
