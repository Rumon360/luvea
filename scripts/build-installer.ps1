# Builds Zipline's installer into target\installer.
# Example: .\scripts\build-installer.ps1 -Arch x86
param([Parameter(Mandatory)] [ValidateSet('x64', 'x86')] [string] $Arch)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)

function Invoke-Checked([string] $Exe, [string[]] $With) {
    & $Exe @With
    if ($LASTEXITCODE) { throw "$Exe stopped with code $LASTEXITCODE." }
}

# Inno Setup, unpacked under target rather than installed.
$version = '7.1.1'
$hash = '116CC1548C861F2F9BB9AEF9B3017ED834E49804B6435853A8B6BA2E8F76BA67'
$inno = "target\inno-$version"
if (-not (Test-Path "$inno\tools\ISCC.exe")) {
    New-Item -ItemType Directory -Force target | Out-Null
    $zip = "$inno.zip"
    Invoke-WebRequest -UseBasicParsing -OutFile $zip `
        "https://api.nuget.org/v3-flatcontainer/tools.innosetup/$version/tools.innosetup.$version.nupkg"
    if ((Get-FileHash $zip).Hash -ne $hash) { throw 'Inno Setup is not the expected file.' }
    Expand-Archive $zip $inno -Force
}

$target = @{ x64 = 'x86_64-pc-windows-msvc'; x86 = 'i686-pc-windows-msvc' }[$Arch]
$package = (cargo metadata --format-version 1 --no-deps --locked | ConvertFrom-Json).packages |
    Where-Object name -eq 'zipline'
Invoke-Checked cargo @('build', '--release', '--locked', '-p', 'zipline', '--target', $target)
Invoke-Checked python @('scripts/third-party-licenses.py')
Invoke-Checked "$inno\tools\ISCC.exe" @(
    '/Qp', "/DAppVersion=$($package.version)", "/DArch=$Arch",
    "/DExe=..\target\$target\release\zipline.exe", 'installer\zipline.iss'
)
