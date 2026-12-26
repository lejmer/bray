# Gives the later steps of the job the variables that the developer command prompt of Visual Studio sets for this host.
$ErrorActionPreference = 'Stop'

$locator = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"

$component, $script = if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64') {
    'Microsoft.VisualStudio.Component.VC.Tools.ARM64', 'vcvarsarm64.bat'
} else {
    'Microsoft.VisualStudio.Component.VC.Tools.x86.x64', 'vcvars64.bat'
}

$installation = & $locator -latest -products * -requires $component -property installationPath

if (-not $installation) {
    throw 'Visual Studio has no C++ tools for this host'
}

$variables = cmd /d /c "`"$installation\VC\Auxiliary\Build\$script`" >nul && set"

if ($LASTEXITCODE -ne 0) {
    throw "$script failed with exit code $LASTEXITCODE"
}

foreach ($variable in $variables) {
    $name, $value = $variable -split '=', 2

    if ($name -and [Environment]::GetEnvironmentVariable($name) -cne $value) {
        "$name=$value" | Out-File -FilePath $env:GITHUB_ENV -Encoding utf8 -Append
    }
}
