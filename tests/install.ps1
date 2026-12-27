# Installs what is in dist, twice, and then a damaged copy. Changes the PATH of whoever runs it,
# and puts it back.
$ErrorActionPreference = 'Stop'
function Check($ok, $what) { if (-not $ok) { throw "failed: $what" }; Write-Host "ok: $what" }
function User-Path { [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames') }
$key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
$before = User-Path
$installer = "$PSScriptRoot\..\install.ps1"
$folder = Join-Path $env:LOCALAPPDATA 'Programs\aheno'
$temp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
New-Item -ItemType Directory $temp | Out-Null
try {
    $key.SetValue('Path', '%USERPROFILE%\bin;C:\Some Tools;', 'ExpandString')
    $env:AHENO_FROM = (Resolve-Path "$PSScriptRoot\..\dist").Path
    # The way people run it: as text.
    Get-Content $installer -Raw | Invoke-Expression
    Check (Test-Path "$folder\aheno.exe") 'it is there'
    Check ((User-Path) -eq "%USERPROFILE%\bin;C:\Some Tools;$folder") 'the PATH has one more folder, and the rest is as it was'
    Check ((aheno version) -like 'aheno *') 'this window knows the command'

    # An update while a job runs.
    $job = Start-Process "$folder\aheno.exe" -ArgumentList 'run', 'ping', '-n', '20', '127.0.0.1' -PassThru -WindowStyle Hidden
    Start-Sleep 2
    Get-Content $installer -Raw | Invoke-Expression
    Check (-not $job.HasExited) 'the job goes on'
    Check ((User-Path) -eq "%USERPROFILE%\bin;C:\Some Tools;$folder") 'the PATH stays the same'
    Check ((aheno version) -like 'aheno *') 'the new one works'
    $job.WaitForExit()

    Copy-Item "$env:AHENO_FROM\*" $temp
    Add-Content "$temp\aheno-windows-x86_64.exe" 'x'
    $env:AHENO_FROM = $temp
    $env:AHENO_DIR = "$temp\bin"
    $said = ''
    try { Get-Content $installer -Raw | Invoke-Expression } catch { $said = "$_" }
    Check ($said -like '*damaged*') 'a damaged download is refused'
    Check (-not (Test-Path "$temp\bin\aheno.exe")) 'and not installed'
} finally {
    $key.SetValue('Path', $before, 'ExpandString')
    $env:AHENO_FROM = $env:AHENO_DIR = $null
    Remove-Item $temp, $folder -Recurse -Force -ErrorAction SilentlyContinue
}
