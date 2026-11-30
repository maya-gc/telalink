@echo off
REM ==================================================================
REM  TelaLink - inicializador para Windows
REM  - Reabre a si mesmo com "cmd /k": a janela NUNCA fecha sozinha.
REM  - Tudo fica nesta pasta: Node.js e cloudflared oficiais vao para
REM    .runtime (conferidos por SHA-256 e assinatura digital). Nada e
REM    instalado no Windows e nao pede administrador.
REM  - Registro de tudo em logs\iniciar.log (sem PIN, chave ou tokens).
REM  ATENCAO ao editar: nada de blocos "( ... )" com o caminho da pasta.
REM  Um ")" no nome da pasta - ex.: "TelaLink-main (1)", que o Windows
REM  cria ao baixar o zip de novo - fechava o bloco e a janela sumia.
REM ==================================================================
if /i "%~1"=="__run" goto :main
if not defined TL_KEEP set "TL_KEEP=/k"
cmd %TL_KEEP% call "%~f0" __run
exit /b

:main
title TelaLink
cd /d "%~dp0"
set "TL_LOGS=%~dp0logs"
set "TL_LOG=%~dp0logs\iniciar.log"
set "TL_NODE="
set "TL_ERRO="

echo.
echo   ================================================
echo     TelaLink - compartilhamento de tela seguro
echo   ================================================
echo.

REM ---------- pasta e log
if not exist "%TL_LOGS%" mkdir "%TL_LOGS%" >nul 2>nul
if not exist "%TL_LOGS%" goto :sem_escrita
if exist "%TL_LOG%" move /y "%TL_LOG%" "%TL_LOGS%\iniciar-anterior.log" >nul 2>nul
call :log "==== TelaLink: inicio em %DATE% %TIME% ===="
call :log "pasta: %~dp0"
for /f "tokens=*" %%v in ('ver') do call :log "windows: %%v"
call :log "processador: %PROCESSOR_ARCHITECTURE% %PROCESSOR_ARCHITEW6432%"
net session >nul 2>nul
if not errorlevel 1 call :log "aviso: rodando como administrador"

REM ---------- arquivos do programa
if not exist "%~dp0src\server.js" goto :sem_arquivos
if not exist "%~dp0scripts\executar.js" goto :sem_arquivos
if not exist "%~dp0scripts\instalar-node.ps1" goto :sem_arquivos
if not exist "%~dp0public\host.html" goto :sem_arquivos
call :log "arquivos do programa: ok"

REM ---------- [1/3] Node.js na pasta .runtime
echo   [1/3] Preparando o que o TelaLink precisa...
where powershell >nul 2>nul
if errorlevel 1 goto :sem_powershell
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\instalar-node.ps1" -Log "%TL_LOGS%\instalar-node.log"
set "TL_PSRC=%errorlevel%"
call :log "instalar-node.ps1 terminou com codigo %TL_PSRC%"
if exist "%~dp0.runtime\node-path.txt" set /p TL_NODE=<"%~dp0.runtime\node-path.txt"
if not defined TL_NODE goto :sem_node
if not exist "%TL_NODE%" goto :node_sumiu
"%TL_NODE%" --version >nul 2>nul
if errorlevel 1 goto :node_bloqueado
for /f "delims=" %%v in ('call "%TL_NODE%" --version') do call :log "node: %%v"
call :log "node em: %TL_NODE%"

REM ---------- link externo (nao obrigatorio)
"%TL_NODE%" "%~dp0scripts\executar.js" "%TL_LOG%" "%~dp0scripts\baixar-cloudflared.js"

REM ---------- [2/3] autoteste
echo.
echo   [2/3] Autoteste rapido...
"%TL_NODE%" "%~dp0scripts\executar.js" "%TL_LOG%" "%~dp0scripts\selfcheck.js"
if errorlevel 1 goto :falha_teste
if defined TL_ONLY_CHECK goto :so_conferir

REM ---------- [3/3] servidor
echo.
echo   [3/3] Abrindo o TelaLink no navegador...
echo         Se nao abrir, acesse:  http://localhost:8080
echo.
echo   IMPORTANTE: mantenha esta janela aberta enquanto transmite.
echo.
"%TL_NODE%" "%~dp0scripts\executar.js" "%TL_LOG%" "%~dp0src\server.js"
set "TL_SRVRC=%errorlevel%"
call :log "servidor encerrado com codigo %TL_SRVRC%"
if not "%TL_SRVRC%"=="0" goto :servidor_caiu
echo.
echo   O TelaLink foi encerrado. Pode fechar esta janela.
goto :fim

