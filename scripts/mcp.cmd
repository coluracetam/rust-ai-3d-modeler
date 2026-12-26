@echo off
REM Starts the MCP server on Windows. MCP clients give up after about 30 seconds, less than a
REM compile takes, so this runs the newest existing binary and only builds when there is none.
setlocal
for %%I in ("%~dp0..") do set "ROOT=%%~fI"
if defined CARGO_TARGET_DIR (
    set "TARGET=%CARGO_TARGET_DIR%"
) else (
    set "TARGET=%ROOT%\target"
)

set "DEBUG_BIN=%TARGET%\debug\rust_modeler.exe"
set "RELEASE_BIN=%TARGET%\release\rust_modeler.exe"
set "BINARY="

if exist "%DEBUG_BIN%" if exist "%RELEASE_BIN%" (
    xcopy /D /L /Y "%DEBUG_BIN%" "%RELEASE_BIN%" 2>nul | find /i "rust_modeler.exe" >nul
    if errorlevel 1 (
        set "BINARY=%RELEASE_BIN%"
    ) else (
        set "BINARY=%DEBUG_BIN%"
    )
) else if exist "%DEBUG_BIN%" (
    set "BINARY=%DEBUG_BIN%"
) else if exist "%RELEASE_BIN%" (
    set "BINARY=%RELEASE_BIN%"
)

if not defined BINARY (
    echo rust_modeler is not built yet; building it ^(run 'cargo build' if the client times out^) >&2
    cargo build --quiet --manifest-path "%ROOT%\Cargo.toml" 1>&2
    if errorlevel 1 exit /b %errorlevel%
    set "BINARY=%DEBUG_BIN%"
)

"%BINARY%" --mcp
exit /b %errorlevel%
