# Runs scripts/install.ps1 against a fake setup program: which release it picks, that it replaces the older
# source install in %LOCALAPPDATA%\Programs\EAK and its PATH entry, that it deletes nothing else, and that
# uninstall cleans up. CI only: it changes this user's EAK install and PATH. Needs Windows PowerShell 5.1.
$ErrorActionPreference = 'Stop'
if ($env:CI -ne 'true') { throw 'test-install.ps1 changes this user''s EAK install and PATH; it runs only in CI' }
$installer = Join-Path $PSScriptRoot 'install.ps1'
$new = Join-Path $env:LOCALAPPDATA 'EAK'
$old = Join-Path $env:LOCALAPPDATA 'Programs\EAK'
$work = Join-Path ([IO.Path]::GetTempPath()) ('eak-test-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $work | Out-Null
$env:EAK_NO_LAUNCH = '1'

function Assert($ok, $what) { if (-not $ok) { throw "FAILED: $what" }; Write-Host "ok: $what" }
function Invoke-Installer { & $installer *>&1 | ForEach-Object { "$_" } }
function Get-PathCount($dir) { @(([string][Environment]::GetEnvironmentVariable('Path', 'User')) -split ';' | Where-Object { $_ -eq $dir }).Count }

# ---- release selection
$env:EAK_RELEASES_FILE = Join-Path $PSScriptRoot 'testdata\releases.json'
$env:EAK_RESOLVE_ONLY = '1'
Assert ((Invoke-Installer) -match 'release: v0\.2\.0-rc\.7,') 'the newest release candidate is picked over an older prebuilt'
$env:EAK_STABLE = '1'
Assert ((Invoke-Installer) -match 'release: v0\.1\.9,') 'EAK_STABLE=1 picks the newest final release'
$env:EAK_STABLE = ''; $env:EAK_RESOLVE_ONLY = ''; $env:EAK_RELEASES_FILE = ''

# ---- a setup program that installs copies of itself, as the NSIS one does with the real programs
Add-Type -OutputType ConsoleApplication -OutputAssembly (Join-Path $work 'eak-windows-x86_64-setup.exe') -TypeDefinition @'
using System; using System.IO; using Microsoft.Win32;
public static class FakeSetup {
  public static int Main(string[] args) {
    string self = System.Reflection.Assembly.GetExecutingAssembly().Location;
    string name = Path.GetFileNameWithoutExtension(self);
    if (args.Length > 0 && args[0] == "--version") { Console.WriteLine(name + " 9.9.9 (test)"); return 0; }
    if (name == "uninstall") return 0;
    string dir = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), "EAK");
    Directory.CreateDirectory(dir);
    foreach (string b in new[] { "eak-desktop", "eak", "eak-mcp", "uninstall" }) File.Copy(self, Path.Combine(dir, b + ".exe"), true);
    using (RegistryKey k = Registry.CurrentUser.CreateSubKey(@"Software\Microsoft\Windows\CurrentVersion\Uninstall\EAK")) {
      k.SetValue("DisplayName", "EAK"); k.SetValue("DisplayVersion", "9.9.9"); k.SetValue("InstallLocation", "\"" + dir + "\"");
    }
    return 0;
  }
}
'@
$sum = (Get-FileHash -Algorithm SHA256 (Join-Path $work 'eak-windows-x86_64-setup.exe')).Hash.ToLower()
Set-Content -Path (Join-Path $work 'SHA256SUMS') -Value "$sum  eak-windows-x86_64-setup.exe" -Encoding ASCII
$env:EAK_ASSET_DIR = $work

# ---- the files of an EAK folder without the source installer's record are not touched; its PATH entry goes
New-Item -ItemType Directory -Force -Path $old | Out-Null
foreach ($f in 'eak-desktop.exe', 'eak.exe', 'eak-mcp.exe', 'notes.txt') { Set-Content (Join-Path $old $f) 'old' }
$shared = Join-Path $work 'shared'   # as a cargo bin folder: an eak.exe among other programs
New-Item -ItemType Directory -Path $shared | Out-Null
foreach ($f in 'eak.exe', 'eak-mcp.exe', 'other.exe') { Set-Content (Join-Path $shared $f) 'x' }
$kept = '%USERPROFILE%\eak-test-kept'
[Environment]::SetEnvironmentVariable('Path', "$old;$shared;$kept;$([Environment]::GetEnvironmentVariable('Path', 'User'))", 'User')
$said = Invoke-Installer
$said
Assert ($LASTEXITCODE -eq 0) 'install succeeds'
Assert (Test-Path (Join-Path $old 'eak-desktop.exe')) 'the files of an unrecorded EAK folder are left alone'
Assert ((Get-PathCount $old) -eq 0) 'its PATH entry is removed'
Assert (@($said -match 'found an older EAK in ').Count -eq 1) 'the installer says so'
Assert ((Get-PathCount $shared) -eq 1) 'a folder shared with other programs stays on PATH'
$raw = (Get-Item 'HKCU:\Environment').GetValue('Path', '', 'DoNotExpandEnvironmentNames') -split ';'
Assert ($raw[0] -eq $new) 'the new folder is first on PATH'
Assert ($raw -contains $kept) 'variables in other entries are kept'

# ---- the recorded source install is replaced; a file it did not write stays
Set-Content (Join-Path $old 'source-install.info') 'commit=abc'
[Environment]::SetEnvironmentVariable('Path', "$([Environment]::GetEnvironmentVariable('Path', 'User'));$old", 'User')
Invoke-Installer
Assert ($LASTEXITCODE -eq 0) 'upgrade succeeds'
Assert (((Get-ChildItem $old).Name -join ' ') -eq 'notes.txt') 'only the files the source installer wrote are removed'
Assert ((Get-PathCount $old) -eq 0) 'the old PATH entry is removed'
Assert ((Get-PathCount $new) -eq 1) 'the new folder is on PATH exactly once'
Assert ((([Environment]::GetEnvironmentVariable('Path', 'User')) -split ';')[0] -eq $new) 'the new folder is still first'
Assert ((& (Join-Path $new 'eak.exe') --version) -eq 'eak 9.9.9 (test)') 'eak on PATH is the new one'

# ---- uninstall
$env:EAK_UNINSTALL = '1'
Invoke-Installer
Assert ($LASTEXITCODE -eq 0) 'uninstall succeeds'
Assert (-not (Test-Path (Join-Path $new 'eak.exe'))) 'the program files are gone'
Assert ((Get-PathCount $new) -eq 0) 'the PATH entry is gone'
Assert (Test-Path (Join-Path $old 'notes.txt')) 'files of others survive'
Remove-Item -Recurse -Force $work, $old -ErrorAction SilentlyContinue
Write-Host 'test-install: ok'
exit 0
