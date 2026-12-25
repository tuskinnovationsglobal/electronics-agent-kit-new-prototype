# EAK installer for Windows x64 (PowerShell 5.1+ or 7): downloads the prebuilt NSIS installer from the
# newest GitHub release (release candidates included), verifies SHA-256, installs per-user, registers the app,
# puts eak and eak-mcp first on your PATH, and checks that the app starts. No Rust/Node/build tools needed.
# Replaces the older copy a source install left in %LOCALAPPDATA%\Programs\EAK (and its PATH entry), and takes
# any other older EAK folder off your user PATH without deleting its files.
#
#   irm https://raw.githubusercontent.com/NijoP/electronics-agent-kit-new-prototype/main/scripts/install.ps1 | iex
#   $env:EAK_UNINSTALL=1; irm https://raw.githubusercontent.com/NijoP/electronics-agent-kit-new-prototype/main/scripts/install.ps1 | iex
#
# Environment (all optional): EAK_VERSION=<tag>, EAK_STABLE=1 (only final releases, no release candidates or
#   prebuilts), EAK_UNINSTALL=1, EAK_NO_LAUNCH=1, EAK_REPO=owner/name,
#   EAK_RESOLVE_ONLY=1 (print the release that would be installed, change nothing),
#   EAK_PATH_ONLY=<dir> (only put that folder first on the user PATH, or with EAK_UNINSTALL=1 take it off; the
#   setup program runs this script that way),
#   EAK_ASSET_DIR=<dir> (install from local assets + SHA256SUMS; used by CI),
#   EAK_RELEASES_FILE=<json> (a saved GitHub releases listing instead of the live one; used by CI).
# The installer is UNSIGNED: Windows SmartScreen may warn; the SHA-256 check is the integrity guarantee.
# Never touches your project folders. Log: %LOCALAPPDATA%\EAK-install\install.log
# Sets $LASTEXITCODE (0 ok, 1 failed) instead of calling exit, so it is safe under `| iex`.

