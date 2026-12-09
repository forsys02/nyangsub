param(
    [switch]$NoLaunch
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

Write-Host "==> [1/4] 냥자막 릴리스 빌드 중 (npm run tauri build --no-bundle)..." -ForegroundColor Cyan
npm run tauri -- build --no-bundle
if ($LASTEXITCODE -ne 0) {
    throw "Tauri 릴리스 빌드 실패 (exit code: $LASTEXITCODE)"
}

$srcExe = Join-Path $root "src-tauri\target\release\nyangsub.exe"
$dstExe = Join-Path $root "nyangsub.exe"
if (-not (Test-Path $srcExe)) {
    throw "빌드 결과물 없음: $srcExe"
}

Write-Host "==> [2/4] 실행 중인 nyangsub.exe 종료..." -ForegroundColor Yellow
$procs = Get-Process -Name "nyangsub" -ErrorAction SilentlyContinue
if ($procs) {
    $procs | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 800
}

Write-Host "==> [3/4] 최신 릴리스 복사: $dstExe" -ForegroundColor Green
Copy-Item -Path $srcExe -Destination $dstExe -Force

$ver = (Get-Item $dstExe).VersionInfo.ProductVersion
Write-Host "    완료! 버전: v$ver / 크기: $((Get-Item $dstExe).Length) bytes" -ForegroundColor Green

if (-not $NoLaunch) {
    Write-Host "==> [4/4] 최신 버전 실행 중..." -ForegroundColor Cyan
    Start-Process -FilePath $dstExe -WorkingDirectory $root
}
