# =============================================================================
#  Baixa o telalink.exe mais novo aprovado no CI (pre-release "nativo-ultima")
#  e so aceita se o SHA-256 bater com o publicado junto. Chamado pelo
#  Atualizar-TelaLink-Nativo.bat. Nao pede administrador.
#  Saida: 0 = pronto (novo ou ja atualizado), 1 = falhou, 2 = TelaLink aberto.
# =============================================================================
param(
  [Parameter(Mandatory = $true)][string]$Destino,
  [string]$Url = 'https://github.com/maya-gc/telalink/releases/download/nativo-ultima'
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch {}

function Texto($resp) { if ($resp.Content -is [byte[]]) { [Text.Encoding]::ASCII.GetString($resp.Content) } else { [string]$resp.Content } }

try {
  New-Item -ItemType Directory -Force -Path $Destino | Out-Null
  $atual = Join-Path $Destino 'telalink.exe'
  $novo = Join-Path $Destino 'telalink.exe.baixando'

  $esperado = (Texto (Invoke-WebRequest -Uri "$Url/telalink.exe.sha256" -UseBasicParsing)).Trim().ToLower()
  if ($esperado -notmatch '^[0-9a-f]{64}$') { throw "SHA-256 publicado invalido: '$esperado'" }

  if ((Test-Path -LiteralPath $atual) -and ((Get-FileHash -LiteralPath $atual -Algorithm SHA256).Hash.ToLower() -eq $esperado)) {
    Write-Host '        telalink.exe ja esta na versao mais nova.'
    exit 0
  }

  Write-Host '        Baixando o telalink.exe mais novo (~5 MB)...'
  Invoke-WebRequest -Uri "$Url/telalink.exe" -OutFile $novo -UseBasicParsing
  $recebido = (Get-FileHash -LiteralPath $novo -Algorithm SHA256).Hash.ToLower()
  if ($recebido -ne $esperado) {
    Remove-Item -LiteralPath $novo -Force -ErrorAction SilentlyContinue
    throw "SHA-256 NAO confere (esperado $esperado, recebido $recebido): download recusado"
  }
  Write-Host '        SHA-256 conferido.'

  $aberto = Get-Process -Name telalink -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $atual }
  if ($aberto) {
    Write-Host '        O TelaLink esta aberto: feche-o e rode a atualizacao de novo.'
    Remove-Item -LiteralPath $novo -Force -ErrorAction SilentlyContinue
    exit 2
  }
  Move-Item -LiteralPath $novo -Destination $atual -Force
  Set-Content -LiteralPath (Join-Path $Destino 'telalink.exe.sha256') -Value $esperado -Encoding ASCII
  Write-Host "        Pronto: $atual"
  exit 0
} catch {
  Write-Host "  [ERRO] Nao foi possivel atualizar o telalink.exe: $($_.Exception.Message)"
  exit 1
}
