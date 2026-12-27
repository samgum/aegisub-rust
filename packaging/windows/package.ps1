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
if (-not $iscc) {
    $installed = Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'
    if (-not (Test-Path $installed)) {
        choco install innosetup -y --no-progress
        if ($LASTEXITCODE) { throw 'Inno Setup installation failed' }
    }
    $iscc = Get-Command $installed
}

# The runner's Inno Setup 6.7.1 omits both official Chinese translations.
# Pin the upstream files and refuse to compile if either checksum changes.
$translations = Join-Path $env:RUNNER_TEMP 'InnoLanguages'
New-Item -ItemType Directory -Path $translations -Force | Out-Null
$revision = 'ca07b477ff65c0688714bd7b8179fbd2630183bf'
$hashes = @{
    ChineseSimplified  = 'e0b0b350e2245f3c5e65586dfe43d574f6e7f06f2261149aba284954b3fc9a8d'
    ChineseTraditional = '368a84923b6af835d89ba36e04d1e6a667b2b6afd25f09f243703b337018f6ab'
}
foreach ($language in $hashes.Keys) {
    $file = Join-Path $translations "$language.isl"
    Invoke-WebRequest -Uri "https://raw.githubusercontent.com/jrsoftware/issrc/$revision/Files/Languages/$language.isl" -OutFile $file -MaximumRetryCount 3
    if ((Get-FileHash $file -Algorithm SHA256).Hash -ne $hashes[$language]) {
        throw "Unexpected Inno Setup translation checksum for $language"
    }
}
& $iscc.Source "/DAppVersion=$version" "/DPayload=$payload" "/DTranslations=$translations" "packaging/windows/aegisub.iss"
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
