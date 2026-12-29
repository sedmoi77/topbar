# Скачивает, собирает и запускает TopBar. Можно запускать повторно для обновления.
$ErrorActionPreference = 'Stop'
$dir = Join-Path $HOME 'topbar'
$env:Path += ";$HOME\.cargo\bin;$env:ProgramFiles\Git\cmd"

function Install-IfMissing($command, $package) {
    if (Get-Command $command -ErrorAction SilentlyContinue) { return }
    winget install --id $package -e --accept-source-agreements --accept-package-agreements
}

Install-IfMissing git Git.Git
Install-IfMissing cargo Rustlang.Rustup

# Компоновщик C++ нужен Rust на Windows.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$msvc = (Test-Path $vswhere) -and (& $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath)
if (-not $msvc) {
    winget install --id Microsoft.VisualStudio.2022.BuildTools -e --accept-source-agreements --accept-package-agreements --override "--passive --wait --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
}

if (Test-Path "$dir\.git") {
    git -C $dir pull --ff-only
} else {
    git clone --branch liquid-glass https://github.com/sedmoi77/topbar $dir
}
if ($LASTEXITCODE -ne 0) { throw 'Не удалось скачать код.' }

# Шрифт Inter (бесплатный, очень похож на шрифт macOS).
if (-not (Test-Path "$dir\fonts\Inter-Bold.ttf")) {
    try {
        $zip = Join-Path $env:TEMP 'inter.zip'
        $unpacked = Join-Path $env:TEMP 'inter-font'
        Invoke-WebRequest https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip -OutFile $zip -UseBasicParsing
        Expand-Archive $zip $unpacked -Force
        New-Item -ItemType Directory -Force "$dir\fonts" | Out-Null
        Get-ChildItem $unpacked -Recurse -Include Inter-Regular.ttf, Inter-Bold.ttf | Copy-Item -Destination "$dir\fonts"
    } catch {
        Write-Host 'Шрифт Inter не скачался, будет системный.'
    }
}

Stop-Process -Name topbar -ErrorAction SilentlyContinue
Start-Sleep -Seconds 1
$ErrorActionPreference = 'Continue'
cargo build --release --manifest-path "$dir\topbar\Cargo.toml" --target-dir "$dir\build"
if ($LASTEXITCODE -ne 0) { Write-Host 'Сборка не удалась, пришли текст ошибки.'; return }
Start-Process "$dir\build\release\topbar.exe"
Write-Host "Готово. Расширение для браузера: $dir\browser-smooth-scroll"
