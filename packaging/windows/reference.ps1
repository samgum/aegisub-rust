# Only run on a disposable Actions desktop, using a fresh upstream profile.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true') { throw 'Requires an isolated Actions desktop' }
$tag = 'Aegisub-SGMY-2026-12-21'
$zip = Join-Path $env:RUNNER_TEMP reference.zip
Invoke-WebRequest "https://github.com/samgum/Aegisub/releases/download/$tag/$tag-Windows-Portable.zip" -OutFile $zip
if ((Get-FileHash $zip).Hash -ne '72fc7a32ebeb8489c841d6f77b9ea833251d09499c2cd8d3c65d72b8c17360fe') {
    throw 'Unexpected upstream portable archive'
}
$root = Join-Path $env:RUNNER_TEMP cpp
Expand-Archive $zip $root
$binary = Get-ChildItem -LiteralPath $root -Recurse -Filter 'aegisub*.exe' |
    Where-Object Name -NotMatch 'cli|mcp|portable' | Sort-Object Length -Descending | Select-Object -First 1
if (-not $binary) { throw 'Could not find upstream executable' }
$env:AEGISUB_USER_DIR = (New-Item -ItemType Directory "$root\profile").FullName
$env:AEGISUB_CONFIG = Join-Path $env:AEGISUB_USER_DIR config.json
'{"App":{"Language":"zh_CN","First Start":false,"Auto":{"Check For Updates":false,"Load Linked Files":1}}}' |
    Set-Content $env:AEGISUB_CONFIG -Encoding utf8NoBOM
$sample = Join-Path $root harbour.ass
$content = Get-Content -Raw -LiteralPath assets/samples/harbour.ass -Encoding utf8
$links = @"
[Aegisub Project Garbage]
Video File: ?dummy:25:1200:1280:720:42:86:112:c
Video Position: 38
Video Zoom Percent: 0.5
Audio File: dummy-audio:noise?sr=44100&bd=16&ch=1&ln=2116800

[V4+ Styles]
"@
$content.Replace('[V4+ Styles]', $links) | Set-Content $sample -Encoding utf8BOM
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Runtime.InteropServices;
public class ReferenceWindow {
    private delegate bool EnumCallback(IntPtr hwnd,IntPtr lParam);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumCallback callback,IntPtr param);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr hwnd,out uint pid);
    [DllImport("user32.dll",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h,System.Text.StringBuilder text,int max);
    public static IntPtr Find(uint id) {
        var match=IntPtr.Zero;
        EnumWindows((h,l)=>{
            uint pid;
            GetWindowThreadProcessId(h,out pid);
            if(pid!=id) return true;
            var s=new System.Text.StringBuilder(512);
            GetWindowText(h,s,512);
            if(s.ToString().Contains("harbour.ass")) {match=h;return false;}
            if(s.ToString().Contains("Aegisub")) match=h;
            return true;
        },IntPtr.Zero);
        return match;
    }
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h,IntPtr dc,uint flags);
    [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h,int state);
    [DllImport("user32.dll")] public static extern bool MoveWindow(IntPtr h,int x,int y,int w,int height,bool repaint);
}
"@
New-Item -ItemType Directory reference | Out-Null
$proc = Start-Process -FilePath $binary.FullName -WorkingDirectory $binary.Directory.FullName -ArgumentList @($sample) -PassThru -WindowStyle Hidden
try {
    for ($i=0; $i -lt 60; $i++) {
        Start-Sleep -Milliseconds 500
        $proc.Refresh()
        if ($proc.HasExited) { throw "Exited with $($proc.ExitCode)" }
        $hwnd = [ReferenceWindow]::Find($proc.Id)
        if ($hwnd -ne [IntPtr]::Zero -and $i -gt 10) { break }
    }
    if ($hwnd -eq [IntPtr]::Zero) { throw 'Upstream did not initialize a main window' }
    [void][ReferenceWindow]::ShowWindow($hwnd, 9)
    [void][ReferenceWindow]::MoveWindow($hwnd,0,0,1680,1050,$true)
    Start-Sleep -Seconds 5
    $proc.Refresh()
    Write-Host $proc.MainWindowTitle
    $image = [Drawing.Bitmap]::new(1680,1050)
    $graphics = [Drawing.Graphics]::FromImage($image)
    $dc = $graphics.GetHdc()
    try {if (![ReferenceWindow]::PrintWindow($hwnd,$dc,2)) { throw 'Window capture failed' }}
    finally { $graphics.ReleaseHdc($dc); $graphics.Dispose() }
    $image.Save("$PWD\reference\upstream-351.png", [Drawing.Imaging.ImageFormat]::Png)
    $image.Dispose()
} finally {
    if (!$proc.HasExited) { $proc.Kill() }
}
