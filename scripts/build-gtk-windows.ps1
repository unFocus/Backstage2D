# Builds GTK 4 for the Windows editor from source with gvsbuild, with Vulkan,
# which gvsbuild leaves out (about an hour). Needs gvsbuild,
# Visual Studio's C++ tools, Git, and MSYS2 (see docs/dev-setup.md).
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/build-gtk-windows.ps1 [-Gvsbuild C:\gtk-build\.venv\Scripts\gvsbuild.exe] [-VsVer vs2026] [-BuildDir C:\gtk-build] [-Only gtk4]
#
# -Only builds just the named projects, into a GTK that's already there: with
# `gtk4`, it adds Vulkan to one built without in a few minutes.

[CmdletBinding()]
param(
    [string]$Gvsbuild = "gvsbuild",
    [string]$VsVer = "",
    [string]$BuildDir = "C:\gtk-build",
    [string]$Msys = "C:\msys64",
    [string[]]$Only = @()
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$VulkanVersion = "vulkan-sdk-1.4.370.0"
$Prefix = Join-Path $BuildDir "gtk\x64\release"
$Work = Join-Path $BuildDir "vulkan"
$Glslc = Join-Path $Prefix "bin\glslc.bat"

function Invoke-Checked([string]$Program, [string[]]$Arguments) {
    & $Program @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Program failed with exit code $LASTEXITCODE" }
}

$packages = "patch make coreutils diffutils bison flex mingw-w64-ucrt-x86_64-shaderc"
Invoke-Checked (Join-Path $Msys "usr\bin\bash.exe") @("-lc", "pacman -Sy --noconfirm --needed $packages")

# Vulkan's headers, and its loader (vulkan-1.dll). Graphics drivers install a
# loader, but GTK needs one to start at all, also where there's no driver.
$cmake = Get-Command cmake -ErrorAction SilentlyContinue | Select-Object -First 1 -ExpandProperty Source
if (-not $cmake) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    $cmake = & $vswhere -products * -latest -find "Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin\cmake.exe" | Select-Object -First 1
}
if (-not $cmake) { throw "cmake not found: add it to Visual Studio's C++ tools" }
New-Item -ItemType Directory -Force $Work, (Join-Path $Prefix "bin") | Out-Null
foreach ($name in "Vulkan-Headers", "Vulkan-Loader") {
    $source = Join-Path $Work $name
    if (-not (Test-Path $source)) {
        Invoke-Checked "git" @("-c", "advice.detachedHead=false", "clone", "-q", "--depth", "1", "-b", $VulkanVersion, "https://github.com/KhronosGroup/$name", $source)
    }
    $build = Join-Path $source "build"
    Invoke-Checked $cmake @("-S", $source, "-B", $build, "-A", "x64", "-DCMAKE_INSTALL_PREFIX=$Prefix", "-DCMAKE_PREFIX_PATH=$Prefix", "-DBUILD_TESTS=OFF")
    Invoke-Checked $cmake @("--build", $build, "--config", "Release", "--target", "install")
}

# gvsbuild keeps the environment but for the paths, so Meson finds Vulkan by
# this variable, and the shader compiler beside GTK's own tools.
$env:VULKAN_SDK = $Prefix
Set-Content -Path $Glslc -Encoding ascii -Value "@`"$Msys\ucrt64\bin\glslc.exe`" %*"
try {
    # From clean: gvsbuild gives Meson its options only in a new build folder,
    # so one kept from a GTK without Vulkan would build that again.
    $arguments = @("build", "--build-dir", $BuildDir, "--msys-dir", $Msys, "--configuration", "release", "--clean-built", "--extra-opts", "gtk4:-Dvulkan=enabled")
    if ($VsVer) { $arguments += @("--vs-ver", $VsVer) }
    if ($Only) { $arguments += @("--no-deps", "ninja", "meson") + $Only } else { $arguments += @("gtk4", "adwaita-icon-theme", "pkgconf") }
    Invoke-Checked $Gvsbuild $arguments
}
finally {
    Remove-Item $Glslc -ErrorAction SilentlyContinue
}
if (-not (Test-Path (Join-Path $Prefix "lib\pkgconfig\gtk4.pc"))) { throw "gvsbuild left no gtk4.pc" }
