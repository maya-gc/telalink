@echo off
REM TelaLink - roda a bateria de testes automaticos (para quem desenvolve).
REM ATENCAO ao editar: nada de blocos "( ... )" com o caminho da pasta.
if /i "%~1"=="__run" goto :main
if not defined TL_KEEP set "TL_KEEP=/k"
cmd %TL_KEEP% call "%~f0" __run
exit /b

:main
title Testes - TelaLink
cd /d "%~dp0"
set "TL_NODE="
if not exist "%~dp0logs" mkdir "%~dp0logs" >nul 2>nul
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\instalar-node.ps1" -Log "%~dp0logs\instalar-node.log"
if exist "%~dp0.runtime\node-path.txt" set /p TL_NODE=<"%~dp0.runtime\node-path.txt"
if not defined TL_NODE goto :sem_node

echo.
echo   Rodando a bateria de testes automaticos...
echo   - os testes com navegador real rodam se o Playwright estiver instalado
echo.
"%TL_NODE%" "%~dp0scripts\executar.js" "%~dp0logs\testes.log" --test --test-concurrency=1 --test-reporter=spec "test/*.test.js"
if errorlevel 1 goto :falhou

echo.
echo   ================================================
echo     TODOS OS TESTES PASSARAM
echo   ================================================
exit /b 0

:falhou
echo.
echo   ================================================
echo     ALGUM TESTE FALHOU - veja acima ou logs\testes.log
echo   ================================================
exit /b 1

:sem_node
echo   [ERRO] Node.js nao encontrado. Rode o Iniciar.bat primeiro.
exit /b 1
