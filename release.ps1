param(
    [ValidateSet("patch", "minor", "major", "none")]
    [string]$Bump = "patch",
    [string]$Version = "",
    [switch]$NoLaunch,
    [switch]$NoGit,
    [switch]$NoBuild,
    [switch]$DryRun
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Read-Utf8([string]$Path) {
    return [System.IO.File]::ReadAllText($Path, [System.Text.Encoding]::UTF8)
}

function Write-Utf8NoBom([string]$Path, [string]$Content) {
    [System.IO.File]::WriteAllText($Path, $Content, $utf8NoBom)
}

function Replace-FirstRegex([string]$Text, [string]$Pattern, [string]$Replacement, [string]$Label) {
    $rx = [regex]$Pattern
    if (-not $rx.IsMatch($Text)) {
        throw "버전 패턴을 찾을 수 없습니다: $Label"
    }
    return $rx.Replace($Text, $Replacement, 1)
}

$pkgPath = Join-Path $root "package.json"
$tauriConfPath = Join-Path $root "src-tauri\tauri.conf.json"
$cargoTomlPath = Join-Path $root "src-tauri\Cargo.toml"
$pkgLockPath = Join-Path $root "package-lock.json"

$pkgJson = Read-Utf8 $pkgPath | ConvertFrom-Json
$currentVersion = [string]$pkgJson.version
if ($currentVersion -notmatch '^(\d+)\.(\d+)\.(\d+)$') {
    throw "현재 package.json 버전 형식이 올바르지 않습니다: $currentVersion"
}

$major = [int]$Matches[1]
$minor = [int]$Matches[2]
$patch = [int]$Matches[3]

if ($Version) {
    if ($Version -notmatch '^\d+\.\d+\.\d+$') {
        throw "지정한 버전 형식이 올바르지 않습니다 (예: 0.6.2): $Version"
    }
    $newVersion = $Version
}
else {
    switch ($Bump) {
        "major" { $newVersion = "$($major + 1).0.0" }
        "minor" { $newVersion = "$major.$($minor + 1).0" }
        "patch" { $newVersion = "$major.$minor.$($patch + 1)" }
        "none"  { $newVersion = $currentVersion }
    }
}

Write-Host "==> [1/6] 버전 동기화: v$currentVersion -> v$newVersion" -ForegroundColor Cyan

if (-not $DryRun) {
    $pkgText = Read-Utf8 $pkgPath
    $pkgText = Replace-FirstRegex $pkgText '("version"\s*:\s*")([^"]+)(")' "`${1}$newVersion`${3}" "package.json"
    Write-Utf8NoBom $pkgPath $pkgText

    $tauriText = Read-Utf8 $tauriConfPath
    $tauriText = Replace-FirstRegex $tauriText '("version"\s*:\s*")([^"]+)(")' "`${1}$newVersion`${3}" "src-tauri/tauri.conf.json"
    Write-Utf8NoBom $tauriConfPath $tauriText

    $cargoText = Read-Utf8 $cargoTomlPath
    $cargoText = Replace-FirstRegex $cargoText '(?m)^(version\s*=\s*")([^"]+)(")' "`${1}$newVersion`${3}" "src-tauri/Cargo.toml"
    Write-Utf8NoBom $cargoTomlPath $cargoText

    if (Test-Path $pkgLockPath) {
        $lockText = Read-Utf8 $pkgLockPath
        $rxLock = [regex]'(?s)^(\{\s*"name"\s*:\s*"nyangsub",\s*"version"\s*:\s*")([^"]+)(")'
        if ($rxLock.IsMatch($lockText)) {
            $lockText = $rxLock.Replace($lockText, "`${1}$newVersion`${3}", 1)
            $rxRootPkg = [regex]'(?s)("" \s*:\s*\{\s*"name"\s*:\s*"nyangsub",\s*"version"\s*:\s*")([^"]+)(")'
            if ($rxRootPkg.IsMatch($lockText)) {
                $lockText = $rxRootPkg.Replace($lockText, "`${1}$newVersion`${3}", 1)
            }
            Write-Utf8NoBom $pkgLockPath $lockText
        }
    }
    Write-Host "    동기화 완료: package.json, tauri.conf.json, Cargo.toml (App.tsx는 package.json 자동 참조)" -ForegroundColor DarkGray
}
else {
    Write-Host "    [DryRun] 파일 수정 및 빌드/커밋을 건너뜁니다." -ForegroundColor Yellow
    exit 0
}

Write-Host "==> [2/6] TypeScript 타입 검사 (npx tsc --noEmit)..." -ForegroundColor Cyan
npx tsc --noEmit
if ($LASTEXITCODE -ne 0) {
    throw "TypeScript 타입 검사 실패 (exit code: $LASTEXITCODE)"
}

if ($NoBuild) {
    Write-Host "==> -NoBuild 지정으로 빌드 및 Git 커밋 단계를 건너뜁니다." -ForegroundColor Yellow
    exit 0
}

Write-Host "==> [3/6] 냥자막 릴리스 빌드 중 (npm run tauri -- build --no-bundle)..." -ForegroundColor Cyan
npm run tauri -- build --no-bundle
if ($LASTEXITCODE -ne 0) {
    throw "Tauri 릴리스 빌드 실패 (exit code: $LASTEXITCODE)"
}

$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "src-tauri\target" }
$srcExe = Join-Path $targetDir "release\nyangsub.exe"
$dstExe = Join-Path $root "nyangsub.exe"
if (-not (Test-Path $srcExe)) {
    throw "빌드 결과물 없음: $srcExe"
}

