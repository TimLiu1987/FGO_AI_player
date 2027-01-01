# 打包可公開下載的 Windows 安裝檔：release 打包、檢查、算雜湊。任何一項失敗就結束。
# 執行：powershell -ExecutionPolicy Bypass -File scripts\release.ps1
# 這個檔案要存成 UTF-8 with BOM，否則 Windows PowerShell 5.1 會把中文讀成亂碼。
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
Set-Location $root
$exe = 'target\release\aifgo-desktop.exe'
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }

# 執行檔不可留下這台電腦的路徑。後面的規則優先；參數以 0x1f 分隔，路徑可含空格
$env:CARGO_ENCODED_RUSTFLAGS = @(
    "--remap-path-prefix=$env:USERPROFILE=/home"
    "--remap-path-prefix=$root=/aifgo"
    "--remap-path-prefix=$cargoHome=/cargo"
    # 除錯資訊檔只留檔名，不留完整路徑
    '-Clink-arg=/PDBALTPATH:%_PDB%'
) -join [char]0x1f

# C 函式庫（aws-lc-sys）會把原始檔路徑編進執行檔，而且可能用 8.3 短檔名。cl.exe 會讀取環境變數 CL
$fso = New-Object -ComObject Scripting.FileSystemObject
$private = @(foreach ($p in $env:USERPROFILE, $root, $cargoHome) { $p; $fso.GetFolder($p).ShortPath }) | Select-Object -Unique
$oldCl = $env:CL
$env:CL = (@($oldCl) + @($private | ForEach-Object { "`"/d1trimfile:$_`"" }) | Where-Object { $_ }) -join ' '
# cargo 不會因為 CL 改變而重新編譯，所以先清掉這個套件的舊結果
& cargo clean --release -p aws-lc-sys
if ($LASTEXITCODE -ne 0) { throw '無法清除 aws-lc-sys 的舊編譯結果' }

$version = (Get-Content 'apps\desktop\src-tauri\tauri.conf.json' -Raw -Encoding UTF8 | ConvertFrom-Json).version
$built = "target\release\bundle\nsis\AiFGO_${version}_x64-setup.exe"
if (Test-Path $built) { Remove-Item $built }

Push-Location 'apps\desktop'
try {
    & pnpm.cmd tauri build
    if ($LASTEXITCODE -ne 0) { throw '打包失敗' }
} finally {
    Pop-Location
    Remove-Item Env:CARGO_ENCODED_RUSTFLAGS
    $env:CL = $oldCl
}
if (-not (Test-Path $built)) { throw "找不到安裝檔 $built" }

Write-Host '檢查本機路徑'
# 安裝檔是壓縮過的，所以檢查裡面的執行檔。路徑可能是 UTF-8 或 UTF-16，斜線也可能是另一種
$bytes = [IO.File]::ReadAllBytes((Join-Path $root $exe))
$latin = [Text.Encoding]::GetEncoding(28591)
$text = $latin.GetString($bytes)
foreach ($path in $private) {
    foreach ($form in $path, $path.Replace('\', '/'), $path.Replace('\', '\\')) {
        foreach ($enc in [Text.Encoding]::UTF8, [Text.Encoding]::Unicode) {
            if ($text.IndexOf($latin.GetString($enc.GetBytes($form)), [StringComparison]::OrdinalIgnoreCase) -ge 0) {
                throw "執行檔含有本機路徑：$form"
            }
        }
    }
}

$out = "target\AiFGO-$version-windows-x64-setup.exe"
Copy-Item $built $out -Force
Write-Host "完成：$out"
Write-Host (Get-FileHash $out -Algorithm SHA256).Hash.ToLower()
