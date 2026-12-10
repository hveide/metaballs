# Metaballs live wallpaper: install or update.
#
#   irm https://raw.githubusercontent.com/hveide/metaballs/main/install.ps1 | iex
#
# Installs for the current user only and needs no administrator rights.
# Running it again updates to the latest release and keeps your settings.
# To remove it: Settings > Apps > Installed apps > Metaballs.

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue'   # the progress bar makes downloads very slow
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    # METABALLS_INSTALL_BASE points at another folder of builds, for testing.
    $base = if ($env:METABALLS_INSTALL_BASE) { $env:METABALLS_INSTALL_BASE } else { 'https://github.com/hveide/metaballs/releases/latest/download' }
    $dir = Join-Path $env:LOCALAPPDATA 'Programs\Metaballs'
    $exe = Join-Path $dir 'metaballs.exe'
    $new = Join-Path $dir 'metaballs-new.exe'
    $sum = Join-Path $dir 'metaballs-new.sha256'

    # Starts the program and waits for that one process only (it starts others that keep running).
    function Invoke-Metaballs($file, $argument) {
        $p = Start-Process $file -ArgumentList $argument -PassThru
        $null = $p.Handle
        $p.WaitForExit()
        $p.ExitCode
    }

    try {
        if ([Environment]::OSVersion.Version.Major -lt 10 -or -not [Environment]::Is64BitOperatingSystem) {
            throw 'Metaballs needs 64-bit Windows 10 or 11.'
        }
        $old = if (Test-Path $exe) { (Get-Item $exe).VersionInfo.ProductVersion } else { $null }

        Write-Host 'Metaballs: downloading...'
        New-Item -ItemType Directory -Force $dir | Out-Null
        Invoke-WebRequest -UseBasicParsing "$base/metaballs.exe" -OutFile $new
        Invoke-WebRequest -UseBasicParsing "$base/metaballs.exe.sha256" -OutFile $sum
        $want = ((Get-Content $sum -Raw).Trim() -split '\s+')[0]
        # .NET directly: Get-FileHash is a script function, which a locked-down PowerShell may refuse to load.
        $sha = [Security.Cryptography.SHA256]::Create()
        $got = [BitConverter]::ToString($sha.ComputeHash([IO.File]::ReadAllBytes($new))) -replace '-'
        $sha.Dispose()
        Remove-Item $sum
        if ($got -ne $want) { throw 'The download is damaged (checksum does not match). Please try again.' }

        # Stop the running wallpaper, then anything else still using the old file
        # (an open settings window).
        $null = Invoke-Metaballs $new 'quit'
        $running = { Get-Process metaballs -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } }
        for ($i = 0; $i -lt 12 -and (& $running); $i++) { Start-Sleep -Milliseconds 250 }
        & $running | Stop-Process -Force
        for ($i = 0; ; $i++) {
            try { Move-Item -Force $new $exe; break }
            catch { if ($i -ge 10) { throw 'Could not replace the old version. Close Metaballs and try again.' }; Start-Sleep -Milliseconds 300 }
        }

        $shell = New-Object -ComObject WScript.Shell
        $link = $shell.CreateShortcut((Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\Metaballs.lnk'))
        $link.TargetPath = $exe
        $link.Arguments = 'open'
        $link.WorkingDirectory = $dir
        $link.Description = 'Metaballs live wallpaper'
        $link.Save()

        # Registers it with Windows (start at sign-in, uninstall entry) and starts it.
        $code = Invoke-Metaballs $exe 'install'
        if ($code -ne 0) { throw "Setup did not finish (code $code)." }

        $version = (Get-Item $exe).VersionInfo.ProductVersion
        if (-not $old) { Write-Host "Metaballs $version is installed and running." -ForegroundColor Green }
        elseif ($old -eq $version) { Write-Host "Metaballs $version was reinstalled." -ForegroundColor Green }
        else { Write-Host "Metaballs was updated from $old to $version." -ForegroundColor Green }
        Write-Host 'Settings: open Metaballs from the Start menu, or right-click its icon next to the clock.'
        Write-Host 'To remove it: Settings > Apps > Installed apps > Metaballs.'
    }
    catch {
        Remove-Item $new, $sum -ErrorAction SilentlyContinue
        Write-Host "Metaballs was not installed: $($_.Exception.Message)" -ForegroundColor Red
    }
}
