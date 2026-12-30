@echo off
setlocal

cd /d "%~dp0.."

set "APP_VERSION="
for /f "tokens=3" %%V in ('findstr /R /C:"^version *= " Cargo.toml') do set "APP_VERSION=%%~V"
if not defined APP_VERSION (
    echo Could not read the package version from Cargo.toml.
    exit /b 1
)

cargo build --release
if errorlevel 1 exit /b %errorlevel%

set "ORT_VERSION=1.24.2"
set "ORT_ROOT=target\onnxruntime-%ORT_VERSION%\onnxruntime-win-x64-%ORT_VERSION%"
set "ORT_ARCHIVE=target\onnxruntime-win-x64-%ORT_VERSION%.zip"
if not exist "%ORT_ARCHIVE%" (
    curl.exe --fail --location --silent --show-error --output "%ORT_ARCHIVE%" "https://github.com/microsoft/onnxruntime/releases/download/v%ORT_VERSION%/onnxruntime-win-x64-%ORT_VERSION%.zip"
    if errorlevel 1 exit /b 1
)
powershell.exe -NoProfile -Command "$ErrorActionPreference = 'Stop'; $archive = 'target\onnxruntime-win-x64-1.24.2.zip'; $expected = '8e3e9c826375352e29cb2614fe44f3d7a4b0ff7b8028ad7a456af9d949a7e8b0'; $actual = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash.ToLowerInvariant(); if ($actual -ne $expected) { throw 'ONNX Runtime archive SHA-256 mismatch.' }; Expand-Archive -LiteralPath $archive -DestinationPath 'target\onnxruntime-1.24.2' -Force"
if errorlevel 1 exit /b 1
if not exist "%ORT_ROOT%\lib\onnxruntime.dll" (
    echo ONNX Runtime DLL was not found in the downloaded package.
    exit /b 1
)
if not exist "%ORT_ROOT%\lib\onnxruntime_providers_shared.dll" (
    echo ONNX Runtime provider DLL was not found in the downloaded package.
    exit /b 1
)
if not exist "%ORT_ROOT%\LICENSE" (
    echo ONNX Runtime license was not found in the downloaded package.
    exit /b 1
)
if not exist "%ORT_ROOT%\ThirdPartyNotices.txt" (
    echo ONNX Runtime third-party notices were not found in the downloaded package.
    exit /b 1
)

set "ISCC=%LOCALAPPDATA%\InnoSetup\ISCC.exe"
if not exist "%ISCC%" set "ISCC=%LOCALAPPDATA%\Programs\Inno Setup 7\ISCC.exe"
if not exist "%ISCC%" set "ISCC=%ProgramFiles%\Inno Setup 7\ISCC.exe"
if not exist "%ISCC%" set "ISCC=%ProgramFiles(x86)%\Inno Setup 7\ISCC.exe"
if not exist "%ISCC%" (
    echo Inno Setup 7 was not found. Install it from https://jrsoftware.org/isdl.php.
    exit /b 1
)

"%ISCC%" "/DAppVersion=%APP_VERSION%" "installer\UwU.iss"
if errorlevel 1 exit /b %errorlevel%

echo Installer created: dist\UwU-Setup-%APP_VERSION%.exe
