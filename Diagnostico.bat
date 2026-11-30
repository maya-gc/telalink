@echo off
REM ==================================================================
REM  TelaLink - diagnostico. Junta tudo em logs\diagnostico.txt para
REM  mandar a quem ajuda (sem PIN, chave do link ou tokens).
REM  ATENCAO ao editar: nada de blocos "( ... )" com o caminho da pasta
REM  - veja o comentario no Iniciar.bat.
REM ==================================================================
if /i "%~1"=="__run" goto :main
if not defined TL_KEEP set "TL_KEEP=/k"
cmd %TL_KEEP% call "%~f0" __run
exit /b

:main
title Diagnostico - TelaLink
cd /d "%~dp0"
set "TL_LOGS=%~dp0logs"
set "TL_OUT=%~dp0logs\diagnostico.txt"
set "TL_NODE="
if not exist "%TL_LOGS%" mkdir "%TL_LOGS%" >nul 2>nul
if exist "%TL_OUT%" del /q "%TL_OUT%" >nul 2>nul

echo.
echo   ================================================
echo     DIAGNOSTICO - TelaLink
echo   ================================================
call :out "data: %DATE% %TIME%"
call :out "pasta: %~dp0"
for /f "tokens=*" %%v in ('ver') do call :out "windows: %%v"
call :out "processador: %PROCESSOR_ARCHITECTURE% %PROCESSOR_ARCHITEW6432%"
net session >nul 2>nul
if not errorlevel 1 call :out "aviso: aberto como administrador - nao precisa"
where powershell >nul 2>nul
if errorlevel 1 call :out "PROBLEMA: PowerShell nao encontrado"
if not exist "%~dp0src\server.js" call :out "PROBLEMA: arquivos do programa nao estao aqui - extraia o .zip antes"

if exist "%~dp0.runtime\node-path.txt" set /p TL_NODE=<"%~dp0.runtime\node-path.txt"
if defined TL_NODE if not exist "%TL_NODE%" call :out "PROBLEMA: o Node.js indicado sumiu - antivirus?"
if defined TL_NODE if not exist "%TL_NODE%" set "TL_NODE="
if not defined TL_NODE for /f "delims=" %%n in ('where node 2^>nul') do if not defined TL_NODE set "TL_NODE=%%n"
if not defined TL_NODE goto :sem_node
"%TL_NODE%" --version >nul 2>nul
if errorlevel 1 goto :node_bloqueado
"%TL_NODE%" "%~dp0scripts\diagnostico.js" "%TL_OUT%"
goto :pronto

:node_bloqueado
call :out "PROBLEMA: o Node.js existe mas nao roda - antivirus ou bloqueio do Windows"
goto :sem_node_logs

:sem_node
call :out "Node.js: nao encontrado - o Iniciar.bat baixa sozinho na primeira vez"

:sem_node_logs
REM Sem Node.js: pelo menos as ultimas linhas dos logs.
call :out ""
call :out "== Ultimas linhas de logs\iniciar.log e logs\instalar-node.log"
if exist "%TL_LOGS%\iniciar.log" powershell -NoProfile -Command "Get-Content -LiteralPath $env:TL_LOGS\iniciar.log -Tail 60" >>"%TL_OUT%" 2>nul
if exist "%TL_LOGS%\instalar-node.log" powershell -NoProfile -Command "Get-Content -LiteralPath $env:TL_LOGS\instalar-node.log -Tail 60" >>"%TL_OUT%" 2>nul

:pronto
echo.
echo   ================================================
echo   Pronto. Mande este arquivo para quem esta ajudando:
call :say "     %TL_OUT%"
echo   ================================================
if not "%TL_KEEP%"=="/c" start "" explorer /select,"%TL_OUT%" >nul 2>nul
exit /b 0

REM Mostra na janela e grava no arquivo, sem quebrar com ^& ou ) no texto.
:out
set "TL_MSG=%~1"
setlocal EnableDelayedExpansion
echo(  !TL_MSG!
>>"!TL_OUT!" echo(!TL_MSG!
endlocal
exit /b 0

:say
set "TL_MSG=%~1"
setlocal EnableDelayedExpansion
echo(!TL_MSG!
endlocal
exit /b 0
