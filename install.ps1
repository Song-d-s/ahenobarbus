# Installs aheno on Windows: one small program, nothing else. No admin rights needed.
# Everything runs from the last line, so half a download does nothing.
function Install-Aheno {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor 3072
    # Our own site is faster. GitHub has the same files, in case the site does not answer.
    $github = 'https://github.com/farilyaz/ahenobarbus/releases/latest/download'
    $places = if ($env:AHENO_FROM) { @($env:AHENO_FROM) } else {
        @('https://www.aheno.xyz/dl', $github)
    }
    $folder = if ($env:AHENO_DIR) { $env:AHENO_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\aheno' }
    $file = 'aheno-windows-x86_64.exe'
    $temp = Join-Path ([IO.Path]::GetTempPath()) ([Guid]::NewGuid())
    New-Item -ItemType Directory $temp | Out-Null
    try {
        Write-Host 'Downloading aheno...'
        $done = $false
        foreach ($from in $places) {
            try {
                foreach ($name in $file, "$file.sha256") {
                    if ($from -like 'http*') { Invoke-WebRequest "$from/$name" -OutFile "$temp\$name" -UseBasicParsing }
                    else { Copy-Item "$from\$name" "$temp\$name" }
                }
                $done = $true
                break
            } catch { }
        }
        if (-not $done) { throw 'could not download it. Nothing was installed.' }
        $wanted = ((Get-Content "$temp\$file.sha256" -Raw).Trim() -split '\s+')[0]
        if ((Get-FileHash "$temp\$file" -Algorithm SHA256).Hash -ne $wanted) { throw 'the download is damaged. Nothing was installed.' }
        $version = & "$temp\$file" version
        if ($LASTEXITCODE -ne 0) { throw 'the program does not start on this computer. Nothing was installed.' }
        New-Item -ItemType Directory $folder -Force | Out-Null
        # Windows does not replace a program that runs, but it lets us rename it.
        $old = "$folder\aheno.old.exe"
        Remove-Item $old -Force -ErrorAction SilentlyContinue
        if (Test-Path "$folder\aheno.exe") { Move-Item "$folder\aheno.exe" $old -Force }
        Copy-Item "$temp\$file" "$folder\aheno.exe"
        Remove-Item $old -Force -ErrorAction SilentlyContinue
        Write-Host "Installed $version in $folder"
        if (-not $env:AHENO_DIR) {
            # Read and written as it is, so entries such as %USERPROFILE%\bin stay what they are.
            $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
            $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
            if (($path -split ';') -notcontains $folder) {
                $key.SetValue('Path', (@($path.TrimEnd(';'), $folder) | Where-Object { $_ }) -join ';', 'ExpandString')
                # Tells the desktop that something changed, so new windows know it.
                [Environment]::SetEnvironmentVariable('AHENO_NOTHING', $null, 'User')
                Write-Host 'Added that folder to your PATH. New terminal windows know the command aheno.'
            }
            $key.Close()
            if (($env:Path -split ';') -notcontains $folder) { $env:Path += ";$folder" }
        }
        if ($from -like '*aheno.xyz*') {
            # GitHub counts how often a file is fetched, and nothing else counts these downloads.
            try { Invoke-WebRequest "$github/from-aheno.xyz.txt" -OutFile "$temp\count" -UseBasicParsing -TimeoutSec 5 } catch { }
        }
        Write-Host 'Start something heavy with: aheno run <command>'
    } finally {
        Remove-Item $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}
Install-Aheno
