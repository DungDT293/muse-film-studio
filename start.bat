@echo off
chcp 65001 >nul
cd /d "%~dp0"
title Muse Film Studio

set "PY="
where py >nul 2>nul && set "PY=py -3"
if not defined PY where python >nul 2>nul && set "PY=python"
if not defined PY (
  echo Chua co Python. Cai Python 3.10 tro len tu https://www.python.org/downloads/
  echo Khi cai nho tick "Add python.exe to PATH", roi chay lai file nay.
  pause
  exit /b 1
)

if not exist ".venv\Scripts\python.exe" (
  echo Lan dau chay: dang tao moi truong Python...
  %PY% -m venv .venv
  if errorlevel 1 ( echo Tao moi truong loi. & pause & exit /b 1 )
)

echo Dang kiem tra thu vien...
".venv\Scripts\python.exe" -m pip install -q --disable-pip-version-check -r requirements.txt
if errorlevel 1 ( echo Cai thu vien loi. Kiem tra mang roi chay lai. & pause & exit /b 1 )

echo.
echo Muse Film Studio dang chay tai http://127.0.0.1:8765
echo Dong cua so nay de tat tool. Tien do da duoc luu, mo lai se chay tiep.
echo.
start "" cmd /c "timeout /t 3 >nul & start http://127.0.0.1:8765"
".venv\Scripts\python.exe" -m uvicorn app.main:app --host 127.0.0.1 --port 8765
pause
