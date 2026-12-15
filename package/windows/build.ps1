param(
    [ValidateSet("x64", "arm64")]
    [string]$Arch = "",
    [ValidateSet("release", "debug")]
    [string]$Profile = "release",
    [string]$Target = "",
    [string]$RendererBuildDir = "",
    [string]$DxcRoot = $env:DXC_ROOT,
    [switch]$SkipBuild,
    [switch]$Zip
)

$ErrorActionPreference = "Stop"

$RootDir = (Resolve-Path (Join-Path $PSScriptRoot "..\..")).Path
if ([string]::IsNullOrWhiteSpace($Arch)) {
    if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") {
        $Arch = "arm64"
    } else {
        $Arch = "x64"
    }
}
if ([string]::IsNullOrWhiteSpace($Target)) {
    $Target = if ($Arch -eq "arm64") { "aarch64-pc-windows-msvc" } else { "x86_64-pc-windows-msvc" }
}
if ([string]::IsNullOrWhiteSpace($RendererBuildDir)) {
    $RendererBuildDir = Join-Path $RootDir "target\windows-renderer-build-$Arch"
}

$CargoToml = Get-Content (Join-Path $RootDir "Cargo.toml") -Raw
$VersionMatch = [regex]::Match($CargoToml, '(?m)^version\s*=\s*"([^"]+)"')
$Version = if ($VersionMatch.Success) { $VersionMatch.Groups[1].Value } else { "0.0.0" }

$RendererDllCandidates = @(
    (Join-Path $RendererBuildDir "src\wallpaper-engine-renderer.dll"),
    (Join-Path $RendererBuildDir "src\Release\wallpaper-engine-renderer.dll"),
    (Join-Path $RendererBuildDir "Release\wallpaper-engine-renderer.dll")
)

if (-not $SkipBuild) {
    Write-Host "==> Building wallpaper-engine-renderer ($Arch)..."
    if (-not (Test-Path $RendererBuildDir)) {
        throw "Renderer build directory not found: $RendererBuildDir. Configure CMake first."
    }
    cmake --build $RendererBuildDir --target wallpaper-engine-renderer --config Release --parallel
    if ($LASTEXITCODE -ne 0) { throw "CMake renderer build failed" }

    Write-Host "==> Building we-layerd, we-gui, and we-workshop-helper ($Target / $Profile)..."
    $CargoArgs = @("build", "--manifest-path", (Join-Path $RootDir "Cargo.toml"), "--locked", "--target", $Target)
    if ($Profile -eq "release") {
        $CargoArgs += "--release"
    }
    $CargoArgs += @("-p", "we-layerd", "-p", "we-gui", "-p", "we-workshop")
    & cargo @CargoArgs
    if ($LASTEXITCODE -ne 0) { throw "Cargo build failed" }
}

$BinDir = Join-Path $RootDir "target\$Target\$Profile"
if (-not (Test-Path (Join-Path $BinDir "we-layerd.exe"))) {
    $FallbackBinDir = Join-Path $RootDir "target\$Profile"
    if (Test-Path (Join-Path $FallbackBinDir "we-layerd.exe")) {
        $BinDir = $FallbackBinDir
    }
}

$RendererDll = $RendererDllCandidates | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $RendererDll) {
    throw "wallpaper-engine-renderer.dll not found under $RendererBuildDir"
}

$RequiredBins = @("we-layerd.exe", "we-gui.exe")
foreach ($bin in $RequiredBins) {
    $full = Join-Path $BinDir $bin
    if (-not (Test-Path $full)) {
        throw "Required build artifact missing: $full"
    }
}

$OutRoot = Join-Path $RootDir "package\windows\out"
$BundleName = "we-layerd-$Version-windows-$Arch"
$StageDir = Join-Path $OutRoot $BundleName

Write-Host "==> Staging $StageDir..."
if (Test-Path $StageDir) {
    Remove-Item -Recurse -Force $StageDir
}
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

Copy-Item (Join-Path $BinDir "we-layerd.exe") $StageDir
Copy-Item (Join-Path $BinDir "we-gui.exe") $StageDir
$WorkshopHelper = Join-Path $BinDir "we-workshop-helper.exe"
if (Test-Path $WorkshopHelper) {
    Copy-Item $WorkshopHelper $StageDir
}
Copy-Item $RendererDll $StageDir

if (-not [string]::IsNullOrWhiteSpace($DxcRoot)) {
    foreach ($dll in @("dxcompiler.dll", "dxil.dll")) {
        $src = Join-Path $DxcRoot "bin\$Arch\$dll"
        if (Test-Path $src) {
            Copy-Item $src $StageDir
        }
    }
}

$LicensePath = Join-Path $RootDir "LICENSE"
if (Test-Path $LicensePath) {
    Copy-Item $LicensePath $StageDir
}

if ($Zip) {
    $ZipPath = Join-Path $OutRoot "$BundleName.zip"
    if (Test-Path $ZipPath) {
        Remove-Item -Force $ZipPath
    }
    Write-Host "==> Creating $ZipPath..."
    Compress-Archive -Path (Join-Path $StageDir "*") -DestinationPath $ZipPath -CompressionLevel Optimal
    Write-Host "==> Done: $ZipPath"
} else {
    Write-Host "==> Staged directory ready: $StageDir"
}
