@echo off
setlocal EnableExtensions DisableDelayedExpansion

rem Place this file beside the OpenGMK workspace Cargo.toml.
pushd "%~dp0" >nul 2>&1
if errorlevel 1 goto no_directory

if not exist "Cargo.toml" goto wrong_directory
if not exist "gm8emulator\Cargo.toml" goto wrong_directory

set "CARGO_EXE=cargo.exe"
where cargo.exe >nul 2>&1
if not errorlevel 1 goto build
if not exist "%USERPROFILE%\.cargo\bin\cargo.exe" goto no_cargo
set "CARGO_EXE=%USERPROFILE%\.cargo\bin\cargo.exe"

:build
echo Building OpenGMK gm8emulator in release mode...
"%CARGO_EXE%" build --release -p gm8emulator --bin gm8emulator --target-dir "%CD%\target"
set "RESULT=%ERRORLEVEL%"
if not "%RESULT%"=="0" goto build_failed

set "EXE=%CD%\target\release\gm8emulator.exe"
if exist "%EXE%" goto built
echo.
echo Cargo built successfully, but the executable is not at:
echo "%EXE%"
echo If an explicit target is configured, look under target\^<target-triple^>\release.
set "RESULT=2"
goto finish

:built
echo.
echo Build complete. Executable:
echo "%EXE%"
goto finish

:build_failed
echo.
echo Build failed with exit code %RESULT%. See the Cargo error above.
goto finish

:wrong_directory
echo Place this file in the OpenGMK root, next to Cargo.toml and the gm8emulator folder.
set "RESULT=2"
goto finish

:no_cargo
echo cargo.exe was not found. Install Rust with rustup or add Cargo to PATH.
set "RESULT=3"
goto finish

:no_directory
echo Could not open the folder containing this batch file.
pause
exit /b 2

:finish
popd
pause
exit /b %RESULT%
