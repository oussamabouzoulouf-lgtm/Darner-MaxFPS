@echo off
setlocal EnableExtensions
cd /d "%~dp0"

echo [*] Building darner + victory (release)...
cargo build --release --locked -p darner
if errorlevel 1 exit /b %errorlevel%

if not exist "target\release\darner.exe" (
  echo [!!] target\release\darner.exe missing after build.
  exit /b 1
)

if not exist "target\release\victory.exe" (
  echo [*] Copying darner.exe -^> victory.exe for launcher compatibility...
  copy /Y "target\release\darner.exe" "target\release\victory.exe" >nul
)

if not exist "target\release\victory.exe" (
  echo [!!] target\release\victory.exe still missing.
  exit /b 1
)

echo [OK] Built:
echo     target\release\darner.exe
echo     target\release\victory.exe
exit /b 0