function Install-Eak {
  $ErrorActionPreference = 'Stop'
  $ProgressPreference = 'SilentlyContinue'
  try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch { }

  $repo = if ($env:EAK_REPO) { $env:EAK_REPO } else { 'NijoP/electronics-agent-kit-new-prototype' }
  $logDir = Join-Path $env:LOCALAPPDATA 'EAK-install'
  $log = Join-Path $logDir 'install.log'
  New-Item -ItemType Directory -Force -Path $logDir | Out-Null
  $script:step = 0
  function Log($m) { Add-Content -Path $log -Value "$(Get-Date -Format s) $m" }
  function Step($m) { $script:step++; Write-Host "`n==> [$($script:step)] $m" -ForegroundColor Cyan; Log "STEP $m" }
  function Info($m) { Write-Host "    $m"; Log $m }
  function Find-Install {
    $keys = @('HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*')
    foreach ($p in (Get-ItemProperty $keys -ErrorAction SilentlyContinue)) {
      if ($p.DisplayName -eq 'EAK') { return $p }
    }
    return $null
  }
  # The user PATH as written: %VARIABLES% in it are kept, not replaced by their value of today.
  function Get-UserPath {
    $k = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment')
    if (-not $k) { return }
    try { ([string]$k.GetValue('Path', '', 'DoNotExpandEnvironmentNames')) -split ';' | Where-Object { $_ } } finally { $k.Close() }
  }
  function Set-UserPath($parts) {
    $value = $parts -join ';'
    $kind = if ($value.Contains('%')) { 'ExpandString' } else { 'String' }
    $k = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    try { $k.SetValue('Path', $value, $kind) } finally { $k.Close() }
    # Deleting a variable that does not exist changes nothing, and tells running programs to read PATH again.
    [Environment]::SetEnvironmentVariable('EAK_PATH_REFRESH', $null, 'User')
  }
  function Expand-Entry($entry) { [Environment]::ExpandEnvironmentVariables($entry).Trim().Trim('"').TrimEnd('\') }
  function Remove-UserPath($dir) {
    $cur = @(Get-UserPath)
    $new = @($cur | Where-Object { (Expand-Entry $_) -ne $dir.TrimEnd('\') })
    if ($new.Count -ne $cur.Count) { Set-UserPath $new }
  }
  # First, not last: another eak.exe earlier on PATH would otherwise be the one that runs.
  function Set-FirstOnUserPath($dir) {
    $cur = @(Get-UserPath)
    if ($cur.Count -gt 0 -and (Expand-Entry $cur[0]) -eq $dir.TrimEnd('\')) { return }
    Set-UserPath (@($dir) + @($cur | Where-Object { (Expand-Entry $_) -ne $dir.TrimEnd('\') }))
    Info "put $dir first on your user PATH (new terminals find eak and eak-mcp there)"
  }
  # Another folder on PATH with an eak.exe. Its files are never touched. Its user PATH entry is removed only when
  # EAK's programs are the only ones in it, so a folder shared with other tools keeps working.
  function Remove-StaleUserPath($dir) {
    $ours = @('eak.exe', 'eak-mcp.exe', 'eak-desktop.exe', 'uninstall.exe')
    foreach ($entry in @(Get-UserPath)) {
      $at = Expand-Entry $entry
      if (-not $at -or $at -eq $dir.TrimEnd('\') -or -not (Test-Path -LiteralPath "$at\eak.exe")) { continue }
      $programs = @(Get-ChildItem -LiteralPath $at -File -ErrorAction SilentlyContinue | Where-Object { '.exe', '.cmd', '.bat', '.ps1', '.com' -contains $_.Extension })
      $others = @($programs | Where-Object { $ours -notcontains $_.Name })
      if ($others.Count -eq 0 -and @($programs | Where-Object { 'eak-mcp.exe', 'eak-desktop.exe' -contains $_.Name }).Count -gt 0) {
        Remove-UserPath $at
        Info "found an older EAK in $at and removed that folder from your user PATH. Its files are still there; delete the folder if you do not need it."
      } else { Info "another eak.exe is in $at, which also holds other programs; left alone. The new EAK comes first on your user PATH." }
    }
    foreach ($entry in @(([string][Environment]::GetEnvironmentVariable('Path', 'Machine')) -split ';' | Where-Object { $_ })) {
      $at = Expand-Entry $entry
      if ($at -and $at -ne $dir.TrimEnd('\') -and (Test-Path -LiteralPath "$at\eak.exe")) {
        Info "WARNING: $at is on the PATH of all users and holds another eak.exe, which runs instead of this one. Removing that entry needs an administrator."
      }
    }
  }
  # Windows cannot replace or delete a running executable; an AI tool may be holding eak-mcp open.
  function Stop-EakIn($dir) {
    $prefix = $dir.TrimEnd('\') + '\'
    $running = @(Get-Process -Name 'eak-desktop', 'eak', 'eak-mcp' -ErrorAction SilentlyContinue |
      Where-Object { $_.Path -and $_.Path.StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase) })
    if ($running.Count -gt 0) {
      $running | Stop-Process -Force -ErrorAction SilentlyContinue
      $running | Wait-Process -Timeout 15 -ErrorAction SilentlyContinue
    }
  }
  # scripts/install-source.ps1 installs into Programs\EAK and records it in source-install.info. Without that
  # record the folder is not ours; with it, only the files that installer wrote are removed.
  function Remove-SourceInstall($keep) {
    $old = Join-Path $env:LOCALAPPDATA 'Programs\EAK'
    if ($old -eq $keep.TrimEnd('\')) { return }
    $record = Join-Path $old 'source-install.info'
    if (-not (Test-Path $record)) {
      if (Test-Path (Join-Path $old 'eak-desktop.exe')) { Info "files left alone: $old holds another EAK that no EAK installer recorded" }
      return
    }
    Step "Removing the older EAK in $old"
    Remove-UserPath $old
    Stop-EakIn $old
    $files = @('eak-desktop.exe', 'eak-desktop.exe.old', 'eak-desktop.exe.new', 'eak.exe', 'eak-mcp.exe' | ForEach-Object { Join-Path $old $_ })
    foreach ($f in $files) { if (Test-Path $f) { Remove-Item $f -Force -ErrorAction SilentlyContinue } }
    $left = @($files | Where-Object { Test-Path $_ })
    if ($left.Count -gt 0) { Info "could not remove $($left -join ', ') (in use?); run the installer again"; return }
    $lnk = Join-Path ([Environment]::GetFolderPath('Programs')) 'EAK.lnk'   # an install has already repointed it
    if ((Test-Path $lnk) -and (New-Object -ComObject WScript.Shell).CreateShortcut($lnk).TargetPath -eq $files[0]) { Remove-Item $lnk -Force }
    Remove-Item $record -Force
    if (@(Get-ChildItem $old -Force).Count -eq 0) { Remove-Item $old -Force }
    Info 'removed; if an AI tool was connected to it, connect it again in EAK (Settings > AI tools)'
  }

  try {
    Log "=== EAK install $(Get-Date -Format s) ==="
    if ($env:EAK_PATH_ONLY) {
      if ($env:EAK_UNINSTALL -eq '1') { Remove-UserPath $env:EAK_PATH_ONLY }
      elseif ($env:EAK_PATH_BY_SCRIPT -ne '1') { Set-FirstOnUserPath $env:EAK_PATH_ONLY; Remove-StaleUserPath $env:EAK_PATH_ONLY }
      $global:LASTEXITCODE = 0; return
    }
    Step 'Detecting platform'
    if ($PSVersionTable.PSEdition -eq 'Core' -and -not $IsWindows) { throw 'This script is for Windows. On Linux/macOS use scripts/install.sh.' }
    if (-not [Environment]::Is64BitOperatingSystem) { throw '32-bit Windows is not supported (x64 only).' }
    $arch = $env:PROCESSOR_ARCHITECTURE
    if ($arch -eq 'ARM64') { Info 'Windows on ARM64: a native ARM64 package is pending packaging; an x64 package (if published) would run under emulation.' }
    elseif ($arch -ne 'AMD64') { throw "unsupported architecture $arch (x64 only)" }
    Info "Windows x64, PowerShell $($PSVersionTable.PSVersion)"

    if ($env:EAK_UNINSTALL -eq '1') {
      Step 'Uninstalling EAK (your projects and settings are not touched)'
      $app = Find-Install
      $dir = if ($app -and $app.InstallLocation) { $app.InstallLocation.Trim('"') } else { Join-Path $env:LOCALAPPDATA 'EAK' }
      Stop-EakIn $dir
      $un = Join-Path $dir 'uninstall.exe'
      if (Test-Path $un) {
        $p = Start-Process -FilePath $un -ArgumentList '/S', "_?=$dir" -Wait -PassThru
        if ($p.ExitCode -ne 0) { throw "uninstaller exit code $($p.ExitCode)" }
        Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
        # `_?=` makes the uninstaller wait but may leave the Add/Remove entry behind.
        Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' -ErrorAction SilentlyContinue |
          Where-Object { (Get-ItemProperty $_.PSPath).DisplayName -eq 'EAK' } | Remove-Item -Force -ErrorAction SilentlyContinue
      } else { Info "no installation found at $dir" }
      Remove-UserPath $dir
      Remove-SourceInstall $dir
      Info 'EAK removed.'
      $global:LASTEXITCODE = 0; return
    }

    Step 'Checking prerequisites'
    if (-not (Get-Command Get-FileHash -ErrorAction SilentlyContinue)) { throw 'Get-FileHash is missing (PowerShell 4+ required).' }
    Info 'prerequisites present'

    Step 'Resolving release'
    $asset = 'eak-windows-x86_64-setup.exe'
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("eak-install-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Force -Path $tmp | Out-Null
    if ($env:EAK_ASSET_DIR) { $tag = 'local'; $src = $env:EAK_ASSET_DIR; Info "using local assets in $src" }
    else {
      $tag = $env:EAK_VERSION
      if (-not $tag) {
        # The newest published release the release workflow made: vX.Y.Z, vX.Y.Z-rc.N or prebuilt-<date>-<sha>.
        if ($env:EAK_RELEASES_FILE) { $rels = Get-Content -Raw $env:EAK_RELEASES_FILE | ConvertFrom-Json }
        else { $rels = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/releases?per_page=100" -Headers @{ 'User-Agent' = 'eak-installer' } }
        $stable = $env:EAK_STABLE -eq '1'
        $first = @($rels | Where-Object {
            -not $_.draft -and $_.published_at -and (-not $stable -or -not $_.prerelease) -and
            $_.tag_name -match '^(v\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?|prebuilt-\d+-[0-9a-f]+)$'
          } | Sort-Object { [datetime]$_.published_at } -Descending)[0]
        if (-not $first -and $stable) { throw "$repo has no final (non-candidate) release yet; clear EAK_STABLE to install the newest release candidate" }
        if (-not $first) { throw "no prebuilt EAK release exists in $repo yet (the release workflow publishes them from a CI-green commit); install from source instead, see docs/INSTALL.md" }
        $tag = $first.tag_name
      }
      $src = "https://github.com/$repo/releases/download/$tag"
    }
    Info "release: $tag, asset: $asset"
    if ($env:EAK_RESOLVE_ONLY -eq '1') {
      Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
      Info 'EAK_RESOLVE_ONLY=1: nothing was changed'
      $global:LASTEXITCODE = 0; return
    }

    Step 'Downloading and verifying (SHA-256)'
    foreach ($n in @('SHA256SUMS', $asset)) {
      if ($env:EAK_ASSET_DIR) { Copy-Item (Join-Path $src $n) (Join-Path $tmp $n) }
      else { try { Invoke-WebRequest -UseBasicParsing -Uri "$src/$n" -OutFile (Join-Path $tmp $n) -Headers @{ "User-Agent" = "eak-installer" } } catch { throw "release $tag has no artifact named $n (missing: $src/$n). Nothing was installed. See docs/PLATFORM_SUPPORT.md" } }
    }
    $line = Get-Content (Join-Path $tmp 'SHA256SUMS') | Where-Object { $_ -match "\s\*?$([regex]::Escape($asset))$" } | Select-Object -First 1
    if (-not $line) { throw "$asset is not listed in SHA256SUMS" }
    $want = ($line -split '\s+')[0].ToLower()
    $got = (Get-FileHash -Algorithm SHA256 (Join-Path $tmp $asset)).Hash.ToLower()
    if ($got -ne $want) { throw "SHA-256 mismatch for $asset (expected $want, got $got); nothing was installed" }
    Info "sha256 OK: $got"

    Step 'Installing (silent, per-user)'
    $old = Find-Install
    if ($old) { Info "currently installed: EAK $($old.DisplayVersion) (upgrading in place)" }
    Get-Process -Name 'eak-desktop' -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
    Stop-EakIn $(if ($old -and $old.InstallLocation) { $old.InstallLocation.Trim('"') } else { Join-Path $env:LOCALAPPDATA 'EAK' })
    $env:EAK_PATH_BY_SCRIPT = '1'   # this script does the PATH below, where its messages are seen
    try { $p = Start-Process -FilePath (Join-Path $tmp $asset) -ArgumentList '/S' -Wait -PassThru }
    finally { Remove-Item Env:EAK_PATH_BY_SCRIPT -ErrorAction SilentlyContinue }
    if ($p.ExitCode -ne 0) { throw "the installer exited with code $($p.ExitCode)" }
    $app = Find-Install
    $dir = if ($app -and $app.InstallLocation) { $app.InstallLocation.Trim('"') } else { Join-Path $env:LOCALAPPDATA 'EAK' }
    $exe = Join-Path $dir 'eak-desktop.exe'
    if (-not (Test-Path $exe)) { throw "installed, but $exe was not found" }
    Info "installed: $dir (registered in Apps & features as EAK $($app.DisplayVersion))"

    Step 'Refreshing shortcuts and icon cache'
    $sh = New-Object -ComObject WScript.Shell
    $shortcutPaths = @(
      (Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'EAK.lnk'),
      (Join-Path ([Environment]::GetFolderPath('Programs')) 'EAK.lnk')
    )
    foreach ($lnk in $shortcutPaths) {
      if ((Test-Path $lnk) -or ($lnk -like '*Desktop*')) {
        $sc = $sh.CreateShortcut($lnk)
        $sc.TargetPath = $exe
        $sc.WorkingDirectory = $dir
        $sc.IconLocation = "$exe,0"
        $sc.Description = 'EAK - Electronics Agent Kit'
        $sc.Save()
        Info "updated shortcut: $lnk -> $exe,0"
      }
    }
    try {
      Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class EakShellNotify {
  [DllImport("shell32.dll")]
  public static extern void SHChangeNotify(int wEventId, int uFlags, IntPtr dwItem1, IntPtr dwItem2);
}
'@ -ErrorAction SilentlyContinue
      [EakShellNotify]::SHChangeNotify(0x08000000, 0x0000, [IntPtr]::Zero, [IntPtr]::Zero)
      $ie4 = Join-Path $env:SystemRoot 'System32\ie4uinit.exe'
      if (Test-Path $ie4) { Start-Process -FilePath $ie4 -ArgumentList '-show' -WindowStyle Hidden -ErrorAction SilentlyContinue }
      Info 'refreshed Windows Explorer icon cache'
    } catch { }


    if ($env:EAK_NO_LAUNCH -eq '1') { Step 'Skipping launch check' }
    else {
      Step 'Launch check (app must stay up for 6 seconds)'
      $proc = Start-Process -FilePath $exe -PassThru
      Start-Sleep -Seconds 6
      $proc.Refresh()
      if ($proc.HasExited) { throw "EAK exited right after launch (exit code $($proc.ExitCode))" }
      Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
      Info 'EAK started and stayed up'
    }
    Remove-SourceInstall $dir
    $cli = Join-Path $dir 'eak.exe'
    if (Test-Path $cli) {   # releases before v0.2.0-rc.8 do not bundle eak and eak-mcp
      Set-FirstOnUserPath $dir
      Remove-StaleUserPath $dir
      Info "version: $(& $cli --version)"
    }
    Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
    Write-Host "`nEAK $tag installed. Start it from the Start Menu, or run: $exe" -ForegroundColor Green
    Write-Host "Uninstall: `$env:EAK_UNINSTALL=1; irm https://raw.githubusercontent.com/$repo/main/scripts/install.ps1 | iex   (or Settings > Apps > EAK)"
    Write-Host "Log: $log"
    $global:LASTEXITCODE = 0
  } catch {
    Write-Host "`nERROR at step [$($script:step)]: $($_.Exception.Message)" -ForegroundColor Red
    Write-Host "       Log file: $log" -ForegroundColor Red
    Log "ERROR: $($_.Exception.Message)"
    $global:LASTEXITCODE = 1
  }
}

Install-Eak
if ($MyInvocation.MyCommand.Path) { exit $LASTEXITCODE }
