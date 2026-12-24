# wrat installer for Windows: downloads the latest release, checks it against
# the release's SHA256SUMS, puts wrat.exe in %LOCALAPPDATA%\Programs\wrat, adds
# that folder to your PATH and runs the guided setup. Needs no administrator.
# A download whose checksum does not match is never installed.
#
#   irm https://raw.githubusercontent.com/egesecgin/wrat/main/install.ps1 | iex
#
# WRAT_REPO=you/wrat, WRAT_BIN_DIR=<folder> and WRAT_NO_SETUP=1 change what it
# does. Afterwards `wrat update` keeps it current.

# In a function, so a script cut off halfway through the download runs nothing.
# It throws and never exits: under `iex` that would close your shell.
function Install-Wrat {
    $ErrorActionPreference = 'Stop'
    # The progress bar makes Windows PowerShell download many times slower.
    $ProgressPreference = 'SilentlyContinue'
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    function Say($text) { Write-Host "> $text" }

    $repo = if ($env:WRAT_REPO) { $env:WRAT_REPO } else { 'egesecgin/wrat' }
    $dir = if ($env:WRAT_BIN_DIR) { $env:WRAT_BIN_DIR }
           else { Join-Path $env:LOCALAPPDATA 'Programs\wrat' }

    # A 32-bit PowerShell on 64-bit Windows names the real one separately.
    $arch = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 }
            else { $env:PROCESSOR_ARCHITECTURE }
    $source = "cargo install --git https://github.com/$repo wrat"
    if ($arch -ne 'AMD64') {
        throw "there is no wrat build for Windows on $arch. With Rust, CMake and a C++ compiler: $source"
    }

    $base = "https://github.com/$repo/releases/latest/download"
    $file = 'wrat-x86_64-pc-windows-msvc.zip'
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('wrat-install-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        $zip = Join-Path $tmp $file
        $sums = Join-Path $tmp 'SHA256SUMS'
        Say "downloading $base/$file"
        try {
            Invoke-WebRequest -UseBasicParsing -Uri "$base/$file" -OutFile $zip
        } catch {
            throw "could not download $file ($($_.Exception.Message)). With Rust, CMake and a C++ compiler: $source"
        }
        try {
            Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sums
        } catch {
            throw 'the release has no SHA256SUMS to check the download against'
        }
        $want = $null
        foreach ($line in Get-Content -LiteralPath $sums) {
            $hash, $name = $line.Trim() -split '\s+\*?', 2
            if ($name -eq $file) { $want = $hash }
        }
        if (-not $want) { throw "SHA256SUMS does not list $file" }
        $got = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash
        if ($want -ne $got) { throw "checksum mismatch for ${file}: expected $want, got $got" }
        Say 'checksum matches'

        $out = Join-Path $tmp 'x'
        Expand-Archive -LiteralPath $zip -DestinationPath $out
        $new = Join-Path $out 'wrat.exe'
        if (-not (Test-Path -LiteralPath $new -PathType Leaf)) { throw 'the archive holds no wrat.exe' }

        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        $exe = Join-Path $dir 'wrat.exe'
        $aside = $null
        if (Test-Path -LiteralPath $exe) {
            # A running program can be renamed but not replaced. wrat deletes
            # files with this name the next time it starts.
            $aside = "$exe.$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds()).replaced"
            Move-Item -LiteralPath $exe -Destination $aside
        }
        try {
            Move-Item -LiteralPath $new -Destination $exe
        } catch {
            if ($aside) { Move-Item -LiteralPath $aside -Destination $exe }
            throw
        }
        if ($aside) { Remove-Item -LiteralPath $aside -ErrorAction SilentlyContinue }
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }
    Say "installed $exe"

    # Your PATH, read unexpanded: written back expanded, entries such as
    # %USERPROFILE%\bin would be frozen to what they mean today.
    $key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
    try {
        $path = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
        $have = $path -split ';' | ForEach-Object {
            [Environment]::ExpandEnvironmentVariables($_).TrimEnd('\')
        }
        if ($have -notcontains $dir.TrimEnd('\')) {
            $joined = if ($path) { $path.TrimEnd(';') + ';' + $dir } else { $dir }
            $key.SetValue('Path', $joined, 'ExpandString')
            # Setting any variable this way tells running programs to look again.
            [Environment]::SetEnvironmentVariable('WRAT_INSTALL', '1', 'User')
            [Environment]::SetEnvironmentVariable('WRAT_INSTALL', $null, 'User')
            Say "added $dir to your PATH; terminals opened from now on have it"
        }
    } finally {
        $key.Close()
    }
    if (($env:Path -split ';') -notcontains $dir) { $env:Path = "$env:Path;$dir" }

    if ($env:WRAT_NO_SETUP) { return }
    Say 'starting guided setup'
    & $exe setup
}

Install-Wrat