REM ================================================================ erros
:sem_escrita
echo   [ERRO] Nao consigo gravar nesta pasta:
call :say "         %~dp0"
echo   Mova a pasta do TelaLink para Documentos ou Area de Trabalho
echo   e abra o Iniciar.bat de novo.
goto :fim

:sem_arquivos
call :log "ERRO: arquivos do programa nao encontrados"
echo   [ERRO] Os arquivos do programa nao estao nesta pasta.
echo.
echo   Provavelmente o Iniciar.bat foi aberto DE DENTRO do arquivo .zip.
echo   Faca assim: clique com o botao direito no .zip, "Extrair tudo...",
echo   e abra o Iniciar.bat da pasta extraida.
set "TL_ERRO=1"
goto :fim

:sem_powershell
call :log "ERRO: powershell nao encontrado"
echo   [ERRO] O PowerShell do Windows nao foi encontrado ou esta bloqueado.
echo   Ele e usado so para baixar o Node.js oficial na primeira vez.
goto :sugestao_node

:sem_node
call :log "ERRO: nenhum Node.js disponivel"
echo.
echo   [ERRO] Nao foi possivel preparar o Node.js nesta pasta.
echo   Detalhes em: logs\instalar-node.log
goto :sugestao_node

:node_sumiu
call :log "ERRO: node indicado nao existe: %TL_NODE%"
echo.
echo   [ERRO] O Node.js baixado sumiu da pasta .runtime.
echo   Isso costuma ser o ANTIVIRUS colocando o arquivo em quarentena.
echo   Restaure o arquivo no antivirus - ele e o node.exe oficial,
echo   assinado pela OpenJS Foundation - ou apague a pasta .runtime
echo   e abra o Iniciar.bat de novo.
set "TL_ERRO=1"
goto :fim

:node_bloqueado
call :log "ERRO: node nao executa: %TL_NODE%"
echo.
echo   [ERRO] O Node.js existe mas nao conseguiu rodar.
echo   Provavel bloqueio do antivirus ou do Controle Inteligente de
echo   Aplicativos do Windows. Libere o node.exe da pasta .runtime
echo   ou apague a pasta .runtime e abra o Iniciar.bat de novo.
set "TL_ERRO=1"
goto :fim

:sugestao_node
echo.
echo   O que fazer:
echo     1. Confira a internet e abra o Iniciar.bat de novo.
echo     2. Se continuar, instale o Node.js LTS em https://nodejs.org
echo        e abra o Iniciar.bat de novo.
set "TL_ERRO=1"
goto :fim

:falha_teste
call :log "ERRO: autoteste falhou"
echo.
echo   [ERRO] O autoteste falhou. Veja a mensagem acima.
set "TL_ERRO=1"
goto :fim

:servidor_caiu
echo.
echo   [ERRO] O TelaLink parou com erro - codigo %TL_SRVRC%.
echo   A mensagem acima diz o motivo.
set "TL_ERRO=1"
goto :fim

:so_conferir
call :log "TL_ONLY_CHECK: tudo pronto, servidor nao iniciado"
echo.
echo   Tudo pronto - modo de conferencia, servidor nao iniciado.
goto :fim

:fim
call :log "==== fim em %DATE% %TIME% ===="
if not defined TL_ERRO exit /b 0
echo.
echo   ------------------------------------------------
echo   Para pedir ajuda: rode o Diagnostico.bat e mande o arquivo
echo     logs\diagnostico.txt
echo   Registro desta tentativa: logs\iniciar.log
echo   ------------------------------------------------
exit /b 1

REM ================================================================ log
REM Grava uma linha no log. O texto passa por variavel com expansao
REM atrasada: caracteres como ^& ) ^| no caminho nao quebram o script.
:log
set "TL_MSG=%~1"
setlocal EnableDelayedExpansion
>>"!TL_LOG!" echo(!TL_MSG!
endlocal
exit /b 0

REM Mostra uma linha na janela, do mesmo jeito seguro.
:say
set "TL_MSG=%~1"
setlocal EnableDelayedExpansion
echo(!TL_MSG!
endlocal
exit /b 0
