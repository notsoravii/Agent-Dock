# Install a released AgentDock binary on Windows.
#
#   $env:AGENTDOCK_REPO = 'owner/name'; .\install.ps1
#
# AGENTDOCK_REPO     the GitHub repository to download from (required)
# AGENTDOCK_VERSION  a release tag such as v0.1.0 (default: the latest)
# AGENTDOCK_BIN_DIR  where to install (default: %LOCALAPPDATA%\Programs\agentdock)

& {
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # the progress bar slows downloads down a lot

    $repo = $env:AGENTDOCK_REPO
    $version = if ($env:AGENTDOCK_VERSION) { $env:AGENTDOCK_VERSION } else { 'latest' }
    $binDir = if ($env:AGENTDOCK_BIN_DIR) { $env:AGENTDOCK_BIN_DIR } else { Join-Path $env:LOCALAPPDATA 'Programs\agentdock' }

    if ($repo -notmatch '\A[A-Za-z0-9._-]+/[A-Za-z0-9._-]+\z') {
        throw 'Set AGENTDOCK_REPO to the GitHub repository to install from, as owner/name.'
    }
    if ($version -notmatch '\A[A-Za-z0-9._+-]+\z') { throw 'AGENTDOCK_VERSION must be a release tag such as v0.1.0.' }
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'There is no build for 32-bit Windows.' }
    $from = if ($version -eq 'latest') { "https://github.com/$repo/releases/latest/download" } else { "https://github.com/$repo/releases/download/$version" }
    # Also runs on Windows on ARM, which emulates x86_64.
    $name = 'agentdock-x86_64-pc-windows-msvc'

    # Windows PowerShell 5.1 may still default to older protocols.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    $temp = Join-Path ([IO.Path]::GetTempPath()) ('agentdock-' + [Guid]::NewGuid())
    New-Item -ItemType Directory -Path $temp | Out-Null
    try {
        Write-Host "Downloading $name ($version) from $repo"
        foreach ($file in 'SHA256SUMS', "$name.zip") {
            Invoke-WebRequest -UseBasicParsing -Uri "$from/$file" -OutFile (Join-Path $temp $file)
        }

        $line = Get-Content (Join-Path $temp 'SHA256SUMS') | Where-Object { ($_ -split '\s+\*?')[1] -eq "$name.zip" }
        if (-not $line) { throw "The release has no checksum for $name.zip." }
        $expected = (@($line)[0] -split '\s+')[0]
        $actual = (Get-FileHash -Algorithm SHA256 (Join-Path $temp "$name.zip")).Hash
        if ($actual -ne $expected) { throw "The checksum of $name.zip does not match; nothing was installed." }

        Expand-Archive -Path (Join-Path $temp "$name.zip") -DestinationPath $temp
        $new = Join-Path $temp "$name\agentdock.exe"
        $found = & $new --version
        if ($LASTEXITCODE -ne 0) { throw 'The binary does not run on this system; build from source instead.' }

        New-Item -ItemType Directory -Force -Path $binDir | Out-Null
        $target = Join-Path $binDir 'agentdock.exe'
        try { Copy-Item -Force $new $target } catch { throw "Cannot write $target. Close AgentDock if it is running. ($_)" }
        Write-Host "Installed $found to $target"
        if (($env:PATH -split ';') -notcontains $binDir) {
            Write-Host "Add $binDir to your PATH to run it as ``agentdock``."
        }
    } finally {
        Remove-Item -Recurse -Force $temp
    }
}
