@echo off
REM ==================================================================
REM  Atualizar-TelaLink-Nativo.bat
REM  Mantem a pasta telalink-nativo sempre na versao mais nova da branch
REM  rust-nativo (TelaLink em Rust) e baixa o telalink.exe aprovado no CI,
REM  conferindo o SHA-256. Pode rodar quantas vezes quiser.
REM  - 1a vez: clona so a branch rust-nativo em telalink-nativo
REM  - depois: busca e aplica as novidades - nunca apaga mudancas suas
REM  Usa o Git do sistema ou o que vem no GitHub Desktop.
REM  ATENCAO ao editar: nada de blocos "( ... )" com caminhos de pasta.
REM ==================================================================
if /i "%~1"=="__run" goto :main
if not defined TL_KEEP set "TL_KEEP=/k"
cmd %TL_KEEP% call "%~f0" __run
exit /b

:main
title Atualizar TelaLink nativo
cd /d "%~dp0"
set "DESTINO=%~dp0telalink-nativo"
set "REPO=https://github.com/maya-gc/telalink"
set "RAMO=rust-nativo"
set "GIT="

echo.
echo   ================================================
echo     TelaLink nativo - atualizar
echo   ================================================
echo.

where git >nul 2>nul
if not errorlevel 1 set "GIT=git"
if not defined GIT for /f "delims=" %%d in ('dir /b /ad /o-n "%LOCALAPPDATA%\GitHubDesktop\app-*" 2^>nul') do if not defined GIT if exist "%LOCALAPPDATA%\GitHubDesktop\%%d\resources\app\git\cmd\git.exe" set "GIT=%LOCALAPPDATA%\GitHubDesktop\%%d\resources\app\git\cmd\git.exe"
if not defined GIT goto :sem_git

if exist "%DESTINO%\.git" goto :atualizar
if exist "%DESTINO%" goto :pasta_ocupada

echo   [1/2] Baixando a branch %RAMO% pela primeira vez...
"%GIT%" clone --branch %RAMO% --single-branch "%REPO%" "%DESTINO%"
if errorlevel 1 goto :falhou_git
goto :exe

:atualizar
echo   [1/2] Buscando novidades da branch %RAMO%...
"%GIT%" -C "%DESTINO%" fetch origin %RAMO%
if errorlevel 1 goto :falhou_git
"%GIT%" -C "%DESTINO%" checkout %RAMO%
if errorlevel 1 goto :mudancas_locais
"%GIT%" -C "%DESTINO%" merge --ff-only origin/%RAMO%
if errorlevel 1 goto :mudancas_locais
echo         Codigo atualizado.
goto :exe

:mudancas_locais
echo.
echo   [AVISO] Ha mudancas suas na pasta telalink-nativo, entao o codigo
echo   NAO foi atualizado - nada seu foi apagado. Para atualizar, desfaca
echo   ou salve essas mudancas no GitHub Desktop e rode de novo.
echo   Continuando com o telalink.exe...

:exe
echo.
echo   [2/2] Conferindo o telalink.exe...
powershell -NoProfile -ExecutionPolicy Bypass -File "%DESTINO%\nativo\baixar-exe.ps1" -Destino "%DESTINO%\bin"
if errorlevel 2 goto :aberto
if errorlevel 1 goto :falhou_exe

echo.
echo   ================================================
echo     PRONTO
echo   ================================================
echo   Codigo:     telalink-nativo
echo   Programa:   telalink-nativo\bin\telalink.exe
echo.
echo   Na primeira vez o Windows pode avisar que o programa nao e
echo   conhecido - ainda nao tem assinatura digital. Clique em
echo   "Mais informacoes" e depois em "Executar assim mesmo".
echo.
choice /c SN /n /m "  Abrir o TelaLink agora? [S/N] "
if errorlevel 2 exit /b 0
start "" "%DESTINO%\bin\telalink.exe"
exit /b 0

:aberto
echo.
echo   Feche o TelaLink e rode este arquivo de novo para trocar o programa.
exit /b 1

:sem_git
echo   [ERRO] Nao encontrei o Git nem o GitHub Desktop neste computador.
echo   Instale o GitHub Desktop - ou: winget install --id Git.Git -e
echo   e rode este arquivo de novo.
exit /b 1

:pasta_ocupada
echo   [ERRO] Ja existe uma pasta telalink-nativo que NAO e um repositorio Git.
echo   Renomeie ou apague essa pasta e rode este arquivo de novo.
exit /b 1

:falhou_git
echo.
echo   [ERRO] Nao foi possivel baixar o codigo. Confira a internet e tente de novo.
exit /b 1

:falhou_exe
echo.
echo   [ERRO] Nao foi possivel atualizar o telalink.exe - veja a mensagem acima.
echo   Se for a primeira vez, o programa pode ainda nao ter sido publicado:
echo   tente de novo em alguns minutos.
exit /b 1
