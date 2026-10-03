@echo off
setlocal
pushd "%~dp0"
"target\release\lycoris-game.exe" --playtest %*
set "playtest_exit=%errorlevel%"
popd
exit /b %playtest_exit%
