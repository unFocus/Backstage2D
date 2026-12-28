# Bundles a self-contained Windows x64 folder for the Backstage2D editor
# (`backstage_tools.exe`, `backstage_stage.exe`, `backstage_player.exe`,
# required GTK 4 MSVC runtime DLLs, pixbuf SVG loader, compiled GSettings
# schemas, and Adwaita icons; plus `web-player\` if prebuilt in `target\web\player`).
#
# Usage:
#   powershell -ExecutionPolicy Bypass -File scripts/bundle-windows.ps1 [-OutDir target/windows/editor] [-GtkPrefix C:\gtk-build\gtk\x64\release]

[CmdletBinding()]
param(
    [string]$OutDir = "target/windows/editor",
    [string]$GtkPrefix = $(if ($env:BACKSTAGE_GTK_PREFIX) { $env:BACKSTAGE_GTK_PREFIX } else { "C:\gtk-build\gtk\x64\release" })
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$PreviousEngineRev = $env:BACKSTAGE_ENGINE_REV
Push-Location $RepoRoot
try {
    $GtkBin = Join-Path $GtkPrefix "bin"
    $GtkLib = Join-Path $GtkPrefix "lib"
    $GtkPkg = Join-Path $GtkLib "pkgconfig"
    $GtkSchemas = Join-Path $GtkPrefix "share\glib-2.0\schemas"
    $GtkIcons = Join-Path $GtkPrefix "share\icons"

    foreach ($required in @(
        (Join-Path $GtkBin "gtk-4-1.dll"),
        (Join-Path $GtkPkg "gtk4.pc"),
        (Join-Path $GtkSchemas "gschemas.compiled"),
        (Join-Path $GtkIcons "Adwaita\index.theme")
    )) {
        if (-not (Test-Path $required)) {
            throw "GTK 4 installation looks incomplete (missing $required). Build GTK 4 first with gvsbuild (see docs/dev-setup.md)."
        }
    }

    if (($env:PATH -split ";") -notcontains $GtkBin) {
        $env:PATH = "$GtkBin;$env:PATH"
    }
    if (-not $env:PKG_CONFIG_PATH) {
        $env:PKG_CONFIG_PATH = $GtkPkg
    }
    if (-not $env:LIB) {
        $env:LIB = $GtkLib
    }

    # Games made with this editor (File > Add Game Code) get the engine from
    # GitHub at this commit: this checkout won't be on their machines.
    if (-not $env:BACKSTAGE_ENGINE_REV) {
        $env:BACKSTAGE_ENGINE_REV = (& git rev-parse HEAD)
        if ($LASTEXITCODE -ne 0) {
            throw "git rev-parse failed: set BACKSTAGE_ENGINE_REV to the commit being bundled"
        }
        if ((& git status --porcelain --untracked-files=no) -or -not (& git branch -r --contains HEAD)) {
            Write-Warning "This checkout has changes that aren't pushed: games made with this editor won't have them, and won't build if the commit isn't on GitHub."
        }
    }
    Write-Host "==> engine for new games: $env:BACKSTAGE_ENGINE_REV"

    Write-Host "==> cargo build --release --locked (editor, stage, player)"
    & cargo build --release --locked -p backstage_tools -p backstage_stage -p backstage_player
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    # Reads imported DLL names directly from a PE32/PE32+ file's import table
    # so bundling needs neither `dumpbin.exe` nor a Developer Command Prompt.
    function Get-PeImports {
        param([Parameter(Mandatory)][string]$Path)

        $bytes = [System.IO.File]::ReadAllBytes($Path)
        if ($bytes.Length -lt 0x40 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0x5A4D) {
            return @()
        }
        $peOffset = [BitConverter]::ToInt32($bytes, 0x3C)
        if ($peOffset -lt 0 -or ($peOffset + 24) -gt $bytes.Length) {
            return @()
        }
        if ([BitConverter]::ToUInt32($bytes, $peOffset) -ne 0x00004550) {
            return @()
        }
        $numSections = [BitConverter]::ToUInt16($bytes, $peOffset + 6)
        $optHeaderSize = [BitConverter]::ToUInt16($bytes, $peOffset + 20)
        $optOffset = $peOffset + 24
        $magic = [BitConverter]::ToUInt16($bytes, $optOffset)
        $dataDirOffset = switch ($magic) {
            0x20B { $optOffset + 112 } # PE32+
            0x10B { $optOffset + 96 }  # PE32
            default { return @() }
        }
        $importRva = [BitConverter]::ToUInt32($bytes, $dataDirOffset + 8)
        $importSize = [BitConverter]::ToUInt32($bytes, $dataDirOffset + 12)
        if ($importRva -eq 0 -or $importSize -eq 0) {
            return @()
        }

        $secBase = $optOffset + $optHeaderSize
        $sections = for ($i = 0; $i -lt $numSections; $i++) {
            $s = $secBase + ($i * 40)
            [PSCustomObject]@{
                VirtualSize    = [BitConverter]::ToUInt32($bytes, $s + 8)
                VirtualAddress = [BitConverter]::ToUInt32($bytes, $s + 12)
                RawSize        = [BitConverter]::ToUInt32($bytes, $s + 16)
                RawPointer     = [BitConverter]::ToUInt32($bytes, $s + 20)
            }
        }

        function Convert-RvaToOffset([uint32]$Rva) {
            foreach ($sec in $sections) {
                $span = [Math]::Max($sec.VirtualSize, $sec.RawSize)
                if ($Rva -ge $sec.VirtualAddress -and $Rva -lt ($sec.VirtualAddress + $span)) {
                    return [int]($sec.RawPointer + ($Rva - $sec.VirtualAddress))
                }
            }
            return -1
        }

        $descOffset = Convert-RvaToOffset $importRva
        if ($descOffset -lt 0) {
            return @()
        }

        $names = New-Object System.Collections.Generic.List[string]
        for ($pos = $descOffset; ($pos + 20) -le $bytes.Length; $pos += 20) {
            $origFirstThunk = [BitConverter]::ToUInt32($bytes, $pos)
            $nameRva = [BitConverter]::ToUInt32($bytes, $pos + 12)
            $firstThunk = [BitConverter]::ToUInt32($bytes, $pos + 16)
            if ($origFirstThunk -eq 0 -and $nameRva -eq 0 -and $firstThunk -eq 0) {
                break
            }
            $nameOffset = Convert-RvaToOffset $nameRva
            if ($nameOffset -ge 0 -and $nameOffset -lt $bytes.Length) {
                $end = $nameOffset
                while ($end -lt $bytes.Length -and $bytes[$end] -ne 0) {
                    $end++
                }
                $names.Add([System.Text.Encoding]::ASCII.GetString($bytes, $nameOffset, $end - $nameOffset))
            }
        }
        return $names
    }

    if (Test-Path $OutDir) {
        Remove-Item -Recurse -Force $OutDir
    }
    New-Item -ItemType Directory -Force $OutDir | Out-Null
    $ResolvedOut = (Resolve-Path $OutDir).Path

    Write-Host "==> staging executables -> $ResolvedOut"
    $queue = New-Object System.Collections.Generic.Queue[string]
    foreach ($exe in @("backstage_tools.exe", "backstage_stage.exe", "backstage_player.exe")) {
        $src = Join-Path "target\release" $exe
        $dst = Join-Path $ResolvedOut $exe
        Copy-Item $src $dst
        $queue.Enqueue($dst)
    }

    # GLib subprocess and D-Bus helper binaries that GTK/GIO may invoke at runtime.
    foreach ($helper in @("gdbus.exe", "gspawn-win64-helper.exe", "gspawn-win64-helper-console.exe")) {
        $src = Join-Path $GtkBin $helper
        if (Test-Path $src) {
            $dst = Join-Path $ResolvedOut $helper
            Copy-Item $src $dst
            $queue.Enqueue($dst)
        }
    }

    # GdkPixbuf loaders (notably librsvg's SVG loader for scalable icons).
    $pixbufSrc = Join-Path $GtkLib "gdk-pixbuf-2.0"
    if (Test-Path $pixbufSrc) {
        $pixbufDst = Join-Path $ResolvedOut "lib\gdk-pixbuf-2.0"
        New-Item -ItemType Directory -Force (Split-Path $pixbufDst -Parent) | Out-Null
        Copy-Item -Recurse $pixbufSrc $pixbufDst
        Get-ChildItem $pixbufDst -Recurse -Filter "*.pdb" | Remove-Item -Force
        foreach ($loader in Get-ChildItem $pixbufDst -Recurse -Filter "*.dll") {
            $queue.Enqueue($loader.FullName)
        }
    }

    # Walk the transitive closure of DLLs present in $GtkPrefix\bin.
    $copiedDlls = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
    while ($queue.Count -gt 0) {
        $binary = $queue.Dequeue()
        foreach ($dllName in Get-PeImports -Path $binary) {
            $candidate = Join-Path $GtkBin $dllName
            if ((Test-Path $candidate) -and $copiedDlls.Add($dllName)) {
                $dst = Join-Path $ResolvedOut $dllName
                Copy-Item $candidate $dst
                $queue.Enqueue($dst)
            }
        }
    }
    Write-Host "==> bundled $($copiedDlls.Count) GTK runtime DLLs"

    # Compiled GSettings schemas (required by GtkFileDialog / GtkColorDialog / GtkSettings).
    $schemaDst = Join-Path $ResolvedOut "share\glib-2.0\schemas"
    New-Item -ItemType Directory -Force $schemaDst | Out-Null
    Copy-Item (Join-Path $GtkSchemas "*.xml") $schemaDst -ErrorAction SilentlyContinue
    Copy-Item (Join-Path $GtkSchemas "gschemas.compiled") $schemaDst
    $compileSchemas = Join-Path $GtkBin "glib-compile-schemas.exe"
    if (Test-Path $compileSchemas) {
        & $compileSchemas $schemaDst
        if ($LASTEXITCODE -ne 0) {
            throw "glib-compile-schemas failed"
        }
    }
    Get-ChildItem $schemaDst -Filter "*.xml" -ErrorAction SilentlyContinue | Remove-Item -Force

    # Adwaita and hicolor icon themes (symbolic header-bar icons, cursors).
    $iconsDst = Join-Path $ResolvedOut "share\icons"
    New-Item -ItemType Directory -Force $iconsDst | Out-Null
    foreach ($theme in @("Adwaita", "hicolor")) {
        $src = Join-Path $GtkIcons $theme
        if (Test-Path $src) {
            Copy-Item -Recurse $src (Join-Path $iconsDst $theme)
        }
    }

    # Include the prebuilt WebGPU player runtime if `scripts/build-web.sh player` was run.
    if (Test-Path "target\web\player\runtime.txt") {
        Copy-Item -Recurse "target\web\player" (Join-Path $ResolvedOut "web-player")
        Write-Host "==> bundled prebuilt web-player runtime"
    }

    $totalMb = [Math]::Round(
        ((Get-ChildItem $ResolvedOut -Recurse -File | Measure-Object -Property Length -Sum).Sum / 1MB),
        1
    )
    Write-Host "==> ready: $ResolvedOut ($totalMb MB)"
} finally {
    # Or the next bundle from this session would keep this commit.
    $env:BACKSTAGE_ENGINE_REV = $PreviousEngineRev
    Pop-Location
}
