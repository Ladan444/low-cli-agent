# low-cli-agent installer for Windows PowerShell 5.1+ and PowerShell 7+.
# Installs only for the current user; no administrator rights are required.
$ErrorActionPreference = 'Stop'

if (-not $env:LOCALAPPDATA) {
    throw 'LOCALAPPDATA is not set. This installer requires Windows.'
}

$repo = 'Ladan444/low-cli-agent'
$url = "https://github.com/$repo/releases/latest/download/low-cli-agent-win32.zip"
$installDir = Join-Path $env:LOCALAPPDATA 'low-cli-agent'
$tempDir = Join-Path ([System.IO.Path]::GetTempPath()) ('low-cli-agent-' + [guid]::NewGuid().ToString('N'))
$zip = Join-Path $tempDir 'release.zip'
$extractDir = Join-Path $tempDir 'extracted'

try {
    # Windows PowerShell 5.1 may otherwise negotiate an obsolete TLS version.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    New-Item -ItemType Directory -Path $tempDir -Force | Out-Null
    Write-Host 'Загрузка последнего релиза low-cli-agent...'
    Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
    Expand-Archive -LiteralPath $zip -DestinationPath $extractDir -Force

    $exe = Join-Path $extractDir 'low-cli-agent.exe'
    if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
        throw 'В архиве релиза не найден low-cli-agent.exe в корне.'
    }
    New-Item -ItemType Directory -Path $installDir -Force | Out-Null
    Copy-Item -LiteralPath $exe -Destination (Join-Path $installDir 'low-cli-agent.exe') -Force

    $example = Join-Path $extractDir 'config.env.example'
    if (Test-Path -LiteralPath $example -PathType Leaf) {
        Copy-Item -LiteralPath $example -Destination (Join-Path $installDir 'config.env.example') -Force
        $config = Join-Path $installDir 'config.env'
        if (-not (Test-Path -LiteralPath $config)) {
            Copy-Item -LiteralPath $example -Destination $config
        }
    }

    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    if ($null -eq $userPath) { $userPath = '' }
    $existing = @($userPath -split ';' | Where-Object { $_ -ne '' })
    $hasPath = $false
    foreach ($entry in $existing) {
        if ([Environment]::ExpandEnvironmentVariables($entry).TrimEnd('\') -ieq $installDir.TrimEnd('\')) { $hasPath = $true; break }
    }
    if (-not $hasPath) {
        $newPath = if ($userPath.TrimEnd(';')) { $userPath.TrimEnd(';') + ';' + $installDir } else { $installDir }
        [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
    }
    $sessionHasPath = $false
    foreach ($entry in @($env:Path -split ';')) {
        if ([Environment]::ExpandEnvironmentVariables($entry).TrimEnd('\') -ieq $installDir.TrimEnd('\')) { $sessionHasPath = $true; break }
    }
    if (-not $sessionHasPath) { $env:Path = $env:Path.TrimEnd(';') + ';' + $installDir }

    Write-Host ''
    Write-Host "Установлено: $installDir\low-cli-agent.exe"
    Write-Host "Настройте API в файле: $installDir\config.env"
    Write-Host 'Откройте новую консоль и запустите: low-cli-agent'
    Write-Host 'Запускайте агент из папки проекта, с которым хотите работать.'
}
catch {
    Write-Error "Установка не завершена: $($_.Exception.Message). Убедитесь, что опубликован GitHub Release с файлом low-cli-agent-win32.zip."
}
finally {
    if (Test-Path -LiteralPath $tempDir) { Remove-Item -LiteralPath $tempDir -Recurse -Force -ErrorAction SilentlyContinue }
}
