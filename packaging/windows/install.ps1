$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
Add-Type -AssemblyName System.Net.Http

function Get-GranaArchive {
    param([string]$Uri, [string]$Path)
    $client = New-Object System.Net.Http.HttpClient
    $response = $client.GetAsync($Uri, [System.Net.Http.HttpCompletionOption]::ResponseHeadersRead).GetAwaiter().GetResult()
    [void]$response.EnsureSuccessStatusCode()
    $total = $response.Content.Headers.ContentLength
    $stream = $response.Content.ReadAsStreamAsync().GetAwaiter().GetResult()
    $file = [System.IO.File]::Create($Path)
    try {
        $buffer = New-Object byte[] 65536
        $received = [long]0
        $reported = -1
        $shown = $false
        while (($count = $stream.Read($buffer, 0, $buffer.Length)) -gt 0) {
            $file.Write($buffer, 0, $count)
            $received += $count
            if ($total) {
                $percent = [int](($received * 100) / $total)
                if ($percent -ne $reported) {
                    $status = '        {0:F1} / {1:F1} MB ({2,3}%)' -f ($received / 1MB), ($total / 1MB), $percent
                    Write-Host -NoNewline ("`r" + $status)
                    $reported = $percent
                    $shown = $true
                }
            } elseif ($received - $reported -ge 1MB) {
                Write-Host -NoNewline ("`r" + ('        {0:F1} MB' -f ($received / 1MB)))
                $reported = $received
                $shown = $true
            }
        }
        if ($shown) {
            Write-Host ''
        }
    }
    finally {
        $file.Close()
        $stream.Close()
        $response.Dispose()
        $client.Dispose()
    }
}

if (-not [Environment]::Is64BitOperatingSystem) {
    throw 'grana requires 64-bit Windows'
}

Write-Host ''
Write-Host 'grana installer'
Write-Host ''
Write-Host '  [1/5] Resolving latest release'
$response = Invoke-WebRequest -UseBasicParsing -Uri 'https://github.com/formetaohy/Grana/releases/latest' -Headers @{ 'User-Agent' = 'grana-install' }
$final = $null
if ($response.BaseResponse.ResponseUri) {
    $final = $response.BaseResponse.ResponseUri.AbsoluteUri
}
elseif ($response.BaseResponse.RequestMessage) {
    $final = $response.BaseResponse.RequestMessage.RequestUri.AbsoluteUri
}
if (-not $final -or $final -notmatch '/tag/([^/]+)$') {
    throw 'cannot resolve latest release'
}
$tag = $Matches[1]
$version = $tag -replace '^v', ''
$archive = "grana-$version-windows-x64.tar.gz"
$base = "https://github.com/formetaohy/Grana/releases/download/$tag"
$temporary = Join-Path $env:TEMP ('grana-install-' + [Guid]::NewGuid().ToString('N'))
Write-Host "        v$version (windows-x64)"

try {
    New-Item -ItemType Directory -Force $temporary | Out-Null
    $archivePath = Join-Path $temporary $archive
    $sumsPath = Join-Path $temporary 'SHA256SUMS'
    Write-Host "  [2/5] Downloading $archive"
    Get-GranaArchive -Uri "$base/$archive" -Path $archivePath
    Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sumsPath

    Write-Host '  [3/5] Verifying checksum'
    $line = Get-Content $sumsPath | Where-Object { $_ -match ('\s+\*?' + [regex]::Escape($archive) + '\s*$') } | Select-Object -First 1
    if (-not $line) {
        throw "checksum missing for $archive"
    }
    $expected = ($line -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash -Algorithm SHA256 -Path $archivePath).Hash.ToLowerInvariant()
    if ($expected -ne $actual) {
        throw "checksum mismatch for $archive"
    }

    $unpack = Join-Path $temporary 'unpack'
    New-Item -ItemType Directory -Force $unpack | Out-Null
    & tar.exe -xzf $archivePath -C $unpack
    if ($LASTEXITCODE -ne 0) {
        throw "cannot extract $archive"
    }

    $files = @('grana.exe')
    $installDir = Join-Path $env:LOCALAPPDATA 'Grana'
    Write-Host "  [4/5] Installing to $installDir"
    New-Item -ItemType Directory -Force $installDir | Out-Null
    foreach ($file in $files) {
        $source = Join-Path $unpack $file
        if (-not (Test-Path -PathType Leaf $source)) {
            throw "archive is missing $file"
        }
        $old = Join-Path $installDir "$file.old"
        Remove-Item -Force -ErrorAction SilentlyContinue $old
        Copy-Item -Force $source (Join-Path $installDir $file)
    }

    Write-Host '  [5/5] Configuring PATH'
    $normalized = $installDir.TrimEnd('\')
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $entries = @()
    if ($userPath) {
        $entries = @($userPath -split ';' | Where-Object { $_ -ne '' })
    }
    $present = $false
    foreach ($entry in $entries) {
        if ($entry.TrimEnd('\') -ieq $normalized) {
            $present = $true
            break
        }
    }
    if (-not $present) {
        $entries += $installDir
        [Environment]::SetEnvironmentVariable('Path', ($entries -join ';'), 'User')
    }
    $processPresent = $false
    foreach ($entry in ($env:Path -split ';')) {
        if ($entry.TrimEnd('\') -ieq $normalized) {
            $processPresent = $true
            break
        }
    }
    if (-not $processPresent) {
        $env:Path = "$installDir;$env:Path"
    }
    Write-Host ''
    Write-Host "Installed grana $version at $(Join-Path $installDir 'grana.exe')"
}
finally {
    Remove-Item -Recurse -Force -ErrorAction SilentlyContinue $temporary
}
