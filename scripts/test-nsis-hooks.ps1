# Compiles apps/desktop/src-tauri/windows/hooks.nsh into a tiny setup program and runs it: its folder must come
# first on the user PATH, a stale EAK entry must go while its files stay, and uninstalling must clean up.
# CI only: it changes this user's PATH. The real setup program is built only by release.yml.
$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true') { throw 'test-nsis-hooks.ps1 changes this user''s PATH; it runs only in CI' }
function Assert($ok, $what) { if (-not $ok) { throw "FAILED: $what" }; Write-Host "ok: $what" }
function Get-Entries { @(([string][Environment]::GetEnvironmentVariable('Path', 'User')) -split ';' | Where-Object { $_ }) }

$makensis = Join-Path ${env:ProgramFiles(x86)} 'NSIS\makensis.exe'
if (-not (Test-Path $makensis)) { choco install nsis -y --no-progress | Out-Host }
Assert (Test-Path $makensis) 'makensis is available'

$work = Join-Path ([IO.Path]::GetTempPath()) ('eak-nsis-' + [guid]::NewGuid().ToString('N'))
$dir = Join-Path $work 'new folder'
$stale = Join-Path $work 'stale'
New-Item -ItemType Directory -Path $work, $stale | Out-Null
foreach ($f in 'eak.exe', 'eak-mcp.exe') { Set-Content (Join-Path $stale $f) 'old' }
$hooks = (Resolve-Path (Join-Path $PSScriptRoot '..\apps\desktop\src-tauri\windows\hooks.nsh')).Path
Set-Content -Path (Join-Path $work 'test.nsi') -Encoding ASCII -Value @"
Unicode true
!include "$hooks"
Name "EAK hook test"
OutFile "$work\eak-hook-test.exe"
InstallDir "$dir"
RequestExecutionLevel user
Section
  SetOutPath "`$INSTDIR"
  File "$stale\eak.exe"
  !insertmacro NSIS_HOOK_POSTINSTALL
  WriteUninstaller "`$INSTDIR\uninstall.exe"
SectionEnd
Section "Uninstall"
  !insertmacro NSIS_HOOK_POSTUNINSTALL
SectionEnd
"@
& $makensis /V2 /WX (Join-Path $work 'test.nsi') | Out-Host
Assert ($LASTEXITCODE -eq 0) 'the hooks compile without warnings'

$before = [Environment]::GetEnvironmentVariable('Path', 'User')
[Environment]::SetEnvironmentVariable('Path', "$stale;$before", 'User')
$p = Start-Process (Join-Path $work 'eak-hook-test.exe') '/S' -Wait -PassThru
Assert ($p.ExitCode -eq 0) 'the setup program succeeds'
Assert ((Get-Entries)[0] -eq $dir) 'its folder is first on the user PATH'
Assert (-not ((Get-Entries) -contains $stale)) 'the stale entry is removed'
Assert (Test-Path (Join-Path $stale 'eak.exe')) 'the files of the stale folder stay'
$p = Start-Process (Join-Path $dir 'uninstall.exe') "/S _?=$dir" -Wait -PassThru
Assert ($p.ExitCode -eq 0) 'the uninstaller succeeds'
Assert (-not ((Get-Entries) -contains $dir)) 'uninstalling removes the entry'
[Environment]::SetEnvironmentVariable('Path', $before, 'User')
Remove-Item -Recurse -Force $work -ErrorAction SilentlyContinue
Write-Host 'test-nsis-hooks: ok'
exit 0
