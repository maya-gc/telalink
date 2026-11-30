# =============================================================================
#  TelaLink - prepara o Node.js no Windows, sozinho e sem administrador.
# -----------------------------------------------------------------------------
#  1. Usa o Node.js da pasta .runtime do proprio TelaLink, se ja estiver la.
#  2. Senao, baixa o Node.js LTS OFICIAL (nodejs.org) para .runtime - tudo
#     fica na pasta do TelaLink, nada e instalado no sistema.
#  3. So se o download falhar (sem internet, bloqueio): usa um Node.js 20+
#     que ja exista no computador, como plano B.
#  Seguranca: o arquivo baixado so e aceito se
#     - o SHA-256 bater com a lista oficial (SHASUMS256.txt) e
#     - o node.exe tiver assinatura digital VALIDA da OpenJS Foundation.
#  Resultado: grava o caminho do node a usar em .runtime\node-path.txt
# =============================================================================
param(
  [string]$Dest = (Join-Path (Split-Path -Parent $PSScriptRoot) '.runtime'),
  [string]$DistUrl = 'https://nodejs.org/dist',
  [int]$MinMajor = 20,
  [switch]$Force,
  [switch]$SkipSignature,  # so para testes com servidor falso (nunca no uso normal)
  [string]$Log = ''        # registro desta etapa (logs\instalar-node.log)
)
$ErrorActionPreference = 'Stop'
if ($Log) { try { Start-Transcript -LiteralPath $Log -Force | Out-Null } catch {} }
function Finish([int]$code) { if ($Log) { try { Stop-Transcript | Out-Null } catch {} }; exit $code }
# Aberto a partir do PowerShell 7, o Windows PowerShell herda um caminho de
# modulos que quebra a verificacao de assinatura: volta ao caminho padrao.
if ($PSVersionTable.PSEdition -eq 'Desktop') {
  $env:PSModulePath = "$env:ProgramFiles\WindowsPowerShell\Modules;$env:SystemRoot\System32\WindowsPowerShell\v1.0\Modules"
}
$ProgressPreference = 'SilentlyContinue'   # deixa o download muito mais rapido
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch {}

function Say($msg) { Write-Host "        $msg" }
function NodeMajor($exe) {
  try { $v = (& $exe --version) 2>$null; if ($v -match '^v(\d+)\.') { return [int]$Matches[1] } } catch {}
  return 0
}
function Done($exe) {
  New-Item -ItemType Directory -Force -Path $Dest | Out-Null
  Set-Content -LiteralPath (Join-Path $Dest 'node-path.txt') -Value $exe -Encoding ASCII -NoNewline
  Finish 0
}

$nodeDir = Join-Path $Dest 'node'
$nodeExe = Join-Path $nodeDir 'node.exe'

Write-Host "        Pasta: $Dest"
Write-Host "        Windows PowerShell $($PSVersionTable.PSVersion) ($($PSVersionTable.PSEdition))"
if (-not $Force -and (Test-Path -LiteralPath $nodeExe) -and (NodeMajor $nodeExe) -ge $MinMajor) { Say "Node.js do TelaLink: $(& $nodeExe --version)"; Done $nodeExe }
if (Test-Path -LiteralPath $nodeExe) { Say 'O Node.js da pasta .runtime nao roda ou e antigo: baixando de novo.' }

Say 'Baixando o Node.js oficial para a pasta do TelaLink (so na primeira vez, ~30 MB)...'
$arch = 'x64'
if ($env:PROCESSOR_ARCHITECTURE -eq 'ARM64' -or $env:PROCESSOR_ARCHITEW6432 -eq 'ARM64') { $arch = 'arm64' }