Write-Host "==> [4/6] 실행 중인 nyangsub.exe 종료 및 최신 릴리스 복사..." -ForegroundColor Yellow
$procs = Get-Process -Name "nyangsub" -ErrorAction SilentlyContinue
if ($procs) {
    $procs | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 800
}

Copy-Item -Path $srcExe -Destination $dstExe -Force
$ver = (Get-Item $dstExe).VersionInfo.ProductVersion
Write-Host "    복사 완료! 버전: v$ver / 크기: $((Get-Item $dstExe).Length) bytes" -ForegroundColor Green

if (-not $NoGit) {
    Write-Host "==> [5/6] Git 커밋 및 태그 생성 (nyangsub 폴더 한정)..." -ForegroundColor Cyan
    $gitCmd = Get-Command git -ErrorAction SilentlyContinue
    if (-not $gitCmd) {
        Write-Warning "git 명령을 찾을 수 없어 커밋/태그를 건너뜁니다."
    }
    else {
        git -C $root add -- .
        if ($LASTEXITCODE -ne 0) {
            throw "git add 실패"
        }

        $staged = git -C $root diff --cached --name-only -- .
        if ($staged) {
            git -C $root commit -m "chore(nyangsub): release v$newVersion" -- .
            if ($LASTEXITCODE -ne 0) {
                throw "git commit 실패"
            }
            Write-Host "    커밋 완료: chore(nyangsub): release v$newVersion" -ForegroundColor Green
        }
        else {
            Write-Host "    커밋할 변경사항이 없습니다." -ForegroundColor DarkGray
        }

        $tagName = "v$newVersion"
        git -C $root tag -f $tagName
        if ($LASTEXITCODE -ne 0) {
            throw "git tag 실패: $tagName"
        }
        Write-Host "    태그 생성 완료: $tagName" -ForegroundColor Green
    }
}
else {
    Write-Host "==> [5/6] -NoGit 지정으로 Git 커밋/태그를 건너뜁니다." -ForegroundColor Yellow
}

if (-not $NoLaunch) {
    Write-Host "==> [6/6] 최신 버전 실행 중..." -ForegroundColor Cyan
    Start-Process -FilePath $dstExe -WorkingDirectory $root
}
else {
    Write-Host "==> [6/6] -NoLaunch 지정으로 앱 실행을 건너뜁니다." -ForegroundColor Yellow
}
