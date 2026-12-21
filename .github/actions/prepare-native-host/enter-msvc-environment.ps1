# Gives the later steps of the job the variables that the x64 developer command prompt of Visual Studio sets.
$ErrorActionPreference = 'Stop'

$locator = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$component = 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64'
$installation = & $locator -latest -products * -requires $component -property installationPath

if (-not $installation) {
    throw 'Visual Studio has no x64 C++ tools'
}

$variables = cmd /d /c "`"$installation\VC\Auxiliary\Build\vcvars64.bat`" >nul && set"

if ($LASTEXITCODE -ne 0) {
    throw "vcvars64.bat failed with exit code $LASTEXITCODE"
}

foreach ($variable in $variables) {
    $name, $value = $variable -split '=', 2

    if ($name -and [Environment]::GetEnvironmentVariable($name) -cne $value) {
        "$name=$value" | Out-File -FilePath $env:GITHUB_ENV -Encoding utf8 -Append
    }
}
