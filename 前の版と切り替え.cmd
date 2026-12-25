@echo off
rem 新しい版と前の版の exe を入れ替えます。記録や設定には触りません
setlocal
cd /d "%~dp0"
set "NOW=bms-jiriki.exe"
set "OTHER=bms-jiriki-data\other-version.exe"
set "TMPEXE=bms-jiriki-data\swap.exe"
if not exist "%NOW%" goto missing
if not exist "%OTHER%" goto missing
curl.exe -s -m 2 http://127.0.0.1:8765/api/ping 2>nul | findstr /x /c:"bms-jiriki" >nul && (
  curl.exe -s -m 3 -o nul -X POST -H "X-Jiriki: 1" http://127.0.0.1:8765/api/quit
  ping -n 3 127.0.0.1 >nul
)
if exist "%TMPEXE%" del "%TMPEXE%"
move "%NOW%" "%TMPEXE%" >nul || goto failed
move "%OTHER%" "%NOW%" >nul || (move "%TMPEXE%" "%NOW%" >nul & goto failed)
move "%TMPEXE%" "%OTHER%" >nul
echo.
powershell -NoProfile -Command "'  いまの版は ' + (Get-Item '%NOW%').VersionInfo.FileVersion + ' です。'"
echo   BMZを開き直すか、bms-jiriki.exe を開くと、この版で動きます。
echo   もう一度このファイルを実行すると、元の版に戻ります。
echo.
if not "%1"=="/q" pause
exit /b 0
:missing
echo   切り替える版が見つかりません。何も変えていません。
if not "%1"=="/q" pause
exit /b 1
:failed
echo   切り替えられませんでした。ツールを閉じてから、もう一度実行してください。
if not "%1"=="/q" pause
exit /b 1
