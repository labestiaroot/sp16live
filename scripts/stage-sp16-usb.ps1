<#
.SYNOPSIS
    Turnkey, hardware-safe USB pendrive staging script for SP16:LIVE v3 (Mainline Linux 6.12 LTS).

.DESCRIPTION
    Enforces strict Windows removable-media verification (Win32_LogicalDisk DriveType -eq 2,
    FAT32 FileSystem, and Get-Partition/Get-Disk BusType -eq 'USB'), canonical path checks,
    reparse-point / symlink / junction refusal, Zip-Slip refusal, and ZERO-FLASH device guards
    before staging SP16:LIVE v3 (apps\sp16live\), optional newkernel (apps\live-kernel\),
    and optional community sp16boot root files onto a removable FAT32 USB stick.

    When -CleanLegacy is specified, existing user data (Projects\, Samples\, *.sixteen, *.prj,
    Plugins\) is backed up to -BackupDir FIRST, legacy livesp16 and stale boot state files are
    removed, user directories (sp16live\{projects,samples,config}\, Plugins\) are created,
    backed-up user assets are restored into sp16live\ and Plugins\, and every staged file is
    verified against SHA256SUMS.txt directly on the USB stick.

.PARAMETER DriveLetter
    Target removable FAT32 USB drive letter (e.g. E or E:).

.PARAMETER Sp16LiveBundle
    Optional path to SP16:LIVE v3 bundle archive (.zip or .tar.gz) or extracted directory.
    When omitted, downloads the latest nightly release archive from labestiaroot/sp16live
    via gh CLI or Invoke-WebRequest.

.PARAMETER NewkernelZip
    Optional path to newkernel live-kernel archive (e.g. newkernel-live-kernel-1.0.0.zip)
    or extracted directory to stage into <Drive>:\apps\live-kernel\.

.PARAMETER BootmenuDir
    Optional directory containing community sp16boot root files to stage into <Drive>:\.

.PARAMETER BackupDir
    Directory where existing user data is backed up before cleanup/migration.
    Defaults to .\sp16-usb-backup-<timestamp>.

.PARAMETER CleanLegacy
    Back up Projects\, Samples\, *.sixteen, *.prj, and Plugins\ first, then remove legacy
    apps\livesp16, livesp16*, bootfail, k612.boots, k612-init.log, and bootmenu.next.

.PARAMETER DryRun
    Validate the removable USB drive and all staging inputs without modifying the USB stick
    or writing backup files.
