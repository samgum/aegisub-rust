# Run from the workspace root after an MSVC x64 release build.
$ErrorActionPreference = 'Stop'
$version = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"$').Matches.Groups[1].Value
if (-not $version) { throw 'Missing workspace version' }
$payload = (New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP "Aegisub-Rust-$version")).FullName
New-Item -ItemType Directory -Path dist -Force | Out-Null
Copy-Item -LiteralPath 'target/release/aegisub-rust.exe','target/release/aegisub-cli.exe','LICENSE','README.md','README_CN.md' -Destination $payload
Copy-Item -LiteralPath assets -Recurse -Destination $payload
$portable = "dist/Aegisub-Rust-$version-windows-x64-portable.zip"
Compress-Archive -Path "$payload/*" -DestinationPath $portable
$zip = [IO.Compression.ZipFile]::OpenRead((Resolve-Path $portable).Path)
try {
    $entries = $zip.Entries | ForEach-Object { $_.FullName.Replace('\', '/') }
    foreach ($member in @('aegisub-rust.exe','aegisub-cli.exe','assets/icons/aegisub.ico','assets/fonts/OFL.txt','assets/fonts/NotoSansCJKsc-Regular.otf')) {
        if ($entries -notcontains $member) { throw "Missing portable ZIP member $member" }
    }
} finally {
    $zip.Dispose()
}

$iscc = Get-Command iscc.exe -ErrorAction SilentlyContinue
if (-not $iscc -or -not (Test-Path (Join-Path (Split-Path $iscc.Source) 'Languages\ChineseSimplified.isl'))) {
    $installed = Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'
    if (-not (Test-Path (Join-Path (Split-Path $installed) 'Languages\ChineseSimplified.isl'))) {
        choco upgrade innosetup -y --no-progress
        if ($LASTEXITCODE) { throw 'Inno Setup installation failed' }
    }
    $iscc = Get-Command $installed
}
& $iscc.Source "/DAppVersion=$version" "/DPayload=$payload" "packaging/windows/aegisub.iss"
if ($LASTEXITCODE) { throw 'Inno Setup compilation failed' }

# Smoke-test the actual installer on this disposable GitHub runner.
$installer = (Resolve-Path "dist/Aegisub-Rust-$version-x64-Setup.exe").Path
$installDir = Join-Path $env:RUNNER_TEMP 'Aegisub Rust installed'
$flags = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-')
$argsInstall = $flags + @('/LANG=zh_CN', '/TASKS=associations,desktopicon', ('/DIR="{0}"' -f $installDir))
$setup = Start-Process -FilePath $installer -ArgumentList $argsInstall -Wait -PassThru -WindowStyle Hidden
if ($setup.ExitCode) { throw "Setup exited with $($setup.ExitCode)" }
foreach ($entry in @('aegisub-rust.exe', 'aegisub-cli.exe', 'assets/fonts/NotoSansCJKsc-Regular.otf')) {
    if ((Get-FileHash "$installDir/$entry").Hash -ne (Get-FileHash "$payload/$entry").Hash) {
        throw "Installed file mismatch $entry"
    }
}
& "$installDir/aegisub-cli.exe" --help
if ($LASTEXITCODE) { throw 'Installed CLI failed' }
foreach ($ext in @('ass','ssa','srt','lrc','ttml')) {
    $key = Get-Item -LiteralPath "HKCU:\Software\Classes\.$ext\OpenWithProgids"
    if ($key.GetValueNames() -notcontains 'AegisubRust.Subtitle') { throw "Missing association for .$ext" }
}
$uninstaller = Start-Process -FilePath "$installDir/unins000.exe" -ArgumentList $flags -Wait -PassThru -WindowStyle Hidden
if ($uninstaller.ExitCode -or (Test-Path "$installDir/aegisub-rust.exe") -or (Test-Path 'HKCU:\Software\Classes\AegisubRust.Subtitle')) {
    throw 'Installer removal check failed'
}