$tmp = Join-Path ([IO.Path]::GetTempPath()) ('telalink-' + [guid]::NewGuid().ToString('N'))
try {
  New-Item -ItemType Directory -Path $tmp | Out-Null
  $index = Invoke-RestMethod -Uri "$DistUrl/index.json" -UseBasicParsing
  $rel = $index | Where-Object {
    $_.lts -and ([int]($_.version.TrimStart('v').Split('.')[0]) -ge 22) -and ($_.files -contains "win-$arch-zip")
  } | Select-Object -First 1
  if (-not $rel) { throw "nenhuma versao LTS encontrada para win-$arch" }
  $ver = $rel.version
  $name = "node-$ver-win-$arch"
  $zipName = "$name.zip"
  Say "Versao LTS: $ver ($arch)"
  $zip = Join-Path $tmp $zipName
  Invoke-WebRequest -Uri "$DistUrl/$ver/$zipName" -OutFile $zip -UseBasicParsing
  $resp = Invoke-WebRequest -Uri "$DistUrl/$ver/SHASUMS256.txt" -UseBasicParsing
  # Sem tipo de conteudo no servidor, o PowerShell entrega bytes: converte para texto.
  $sums = if ($resp.Content -is [byte[]]) { [Text.Encoding]::UTF8.GetString($resp.Content) } else { [string]$resp.Content }
  $line = ($sums -split "`n") | Where-Object { $_ -match ('^([0-9a-f]{64})\s+' + [regex]::Escape($zipName) + '\s*$') } | Select-Object -First 1
  if (-not $line) { throw "o arquivo $zipName nao esta na lista oficial de hashes" }
  $expected = ($line -split '\s+')[0].ToLower()
  $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLower()
  if ($actual -ne $expected) { throw "SHA-256 NAO confere (esperado $expected, recebido $actual): download recusado" }
  Say 'SHA-256 conferido com a lista oficial.'

  Expand-Archive -LiteralPath $zip -DestinationPath $tmp -Force
  $exe = Join-Path (Join-Path $tmp $name) 'node.exe'
  if (-not $SkipSignature) {
    $sig = Get-AuthenticodeSignature -LiteralPath $exe
    if ($sig.Status -ne 'Valid') { throw "assinatura digital do node.exe: $($sig.Status)" }
    if ($sig.SignerCertificate.Subject -notmatch 'O="?(OpenJS Foundation|Node\.js Foundation)') { throw "node.exe assinado por outra empresa: $($sig.SignerCertificate.Subject)" }
    Say 'Assinatura digital da OpenJS Foundation conferida.'
  }
  if ((NodeMajor $exe) -lt $MinMajor) { throw 'o Node.js baixado nao executou' }

  New-Item -ItemType Directory -Force -Path $Dest | Out-Null
  if (Test-Path -LiteralPath $nodeDir) { Remove-Item -LiteralPath $nodeDir -Recurse -Force }
  Move-Item -LiteralPath (Join-Path $tmp $name) -Destination $nodeDir
  Say "Pronto: Node.js $ver na pasta do TelaLink."
  Done $nodeExe
} catch {
  $why = $_.Exception.Message
  Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
  Write-Host ''
  Write-Host "  [AVISO] Nao foi possivel baixar o Node.js: $why"
  if ($why -match 'SSL|TLS|certific|confian') { Write-Host '  Parece bloqueio da conexao segura (antivirus inspecionando HTTPS, proxy da empresa ou data/hora do PC erradas).' }
  elseif ($why -match 'remote name|nome remoto|resolve|resolv|conex|connect|timed out|tempo limite') { Write-Host '  Parece falta de internet ou bloqueio de rede para nodejs.org.' }
  # Plano B (so para falha de REDE): um Node.js 20+ que ja exista no computador.
  # Falha de seguranca (SHA-256, assinatura) nunca cai no plano B.
  $integrity = $why -match 'SHA-256|assinatura|assinado|lista oficial|nao executou|nenhuma versao'
  $sys = Get-Command node -ErrorAction SilentlyContinue
  if (-not $integrity -and $sys -and (NodeMajor $sys.Source) -ge $MinMajor) {
    Write-Host "  Usando o Node.js do sistema ($(& $sys.Source --version)) por enquanto."
    Done $sys.Source
  }
  Write-Host '  [ERRO] Sem Node.js. Confira a internet e abra o Iniciar.bat de novo,'
  Write-Host '  ou instale a versao LTS em https://nodejs.org'
  Finish 1
} finally {
  Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