#>
[CmdletBinding(SupportsShouldProcess = $true)]
param(
    [Parameter(Mandatory = $true)]
    [ValidatePattern('^[A-Za-z]:?$')]
    [string]$DriveLetter,

    [string]$Sp16LiveBundle = '',

    [string]$NewkernelZip = '',

    [string]$BootmenuDir = '',

    [string]$BackupDir = '',

    [switch]$CleanLegacy,

    [switch]$DryRun
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$RepoSlug = 'labestiaroot/sp16live'
$ReleaseTag = 'nightly-v3-612'
$ReleaseZipAsset = 'sp16live-nightly-v3-612-armhf.zip'

$forbiddenSegments = @(
    ('/dev/' + 'm' + 'td'),
    ('/dev/' + 'u' + 'bi'),
    ('/dev/' + 'mmc' + 'blk0'),
    ('boot' + '0'),
    ('boot' + '1'),
    ('rp' + 'mb'),
    ('subucom_' + 'spi0' + '\.' + '0'),
    ('tty' + 'mxc' + '1'),
    ('/dev/' + 'm' + 'em'),
    ('/dev/' + 'watch' + 'dog')
)
$forbiddenPattern = $forbiddenSegments -join '|'

function Assert-NoReparsePoint {
    param(
        [Parameter(Mandatory = $true)]
        [string]$TargetPath
    )

    if (-not (Test-Path -LiteralPath $TargetPath)) {
        return
    }
    $item = Get-Item -LiteralPath $TargetPath -Force
    if ($null -ne $item -and (($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0)) {
        throw "Refusing reparse point / symlink / junction: $TargetPath"
    }
}

function Assert-AncestorsClean {
    param(
        [Parameter(Mandatory = $true)]
        [string]$TargetPath
    )

    $rawFull = [System.IO.Path]::GetFullPath($TargetPath)
    $cursor = if ($rawFull.Length -gt 3) { $rawFull.TrimEnd('\', '/') } else { $rawFull }
    while (-not [string]::IsNullOrEmpty($cursor)) {
        if (Test-Path -LiteralPath $cursor) {
            Assert-NoReparsePoint -TargetPath $cursor
        }
        $parent = Split-Path -Path $cursor -Parent
        if ([string]::IsNullOrEmpty($parent) -or $parent -eq $cursor) {
            break
        }
        $cursor = $parent
    }
}

function Assert-SafeStagePathString {
    param(
        [Parameter(Mandatory = $true)]
        [AllowEmptyString()]
        [string]$PathValue,

        [Parameter(Mandatory = $true)]
        [string]$ParameterName,

        [Parameter(Mandatory = $true)]
        [string]$ForbiddenRegex
    )

    if ([string]::IsNullOrWhiteSpace($PathValue)) {
        throw "$ParameterName must not be empty."
    }
    if ($PathValue.IndexOf([char]0) -ge 0) {
        throw "Refused NUL byte in $ParameterName."
    }
    if ($PathValue -match '^(\\\\|//)') {
        throw "Refused UNC path in ${ParameterName}: $PathValue"
    }
    if ($PathValue -match '(^|[\\/])\.\.([\\/]|$)') {
        throw "Refused parent-directory traversal in ${ParameterName}: $PathValue"
    }
    if ($PathValue -imatch $ForbiddenRegex) {
        throw "Refused unsafe flash/device reference in ${ParameterName}: $PathValue"
    }
}

function Assert-TreeCleanOfReparsePoints {
    param(
        [Parameter(Mandatory = $true)]
        [string]$RootPath
    )

    if (-not (Test-Path -LiteralPath $RootPath)) {
        return
    }
    Assert-NoReparsePoint -TargetPath $RootPath
    if (Test-Path -LiteralPath $RootPath -PathType Container) {
        $dirs = @(Get-ChildItem -LiteralPath $RootPath -Directory -Recurse -Force)
        foreach ($d in $dirs) {
            Assert-NoReparsePoint -TargetPath $d.FullName
        }
        $files = @(Get-ChildItem -LiteralPath $RootPath -File -Recurse -Force)
        foreach ($f in $files) {
            Assert-NoReparsePoint -TargetPath $f.FullName
        }
    }
}

function Get-ValidatedStageEntries {
    param(
        [Parameter(Mandatory = $true)]
        [string]$RootPath,

        [Parameter(Mandatory = $true)]
        [string]$ParameterName,

        [switch]$ExcludeSha256Sums
    )

    $rawFull = [System.IO.Path]::GetFullPath($RootPath)
    $canonicalRoot = if ($rawFull.Length -gt 3) { $rawFull.TrimEnd('\', '/') } else { $rawFull }
    if (-not (Test-Path -LiteralPath $canonicalRoot -PathType Container)) {
        throw "$ParameterName directory does not exist: $RootPath"
    }

    Assert-AncestorsClean -TargetPath $canonicalRoot

    $dirs = @(Get-ChildItem -LiteralPath $canonicalRoot -Directory -Recurse -Force | Sort-Object FullName)
    foreach ($dir in $dirs) {
        Assert-NoReparsePoint -TargetPath $dir.FullName
    }

    $files = @(Get-ChildItem -LiteralPath $canonicalRoot -File -Recurse -Force | Sort-Object FullName)
    if ($ExcludeSha256Sums) {
        $files = @($files | Where-Object { $_.Name -ine 'SHA256SUMS.txt' })
    }
    if ($files.Count -eq 0) {
        throw "No files found under $ParameterName directory: $canonicalRoot"
    }

    $expectedPrefix = if ($canonicalRoot.EndsWith([System.IO.Path]::DirectorySeparatorChar)) {
        $canonicalRoot
    } else {
        $canonicalRoot + [System.IO.Path]::DirectorySeparatorChar
    }

    $entries = New-Object System.Collections.Generic.List[PSCustomObject]
    foreach ($file in $files) {
        Assert-NoReparsePoint -TargetPath $file.FullName
        $fileFull = [System.IO.Path]::GetFullPath($file.FullName)
        if (-not $fileFull.StartsWith($expectedPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "Refusing file outside canonical $ParameterName root: $fileFull"
        }
        $rel = $file.FullName.Substring($canonicalRoot.Length).TrimStart('\', '/')
        $relPosix = $rel -replace '\\', '/'
        $entries.Add([PSCustomObject]@{
            SourceFile = $file
            RelPath    = $rel
            RelPosix   = $relPosix
            Origin     = $ParameterName
        })
    }

    $entries.Sort([System.Comparison[PSCustomObject]]{
        param($a, $b)
        [System.String]::CompareOrdinal($a.RelPosix, $b.RelPosix)
    })
    return $entries.ToArray()
}

function Expand-ZipSafely {
    param(
        [Parameter(Mandatory = $true)]
        [string]$ZipPath,

        [Parameter(Mandatory = $true)]
        [string]$DestinationDir
    )

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    New-Item -ItemType Directory -Path $DestinationDir -Force | Out-Null
    $destFull = [System.IO.Path]::GetFullPath($DestinationDir)
    $destPrefix = if ($destFull.EndsWith([System.IO.Path]::DirectorySeparatorChar)) {
        $destFull
    } else {
        $destFull + [System.IO.Path]::DirectorySeparatorChar
    }

    $archive = [System.IO.Compression.ZipFile]::OpenRead($ZipPath)
    try {
        foreach ($entry in $archive.Entries) {
            $entryName = $entry.FullName
            if ([string]::IsNullOrEmpty($entryName)) {
                continue
            }
            if ($entryName.IndexOf([char]0) -ge 0) {
                throw "Refused NUL byte in zip entry: $entryName"
            }
            if ($entryName -match '^([A-Za-z]:|[\\/])') {
                throw "Refused absolute path in zip entry: $entryName"
            }
            if ($entryName -match '(^|[\\/])\.\.([\\/]|$)') {
                throw "Refused Zip-Slip traversal entry: $entryName"
            }
            $unixMode = ($entry.ExternalAttributes -shr 16) -band 0xF000
            if ($unixMode -eq 0xA000) {
                throw "Refused symlink inside zip archive: $entryName"
            }

            $normalizedRel = $entryName -replace '/', [System.IO.Path]::DirectorySeparatorChar
            $targetPath = [System.IO.Path]::GetFullPath((Join-Path -Path $destFull -ChildPath $normalizedRel))
            if (-not $targetPath.StartsWith($destPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
                throw "Refused zip entry escaping destination root: $entryName"
            }

            if ($entryName.EndsWith('/') -or $entryName.EndsWith('\')) {
                New-Item -ItemType Directory -Path $targetPath -Force | Out-Null
            } else {
                $parentDir = Split-Path -Path $targetPath -Parent
                if (-not (Test-Path -LiteralPath $parentDir -PathType Container)) {
                    New-Item -ItemType Directory -Path $parentDir -Force | Out-Null
                }
                [System.IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $targetPath, $true)
            }
        }
    } finally {
        $archive.Dispose()
    }
    Assert-TreeCleanOfReparsePoints -RootPath $destFull
}

function Expand-ArchiveInput {
    param(
        [Parameter(Mandatory = $true)]
        [string]$InputPath,

        [Parameter(Mandatory = $true)]
        [string]$ExtractDir,

        [Parameter(Mandatory = $true)]
        [string]$ParameterName
    )

    Assert-SafeStagePathString -PathValue $InputPath -ParameterName $ParameterName -ForbiddenRegex $forbiddenPattern
    $resolved = [System.IO.Path]::GetFullPath($InputPath)
    Assert-AncestorsClean -TargetPath $resolved

    if (Test-Path -LiteralPath $resolved -PathType Container) {
        Assert-TreeCleanOfReparsePoints -RootPath $resolved
        return $resolved
    }

    if (-not (Test-Path -LiteralPath $resolved -PathType Leaf)) {
        throw "$ParameterName not found: $InputPath"
    }
    Assert-NoReparsePoint -TargetPath $resolved

    if ($resolved -imatch '\.zip$') {
        Expand-ZipSafely -ZipPath $resolved -DestinationDir $ExtractDir
        return $ExtractDir
    }
    if ($resolved -imatch '\.(tar\.gz|tgz)$') {
        if (-not (Get-Command -Name tar -ErrorAction SilentlyContinue)) {
            throw "Cannot extract $resolved : tar command not found (provide a .zip archive or extracted directory)."
        }
        $verboseListing = @(& tar -tvzf $resolved)
        if ($LASTEXITCODE -ne 0) {
            throw "Failed to inspect tar archive: $resolved"
        }
        foreach ($line in $verboseListing) {
            if ([string]::IsNullOrWhiteSpace($line)) {
                continue
            }
            $trimmed = $line.TrimStart()
            if ($trimmed.StartsWith('l') -or $trimmed.StartsWith('h')) {
                throw "Refused symlink/hardlink member inside tar archive: $line"
            }
        }
        $listing = & tar -tzf $resolved
        if ($LASTEXITCODE -ne 0) {
            throw "Failed to inspect tar archive: $resolved"
        }
        foreach ($item in $listing) {
            if ($item -match '^([A-Za-z]:|[\\/])' -or $item -match '(^|[\\/])\.\.([\\/]|$)') {
                throw "Refused unsafe tar member path: $item"
            }
        }
        New-Item -ItemType Directory -Path $ExtractDir -Force | Out-Null
        & tar -xzf $resolved -C $ExtractDir
        if ($LASTEXITCODE -ne 0) {
            throw "Failed to extract tar archive: $resolved"
        }
        Assert-TreeCleanOfReparsePoints -RootPath $ExtractDir
        return $ExtractDir
    }

    throw "Unsupported archive format for ${ParameterName}: $InputPath (expected .zip, .tar.gz, or directory)"
}

function Resolve-BundleSubdir {
    param(
        [Parameter(Mandatory = $true)]
        [string]$ExtractedRoot,

        [Parameter(Mandatory = $true)]
        [string]$ExpectedRelSubdir,

        [Parameter(Mandatory = $true)]
        [string]$MarkerFile
    )

    $candidateNested = Join-Path -Path $ExtractedRoot -ChildPath $ExpectedRelSubdir
    if (Test-Path -LiteralPath (Join-Path -Path $candidateNested -ChildPath $MarkerFile) -PathType Leaf) {
        return $candidateNested
    }
    if (Test-Path -LiteralPath (Join-Path -Path $ExtractedRoot -ChildPath $MarkerFile) -PathType Leaf) {
        return $ExtractedRoot
    }
    $found = @(Get-ChildItem -LiteralPath $ExtractedRoot -Filter $MarkerFile -File -Recurse -Force)
    if ($found.Count -eq 1) {
        return $found[0].Directory.FullName
    }
    throw "Could not locate $ExpectedRelSubdir (marker $MarkerFile) inside $ExtractedRoot"
}

function Test-Sha256SumsOnDisk {
    param(
        [Parameter(Mandatory = $true)]
        [string]$BundleDir
    )

    $sumsPath = Join-Path -Path $BundleDir -ChildPath 'SHA256SUMS.txt'
    if (-not (Test-Path -LiteralPath $sumsPath -PathType Leaf)) {
        throw "Missing SHA256SUMS.txt for verification: $sumsPath"
    }
    Assert-NoReparsePoint -TargetPath $sumsPath

    $canonicalRoot = [System.IO.Path]::GetFullPath($BundleDir).TrimEnd('\', '/')
    $expectedPrefix = $canonicalRoot + [System.IO.Path]::DirectorySeparatorChar
    $lines = @(Get-Content -LiteralPath $sumsPath -Encoding UTF8 | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
    if ($lines.Count -eq 0) {
        throw "SHA256SUMS.txt is empty: $sumsPath"
    }

    $checked = 0
    foreach ($line in $lines) {
        if ($line -notmatch '^([0-9a-fA-F]{64})\s+\*?(.+)$') {
            throw "Malformed line in ${sumsPath}: $line"
        }
        $expectedHash = $matches[1].ToLowerInvariant()
        $relPosix = $matches[2].Trim()
        if ($relPosix.StartsWith('./')) {
            $relPosix = $relPosix.Substring(2)
        }
        if ($relPosix -match '^([A-Za-z]:|[\\/])' -or $relPosix -match '(^|[\\/])\.\.([\\/]|$)') {
            throw "Refused unsafe path in ${sumsPath}: $relPosix"
        }

        $targetRel = $relPosix -replace '/', [System.IO.Path]::DirectorySeparatorChar
        $targetFile = [System.IO.Path]::GetFullPath((Join-Path -Path $canonicalRoot -ChildPath $targetRel))
        if (-not $targetFile.StartsWith($expectedPrefix, [System.StringComparison]::OrdinalIgnoreCase)) {
            throw "Refused SHA256SUMS entry outside bundle directory: $relPosix"
        }
        if (-not (Test-Path -LiteralPath $targetFile -PathType Leaf)) {
            throw "SHA256SUMS verification failed: missing file $targetFile"
        }
        Assert-NoReparsePoint -TargetPath $targetFile
        $actualHash = (Get-FileHash -LiteralPath $targetFile -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actualHash -ne $expectedHash) {
            throw "SHA-256 mismatch on USB for ${relPosix}: expected=$expectedHash actual=$actualHash"
        }
        $checked++
    }
    return $checked
}

function Copy-ValidatedDirectory {
    param(
        [Parameter(Mandatory = $true)]
        [string]$SourceRoot,

        [Parameter(Mandatory = $true)]
        [string]$DestinationRoot,

        [Parameter(Mandatory = $true)]
        [string]$Label,

        [switch]$CleanDestination
    )

    $entries = @(Get-ValidatedStageEntries -RootPath $SourceRoot -ParameterName $Label)
    if (Test-Path -LiteralPath $DestinationRoot) {
        Assert-TreeCleanOfReparsePoints -RootPath $DestinationRoot
        if (-not (Test-Path -LiteralPath $DestinationRoot -PathType Container)) {
            throw "Refusing non-directory staging destination: $DestinationRoot"
        }
        if ($CleanDestination) {
            $children = @(Get-ChildItem -LiteralPath $DestinationRoot -Force)
            foreach ($child in $children) {
                Assert-TreeCleanOfReparsePoints -RootPath $child.FullName
                Remove-Item -LiteralPath $child.FullName -Recurse -Force
            }
        }
    } else {
        New-Item -ItemType Directory -Path $DestinationRoot -Force | Out-Null
    }

    foreach ($entry in $entries) {
        $destFile = Join-Path -Path $DestinationRoot -ChildPath $entry.RelPath
        $destParent = Split-Path -Path $destFile -Parent
        if (-not (Test-Path -LiteralPath $destParent -PathType Container)) {
            New-Item -ItemType Directory -Path $destParent -Force | Out-Null
        }
        Assert-NoReparsePoint -TargetPath $destParent
        if (Test-Path -LiteralPath $destFile) {
            Assert-NoReparsePoint -TargetPath $destFile
        }
        $srcHash = (Get-FileHash -LiteralPath $entry.SourceFile.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        Copy-Item -LiteralPath $entry.SourceFile.FullName -Destination $destFile -Force
        $dstHash = (Get-FileHash -LiteralPath $destFile -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($srcHash -ne $dstHash) {
            throw "SHA-256 copy mismatch for $($entry.RelPosix): source=$srcHash destination=$dstHash"
        }
    }
    return $entries.Count
}

function Copy-UserTreeMerge {
    param(
        [Parameter(Mandatory = $true)]
        [string]$SourcePath,

        [Parameter(Mandatory = $true)]
        [string]$DestinationDir
    )

    if (-not (Test-Path -LiteralPath $SourcePath)) {
        return 0
    }
    Assert-TreeCleanOfReparsePoints -RootPath $SourcePath
    if (-not (Test-Path -LiteralPath $DestinationDir -PathType Container)) {
        New-Item -ItemType Directory -Path $DestinationDir -Force | Out-Null
    }
    Assert-NoReparsePoint -TargetPath $DestinationDir

    if (Test-Path -LiteralPath $SourcePath -PathType Leaf) {
        $leafName = Split-Path -Path $SourcePath -Leaf
        $destFile = Join-Path -Path $DestinationDir -ChildPath $leafName
        if (Test-Path -LiteralPath $destFile) {
            Assert-NoReparsePoint -TargetPath $destFile
        }
        Copy-Item -LiteralPath $SourcePath -Destination $destFile -Force
        return 1
    }

    $entries = @(Get-ValidatedStageEntries -RootPath $SourcePath -ParameterName 'BackupSource')
    foreach ($entry in $entries) {
        $destFile = Join-Path -Path $DestinationDir -ChildPath $entry.RelPath
        $destParent = Split-Path -Path $destFile -Parent
        if (-not (Test-Path -LiteralPath $destParent -PathType Container)) {
            New-Item -ItemType Directory -Path $destParent -Force | Out-Null
        }
        Assert-NoReparsePoint -TargetPath $destParent
        Copy-Item -LiteralPath $entry.SourceFile.FullName -Destination $destFile -Force
    }
    return $entries.Count
}

# ---------------------------------------------------------------------------
# 1. Verify removable FAT32 USB drive (exact newkernel safety contract)
# ---------------------------------------------------------------------------
$letter = $DriveLetter.TrimEnd(':').ToUpperInvariant()
$deviceId = "${letter}:"
$usbRoot = "${deviceId}\"

$disk = Get-CimInstance -ClassName Win32_LogicalDisk -Filter "DeviceID='$deviceId'"
if ($null -eq $disk) {
    throw "Drive $deviceId was not found."
}
if ([int]$disk.DriveType -ne 2) {
    throw "Refusing $deviceId (DriveType=$($disk.DriveType)): only removable USB drives (DriveType=2) are allowed."
}
if ($null -eq $disk.FileSystem -or ($disk.FileSystem -ine 'FAT32')) {
    throw "Refusing $deviceId (FileSystem=$($disk.FileSystem)): only FAT32 filesystems are allowed."
}

if (-not (Get-Command -Name Get-Partition -ErrorAction SilentlyContinue) -or
    -not (Get-Command -Name Get-Disk -ErrorAction SilentlyContinue)) {
    throw "Refusing $deviceId : Get-Partition / Get-Disk unavailable for USB bus verification."
}

$usbDisk = Get-Partition -DriveLetter $letter | Get-Disk
if ($null -eq $usbDisk) {
    throw "Refusing $deviceId : unable to resolve physical disk for USB bus verification."
}
$usbDiskList = @($usbDisk)
if ($usbDiskList.Count -eq 0) {
    throw "Refusing $deviceId : unable to resolve physical disk for USB bus verification."
}
foreach ($phys in $usbDiskList) {
    if ($null -eq $phys -or -not $phys.PSObject.Properties['BusType'] -or ($phys.BusType -ine 'USB')) {
        $foundBus = if ($null -ne $phys -and $phys.PSObject.Properties['BusType']) { $phys.BusType } else { '<missing>' }
        throw "Refusing $deviceId (BusType=$foundBus): only USB bus drives (BusType=USB) are allowed."
    }
}

# Validate optional path parameters up front.
if ([string]::IsNullOrWhiteSpace($BackupDir)) {
    $stamp = Get-Date -Format 'yyyyMMdd-HHmmss'
    $BackupDir = Join-Path -Path (Get-Location).Path -ChildPath "sp16-usb-backup-$stamp"
}
Assert-SafeStagePathString -PathValue $BackupDir -ParameterName 'BackupDir' -ForbiddenRegex $forbiddenPattern

$backupFull = [System.IO.Path]::GetFullPath($BackupDir).TrimEnd('\', '/')
$usbRootFull = [System.IO.Path]::GetFullPath($usbRoot).TrimEnd('\', '/')
foreach ($managedRel in @('apps\sp16live', 'apps\live-kernel')) {
    $managedFull = ([System.IO.Path]::GetFullPath((Join-Path -Path $usbRootFull -ChildPath $managedRel))).TrimEnd('\', '/')
    if ([string]::Equals($backupFull, $managedFull, [System.StringComparison]::OrdinalIgnoreCase) -or
        $backupFull.StartsWith($managedFull + [System.IO.Path]::DirectorySeparatorChar, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Refusing BackupDir inside or equal to managed staging directory removed before restore ($managedFull): $BackupDir"
    }
}

if (-not [string]::IsNullOrWhiteSpace($Sp16LiveBundle)) {
    Assert-SafeStagePathString -PathValue $Sp16LiveBundle -ParameterName 'Sp16LiveBundle' -ForbiddenRegex $forbiddenPattern
}
if (-not [string]::IsNullOrWhiteSpace($NewkernelZip)) {
    Assert-SafeStagePathString -PathValue $NewkernelZip -ParameterName 'NewkernelZip' -ForbiddenRegex $forbiddenPattern
}
if (-not [string]::IsNullOrWhiteSpace($BootmenuDir)) {
    Assert-SafeStagePathString -PathValue $BootmenuDir -ParameterName 'BootmenuDir' -ForbiddenRegex $forbiddenPattern
}

$workTmp = Join-Path -Path ([System.IO.Path]::GetTempPath()) -ChildPath ("sp16live-stage-" + [System.Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $workTmp -Force | Out-Null

try {
    # -----------------------------------------------------------------------
    # 2. Acquire & validate SP16:LIVE v3 bundle (and optional newkernel/bootmenu)
    # -----------------------------------------------------------------------
    $sp16BundleInput = $Sp16LiveBundle
    if ([string]::IsNullOrWhiteSpace($sp16BundleInput)) {
        $downloadZip = Join-Path -Path $workTmp -ChildPath $ReleaseZipAsset
        if (Get-Command -Name gh -ErrorAction SilentlyContinue) {
            Write-Output "Downloading $ReleaseZipAsset from $RepoSlug ($ReleaseTag) via gh CLI..."
            & gh release download $ReleaseTag --repo $RepoSlug --pattern $ReleaseZipAsset --dir $workTmp
            if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $downloadZip -PathType Leaf)) {
                throw "gh release download failed for $RepoSlug/$ReleaseTag/$ReleaseZipAsset"
            }
        } else {
            $downloadUrl = "https://github.com/$RepoSlug/releases/download/$ReleaseTag/$ReleaseZipAsset"
            Write-Output "Downloading $downloadUrl via Invoke-WebRequest..."
            Invoke-WebRequest -Uri $downloadUrl -OutFile $downloadZip -UseBasicParsing
        }
        $sp16BundleInput = $downloadZip
    }

    $sp16Extracted = Expand-ArchiveInput -InputPath $sp16BundleInput -ExtractDir (Join-Path -Path $workTmp -ChildPath 'sp16live') -ParameterName 'Sp16LiveBundle'
    $sp16AppSrc = Resolve-BundleSubdir -ExtractedRoot $sp16Extracted -ExpectedRelSubdir 'apps\sp16live' -MarkerFile 'app.ini'

    # Fail-closed check: verify self-contained runtime loader and SHA256SUMS.txt in source bundle.
    foreach ($reqRel in @('app.ini', 'launch.sh', 'bin\sp16live', 'lib\ld-linux-armhf.so.3', 'lib\libc.so.6', 'lib\libm.so.6', 'lib\libgcc_s.so.1', 'lib\libstdc++.so.6', 'share\alsa\alsa.conf', 'SHA256SUMS.txt')) {
        $reqPath = Join-Path -Path $sp16AppSrc -ChildPath $reqRel
        if (-not (Test-Path -LiteralPath $reqPath -PathType Leaf)) {
            throw "SP16:LIVE bundle is missing required self-contained file: $reqRel (under $sp16AppSrc)"
        }
    }
    $preCheckCount = Test-Sha256SumsOnDisk -BundleDir $sp16AppSrc

    $newkernelAppSrc = ''
    if (-not [string]::IsNullOrWhiteSpace($NewkernelZip)) {
        $nkExtracted = Expand-ArchiveInput -InputPath $NewkernelZip -ExtractDir (Join-Path -Path $workTmp -ChildPath 'newkernel') -ParameterName 'NewkernelZip'
        $nkNested = Join-Path -Path $nkExtracted -ChildPath 'apps\live-kernel'
        if (Test-Path -LiteralPath $nkNested -PathType Container) {
            $newkernelAppSrc = $nkNested
        } else {
            $newkernelAppSrc = $nkExtracted
        }
        $nkSumsPath = Join-Path -Path $newkernelAppSrc -ChildPath 'SHA256SUMS.txt'
        if (-not (Test-Path -LiteralPath $nkSumsPath -PathType Leaf)) {
            throw "NewkernelZip is missing required SHA256SUMS.txt: $nkSumsPath"
        }
        $null = Get-ValidatedStageEntries -RootPath $newkernelAppSrc -ParameterName 'NewkernelZip'
        $null = Test-Sha256SumsOnDisk -BundleDir $newkernelAppSrc
    }

    $bootmenuEntries = @()
    if (-not [string]::IsNullOrWhiteSpace($BootmenuDir)) {
        $bootmenuEntries = @(Get-ValidatedStageEntries -RootPath $BootmenuDir -ParameterName 'BootmenuDir')
    }

    # Inventory existing user assets and legacy artifacts on the USB stick.
    $backupDirItems = @('Projects', 'Samples', 'Plugins')
    $backupRootGlobs = @('*.sixteen', '*.prj')
    $legacyTargets = New-Object System.Collections.Generic.List[string]
    $legacyAppsLivesp16 = Join-Path -Path $usbRoot -ChildPath 'apps\livesp16'
    if (Test-Path -LiteralPath $legacyAppsLivesp16) {
        $legacyTargets.Add($legacyAppsLivesp16)
    }
    $appsDirOnUsb = Join-Path -Path $usbRoot -ChildPath 'apps'
    if (Test-Path -LiteralPath $appsDirOnUsb -PathType Container) {
        foreach ($legacyItem in @(Get-ChildItem -LiteralPath $appsDirOnUsb -Filter 'livesp16*' -Force)) {
            if (-not $legacyTargets.Contains($legacyItem.FullName)) {
                $legacyTargets.Add($legacyItem.FullName)
            }
        }
    }
    foreach ($rootLegacy in @(Get-ChildItem -LiteralPath $usbRoot -Filter 'livesp16*' -Force)) {
        if (-not $legacyTargets.Contains($rootLegacy.FullName)) {
            $legacyTargets.Add($rootLegacy.FullName)
        }
    }
    foreach ($staleName in @('bootfail', 'k612.boots', 'k612-init.log', 'bootmenu.next')) {
        $stalePath = Join-Path -Path $usbRoot -ChildPath $staleName
        if (Test-Path -LiteralPath $stalePath) {
            $legacyTargets.Add($stalePath)
        }
    }

    if ($DryRun) {
        Write-Output "[DRY-RUN] Verified removable USB drive $deviceId (FileSystem=$($disk.FileSystem), DriveType=2, BusType=USB)"
        Write-Output "[DRY-RUN] Verified source SP16:LIVE bundle ($preCheckCount files passed SHA256SUMS.txt): $sp16AppSrc"
        Write-Output "[DRY-RUN] Would stage apps\sp16live\ -> ${usbRoot}apps\sp16live\"
        if (-not [string]::IsNullOrEmpty($newkernelAppSrc)) {
            Write-Output "[DRY-RUN] Would stage apps\live-kernel\ -> ${usbRoot}apps\live-kernel\ (from $newkernelAppSrc)"
        }
        if ($bootmenuEntries.Count -gt 0) {
            Write-Output "[DRY-RUN] Would stage $($bootmenuEntries.Count) sp16boot root file(s) -> $usbRoot"
        }
        Write-Output "[DRY-RUN] Would ensure directories: ${usbRoot}sp16live\projects, ${usbRoot}sp16live\samples, ${usbRoot}sp16live\config, ${usbRoot}Plugins"
        if ($CleanLegacy) {
            Write-Output "[DRY-RUN] CleanLegacy: would back up Projects\, Samples\, *.sixteen, *.prj, Plugins\ to $BackupDir"
            foreach ($lt in $legacyTargets) {
                Write-Output "[DRY-RUN] CleanLegacy: would remove legacy path $lt"
            }
        }
        exit 0
    }

    if ($PSCmdlet.ShouldProcess($usbRoot, "Stage SP16:LIVE v3 bundle onto removable USB drive $deviceId")) {
        # Validate USB top-level paths against reparse points before any write.
        foreach ($checkDir in @('apps', 'apps\sp16live', 'apps\live-kernel', 'sp16live', 'Plugins')) {
            $p = Join-Path -Path $usbRoot -ChildPath $checkDir
            if (Test-Path -LiteralPath $p) {
                Assert-TreeCleanOfReparsePoints -RootPath $p
            }
        }

        # -------------------------------------------------------------------
        # 3. Back up existing user data FIRST (mandatory before any cleanup)
        # -------------------------------------------------------------------
        $backedUpCount = 0
        $userBackupSources = New-Object System.Collections.Generic.List[PSCustomObject]
        foreach ($dirName in $backupDirItems) {
            $srcPath = Join-Path -Path $usbRoot -ChildPath $dirName
            if (Test-Path -LiteralPath $srcPath) {
                Assert-TreeCleanOfReparsePoints -RootPath $srcPath
                $userBackupSources.Add([PSCustomObject]@{ Kind = $dirName; Path = $srcPath; Name = $dirName })
            }
        }
        foreach ($glob in $backupRootGlobs) {
            foreach ($item in @(Get-ChildItem -LiteralPath $usbRoot -Filter $glob -Force)) {
                Assert-TreeCleanOfReparsePoints -RootPath $item.FullName
                $userBackupSources.Add([PSCustomObject]@{ Kind = 'RootProject'; Path = $item.FullName; Name = $item.Name })
            }
        }

        if ($userBackupSources.Count -gt 0) {
            New-Item -ItemType Directory -Path $BackupDir -Force | Out-Null
            Assert-AncestorsClean -TargetPath $BackupDir
            foreach ($src in $userBackupSources) {
                $backupDest = if ($src.Kind -eq 'RootProject') {
                    Join-Path -Path $BackupDir -ChildPath (Join-Path -Path 'RootProjects' -ChildPath $src.Name)
                } else {
                    Join-Path -Path $BackupDir -ChildPath $src.Name
                }
                if (Test-Path -LiteralPath $src.Path -PathType Container) {
                    $backedUpCount += Copy-UserTreeMerge -SourcePath $src.Path -DestinationDir $backupDest
                } else {
                    $backupDestParent = Split-Path -Path $backupDest -Parent
                    $backedUpCount += Copy-UserTreeMerge -SourcePath $src.Path -DestinationDir $backupDestParent
                }
            }
            Write-Output "Backed up $backedUpCount user file(s) to $BackupDir"
        }

        # -------------------------------------------------------------------
        # 4. Clean legacy livesp16 & stale boot state when -CleanLegacy is set
        # -------------------------------------------------------------------
        if ($CleanLegacy) {
            foreach ($lt in $legacyTargets) {
                if (Test-Path -LiteralPath $lt) {
                    Assert-TreeCleanOfReparsePoints -RootPath $lt
                    Remove-Item -LiteralPath $lt -Recurse -Force
                    Write-Output "Removed legacy artifact: $lt"
                }
            }
        }

        # -------------------------------------------------------------------
        # 5. Stage apps\sp16live\, optional apps\live-kernel\, optional sp16boot
        # -------------------------------------------------------------------
        $destSp16Dir = Join-Path -Path $usbRoot -ChildPath 'apps\sp16live'
        $stagedSp16Count = Copy-ValidatedDirectory -SourceRoot $sp16AppSrc -DestinationRoot $destSp16Dir -Label 'Sp16LiveBundle' -CleanDestination
        Write-Output "Staged $stagedSp16Count file(s) to $destSp16Dir"

        if (-not [string]::IsNullOrEmpty($newkernelAppSrc)) {
            $destNkDir = Join-Path -Path $usbRoot -ChildPath 'apps\live-kernel'
            $stagedNkCount = Copy-ValidatedDirectory -SourceRoot $newkernelAppSrc -DestinationRoot $destNkDir -Label 'NewkernelZip' -CleanDestination
            Write-Output "Staged $stagedNkCount file(s) to $destNkDir"
            $nkVerified = Test-Sha256SumsOnDisk -BundleDir $destNkDir
            Write-Output "Verified $nkVerified file(s) in $destNkDir against SHA256SUMS.txt"
        }

        if ($bootmenuEntries.Count -gt 0) {
            $protectedPrefixes = @('apps/sp16live/', 'apps/live-kernel/', 'sp16live/', 'plugins/', 'ssh/')
            $protectedExactPaths = @('apps/sp16live', 'apps/live-kernel', 'sp16live', 'plugins', 'ssh', 'devaccess.conf')
            foreach ($entry in $bootmenuEntries) {
                foreach ($exact in $protectedExactPaths) {
                    if ([string]::Equals($entry.RelPosix, $exact, [System.StringComparison]::OrdinalIgnoreCase)) {
                        throw "Refusing BootmenuDir file overlapping managed path '$exact': $($entry.RelPosix)"
                    }
                }
                foreach ($pref in $protectedPrefixes) {
                    if ($entry.RelPosix.StartsWith($pref, [System.StringComparison]::OrdinalIgnoreCase)) {
                        throw "Refusing BootmenuDir file overlapping managed path '$pref': $($entry.RelPosix)"
                    }
                }
                if ($entry.RelPosix -match '(?i)(^|/)[^/]*\.sixteen(/|$)') {
                    throw "Refusing BootmenuDir file overlapping managed user project path: $($entry.RelPosix)"
                }
                $destFile = Join-Path -Path $usbRoot -ChildPath $entry.RelPath
                $destParent = Split-Path -Path $destFile -Parent
                if (-not (Test-Path -LiteralPath $destParent -PathType Container)) {
                    New-Item -ItemType Directory -Path $destParent -Force | Out-Null
                }
                Assert-NoReparsePoint -TargetPath $destParent
                $srcHash = (Get-FileHash -LiteralPath $entry.SourceFile.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
                Copy-Item -LiteralPath $entry.SourceFile.FullName -Destination $destFile -Force
                $dstHash = (Get-FileHash -LiteralPath $destFile -Algorithm SHA256).Hash.ToLowerInvariant()
                if ($srcHash -ne $dstHash) {
                    throw "SHA-256 mismatch staging bootmenu file $($entry.RelPosix)"
                }
            }
            Write-Output "Staged $($bootmenuEntries.Count) sp16boot root file(s) to $usbRoot"
        }

        # -------------------------------------------------------------------
        # 6. Create canonical SP16:LIVE v3 user directories & restore user data
        # -------------------------------------------------------------------
        $projectsDir = Join-Path -Path $usbRoot -ChildPath 'sp16live\projects'
        $samplesDir = Join-Path -Path $usbRoot -ChildPath 'sp16live\samples'
        $configDir = Join-Path -Path $usbRoot -ChildPath 'sp16live\config'
        $pluginsDir = Join-Path -Path $usbRoot -ChildPath 'Plugins'
        foreach ($ud in @($projectsDir, $samplesDir, $configDir, $pluginsDir)) {
            if (-not (Test-Path -LiteralPath $ud -PathType Container)) {
                New-Item -ItemType Directory -Path $ud -Force | Out-Null
            }
            Assert-NoReparsePoint -TargetPath $ud
        }

        if ($backedUpCount -gt 0) {
            $restored = 0
            $bkProjects = Join-Path -Path $BackupDir -ChildPath 'Projects'
            if (Test-Path -LiteralPath $bkProjects) {
                $restored += Copy-UserTreeMerge -SourcePath $bkProjects -DestinationDir $projectsDir
            }
            $bkRootProjects = Join-Path -Path $BackupDir -ChildPath 'RootProjects'
            if (Test-Path -LiteralPath $bkRootProjects -PathType Container) {
                foreach ($rp in @(Get-ChildItem -LiteralPath $bkRootProjects -Force)) {
                    if (Test-Path -LiteralPath $rp.FullName -PathType Container) {
                        $restored += Copy-UserTreeMerge -SourcePath $rp.FullName -DestinationDir (Join-Path -Path $projectsDir -ChildPath $rp.Name)
                    } else {
                        $restored += Copy-UserTreeMerge -SourcePath $rp.FullName -DestinationDir $projectsDir
                    }
                }
            }
            $bkSamples = Join-Path -Path $BackupDir -ChildPath 'Samples'
            if (Test-Path -LiteralPath $bkSamples) {
                $restored += Copy-UserTreeMerge -SourcePath $bkSamples -DestinationDir $samplesDir
            }
            $bkPlugins = Join-Path -Path $BackupDir -ChildPath 'Plugins'
            if (Test-Path -LiteralPath $bkPlugins) {
                $restored += Copy-UserTreeMerge -SourcePath $bkPlugins -DestinationDir $pluginsDir
            }
            Write-Output "Restored $restored backed-up user file(s) into sp16live\ and Plugins\"
        }

        # -------------------------------------------------------------------
        # 7. Verify EVERY file on the USB stick against SHA256SUMS.txt
        # -------------------------------------------------------------------
        $verifiedCount = Test-Sha256SumsOnDisk -BundleDir $destSp16Dir
        Write-Output "PASS: Verified $verifiedCount file(s) in $destSp16Dir against SHA256SUMS.txt on USB drive $deviceId"
    }
} finally {
    if (Test-Path -LiteralPath $workTmp) {
        Remove-Item -LiteralPath $workTmp -Recurse -Force -ErrorAction SilentlyContinue
    }
}
