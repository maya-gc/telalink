@echo off
REM ==================================================================
REM  Atualizar-TelaLink-Nativo.bat
REM  Mantem a pasta telalink-nativo sempre na versao mais nova da branch
REM  rust-nativo (TelaLink em Rust) e gera o telalink.exe:
REM  - com Rust instalado (cargo): COMPILA aqui mesmo, sempre igual ao codigo;
REM  - sem Rust: baixa o telalink.exe aprovado no CI, conferindo o SHA-256.
REM  Pode rodar quantas vezes quiser.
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
REM Rodando de DENTRO da pasta do codigo (o bat tambem vem no repositorio):
REM usa esta pasta mesmo, em vez de criar telalink-nativo\telalink-nativo.
if exist "%~dp0nativo\Cargo.toml" for %%I in ("%~dp0.") do set "DESTINO=%%~fI"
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
set "CARGO=%USERPROFILE%\.cargo\bin\cargo.exe"
if exist "%CARGO%" goto :compilar
echo   [2/2] Conferindo o telalink.exe...
powershell -NoProfile -ExecutionPolicy Bypass -File "%DESTINO%\nativo\baixar-exe.ps1" -Destino "%DESTINO%\bin"
if errorlevel 2 goto :aberto
if errorlevel 1 goto :falhou_exe
goto :pronto

:compilar
echo   [2/2] Compilando o telalink.exe neste computador...
echo         - a primeira vez leva alguns minutos; depois, segundos
tasklist /fi "imagename eq telalink.exe" 2>nul | find /i "telalink.exe" >nul
if not errorlevel 1 goto :aberto
call :cmake_do_vs
REM Compila numa pasta de caminho curto: o compilador C do Visual Studio
REM falha com caminhos acima de 260 letras - pasta funda na Area de Trabalho.
set "CARGO_TARGET_DIR=%LOCALAPPDATA%\TelaLink\compilacao"
cd /d "%DESTINO%\nativo"
"%CARGO%" build --release
if errorlevel 1 goto :falhou_compilar
cd /d "%~dp0"
if not exist "%DESTINO%\bin" mkdir "%DESTINO%\bin"
copy /y "%CARGO_TARGET_DIR%\release\telalink.exe" "%DESTINO%\bin\telalink.exe" >nul
if errorlevel 1 goto :aberto
echo         Compilado: telalink-nativo\bin\telalink.exe

:pronto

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

:falhou_compilar
cd /d "%~dp0"
echo.
echo   [ERRO] A compilacao falhou - veja as mensagens acima.
echo   Precisa do Rust e das "Ferramentas de Build do Visual Studio" com C++
echo   e CMake. Sem eles, desinstale o Rust - ou renomeie .cargo - e este
echo   arquivo volta a baixar o telalink.exe pronto.
exit /b 1

REM O libopus (som) e compilado com CMake. Se o CMake nao esta no PATH, usa
REM o que vem com as Ferramentas de Build do Visual Studio.
:cmake_do_vs
where cmake >nul 2>nul
if not errorlevel 1 exit /b 0
set "VSW=%ProgramFiles(x86)%\Microsoft Visual Studio\Installer\vswhere.exe"
if not exist "%VSW%" exit /b 0
"%VSW%" -latest -products * -requires Microsoft.VisualStudio.Component.VC.CMake.Project -property installationPath > "%TEMP%\telalink-vs.txt" 2>nul
set "VSI="
set /p VSI=<"%TEMP%\telalink-vs.txt"
del "%TEMP%\telalink-vs.txt" >nul 2>nul
if not defined VSI exit /b 0
set "VSCM=%VSI%\Common7\IDE\CommonExtensions\Microsoft\CMake\CMake\bin"
if exist "%VSCM%\cmake.exe" set "PATH=%VSCM%;%PATH%"
exit /b 0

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
