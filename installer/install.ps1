# Installs z3d, the Z3D game engine's command, on a Windows PC. In PowerShell:
#
#   irm https://github.com/ig-shadow-walker/Z3D-Engine/releases/latest/download/install.ps1 | iex
#
# It downloads z3d for this PC into %USERPROFILE%\.z3d\bin, checks it against the release's
# checksums, adds that folder to your user PATH, and runs `z3d setup`, which installs the
# engine, z3d's own Rust and what building games on this PC needs (no Visual Studio).
#
# Settings (environment variables):
#   Z3D_VERSION       install this version (such as 0.2.0) instead of the newest
#   Z3D_HOME          install into this folder instead of %USERPROFILE%\.z3d
#   Z3D_NO_SETUP=1    don't run `z3d setup`
#   Z3D_PACKS         packs to download during setup, such as "pulse,sparks" (otherwise
#                     `z3d setup` lists the packs and asks; games can add packs any time)
#   Z3D_NO_PATH=1     don't change your PATH
#   Z3D_RELEASES_URL  download from here instead of GitHub (for testing a release)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'  # Much faster downloads in Windows PowerShell.

$releases = if ($env:Z3D_RELEASES_URL) { $env:Z3D_RELEASES_URL } else { 'https://github.com/ig-shadow-walker/Z3D-Engine/releases' }
$base = if ($env:Z3D_VERSION) { "$releases/download/v$($env:Z3D_VERSION.TrimStart('v'))" } else { "$releases/latest/download" }
$z3dHome = if ($env:Z3D_HOME) { $env:Z3D_HOME } else { Join-Path $env:USERPROFILE '.z3d' }
$bin = Join-Path $z3dHome 'bin'

# The PC's own processor, even from 32-bit PowerShell.
$processor = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
$arch = switch ($processor) {
    'AMD64' { 'x86_64' }
    'ARM64' { 'aarch64' }
    default { throw "z3d doesn't run on $processor PCs yet." }
}
$archive = "z3d-windows-$arch.zip"

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("z3d-install-" + [System.Guid]::NewGuid())
New-Item -ItemType Directory -Path $tmp | Out-Null
try {
    Write-Host "Downloading z3d for Windows ($arch)..."
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile (Join-Path $tmp 'SHA256SUMS')
    Invoke-WebRequest -UseBasicParsing -Uri "$base/$archive" -OutFile (Join-Path $tmp $archive)
    $expected = (Get-Content (Join-Path $tmp 'SHA256SUMS') |
        ForEach-Object { $parts = $_ -split '\s+'; if ($parts[1] -eq $archive) { $parts[0] } } |
        Select-Object -First 1)
    if (-not $expected) { throw "The release has no checksum for $archive." }
    $actual = (Get-FileHash -Algorithm SHA256 (Join-Path $tmp $archive)).Hash
    if ($actual -ne $expected) { throw 'The download does not match its checksum; try again.' }

    Expand-Archive -Force -Path (Join-Path $tmp $archive) -DestinationPath (Join-Path $tmp 'unpacked')
    New-Item -ItemType Directory -Force -Path $bin | Out-Null
    $program = Join-Path $bin 'z3d.exe'
    # A running z3d can't be overwritten, but it can be renamed.
    if (Test-Path $program) {
        Remove-Item -Force -ErrorAction SilentlyContinue "$program.old.exe"
        Rename-Item -Force $program "z3d.old.exe"
    }
    Move-Item -Force (Join-Path $tmp 'unpacked\z3d.exe') $program
    Write-Host "Installed $(& $program --version) into $bin"
} finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $tmp
}

if (-not $env:Z3D_NO_PATH) {
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $entries = if ($userPath) { $userPath -split ';' } else { @() }
    if ($entries -notcontains $bin) {
        [Environment]::SetEnvironmentVariable('Path', (@($bin) + $entries | Where-Object { $_ }) -join ';', 'User')
        Write-Host "Added $bin to your PATH"
    }
    if (($env:Path -split ';') -notcontains $bin) { $env:Path = "$bin;$env:Path" }
}

if (-not $env:Z3D_NO_SETUP) {
    Write-Host ''
    & (Join-Path $bin 'z3d.exe') setup
    if ($LASTEXITCODE -ne 0) { Write-Host "Setup didn't finish; run ``z3d setup`` again to continue." }
}

Write-Host ''
Write-Host 'z3d is ready. In a new terminal:'
Write-Host '  z3d new my-game'
Write-Host '  cd my-game'
Write-Host '  z3d run'
