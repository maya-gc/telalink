# =============================================================================
#  Baixa o telalink.exe mais novo aprovado no CI (pre-release "nativo-ultima")
#  e so aceita se o SHA-256 bater com o publicado junto. Chamado pelo
#  Atualizar-TelaLink-Nativo.bat. Nao pede administrador.
#  Saida: 0 = pronto (novo ou ja atualizado), 1 = falhou, 2 = TelaLink aberto.
# =============================================================================
param(
  [Parameter(Mandatory = $true)][string]$Destino,
  [string]$Url = 'https://github.com/maya-gc/telalink/releases/download/nativo-ultima',
  [switch]$DnsPublico   # so para testes: usa direto o caminho do DNS publico
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch {}

# -----------------------------------------------------------------------------
#  Download com plano B para DNS que nao acha os servidores de arquivos do
#  GitHub (release-assets / objects.githubusercontent.com) - comum com DNS de
#  roteador/operadora, bloqueador de anuncios ou antivirus. O plano B pergunta
#  o endereco a um DNS publico (Cloudflare/Google) e baixa com o curl.exe do
#  Windows apontando so esse nome para esse IP: o HTTPS continua conferindo o
#  certificado do GitHub, e o SHA-256 do arquivo continua obrigatorio.
# -----------------------------------------------------------------------------
$HostsArquivos = @('release-assets.githubusercontent.com', 'objects.githubusercontent.com')

function IpPublico([string]$nome) {
  foreach ($servidor in '1.1.1.1', '8.8.8.8') {
    try {
      $r = Resolve-DnsName -Name $nome -Type A -Server $servidor -DnsOnly -ErrorAction Stop | Where-Object { $_.IPAddress } | Select-Object -First 1
      if ($r) { return $r.IPAddress }
    } catch {}
  }
  foreach ($doh in "https://cloudflare-dns.com/dns-query?name=$nome&type=A", "https://dns.google/resolve?name=$nome&type=A") {
    try {
      $j = Invoke-RestMethod -Uri $doh -Headers @{ accept = 'application/dns-json' } -UseBasicParsing -TimeoutSec 15
      $ip = $j.Answer | Where-Object { $_.type -eq 1 } | Select-Object -First 1 -ExpandProperty data
      if ($ip) { return $ip }
    } catch {}
  }
  return $null
}

function BaixarComDnsPublico([string]$url, [string]$saida) {
  $curl = Join-Path $env:SystemRoot 'System32\curl.exe'
  if (-not (Test-Path -LiteralPath $curl)) { throw 'curl.exe do Windows nao encontrado (Windows 10 1803 ou mais novo)' }
  $opcoes = @('-L', '--fail', '--silent', '--show-error', '--retry', '2', '--connect-timeout', '20', '-o', $saida)
  foreach ($h in $HostsArquivos) {
    $ip = IpPublico $h
    if ($ip) { $opcoes += @('--resolve', "${h}:443:$ip"); Write-Host "        (DNS publico: $h -> $ip)" }
  }
  $opcoes += $url
  & $curl @opcoes
  if ($LASTEXITCODE -ne 0) { throw "curl.exe falhou (codigo $LASTEXITCODE) ao baixar $url" }
}

$script:AvisouDns = $false
function Baixar([string]$url, [string]$saida) {
  if (-not $DnsPublico) {
    try { Invoke-WebRequest -Uri $url -OutFile $saida -UseBasicParsing; return }
    catch {
      $msg = $_.Exception.Message
      $dns = $msg -match 'resolv|resolve|nome remoto|remote name|No such host|host desconhecido'
      if (-not $dns) { throw }
      if (-not $script:AvisouDns) {
        $script:AvisouDns = $true
        Write-Host '        O DNS desta rede nao achou o servidor de arquivos do GitHub.'
        Write-Host '        Tentando pelo DNS publico (Cloudflare/Google)...'
      }
    }
  }
  BaixarComDnsPublico $url $saida
}

try {
  New-Item -ItemType Directory -Force -Path $Destino | Out-Null
  $atual = Join-Path $Destino 'telalink.exe'
  $novo = Join-Path $Destino 'telalink.exe.baixando'

  $shaArq = Join-Path $Destino 'telalink.exe.sha256.baixando'
  Baixar "$Url/telalink.exe.sha256" $shaArq
  $esperado = ([IO.File]::ReadAllText($shaArq)).Trim().ToLower()
  Remove-Item -LiteralPath $shaArq -Force -ErrorAction SilentlyContinue
  if ($esperado -notmatch '^[0-9a-f]{64}$') { throw "SHA-256 publicado invalido: '$esperado'" }

  if ((Test-Path -LiteralPath $atual) -and ((Get-FileHash -LiteralPath $atual -Algorithm SHA256).Hash.ToLower() -eq $esperado)) {
    Write-Host '        telalink.exe ja esta na versao mais nova.'
    exit 0
  }

  Write-Host '        Baixando o telalink.exe mais novo (~5 MB)...'
  Baixar "$Url/telalink.exe" $novo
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
  if ($script:AvisouDns) {
    Write-Host '  O DNS da sua rede nao acha os servidores de arquivos do GitHub e o'
    Write-Host '  plano B tambem falhou. Solucao definitiva: usar um DNS publico, por'
    Write-Host '  exemplo 1.1.1.1 e 1.0.0.1 (Cloudflare) nas configuracoes de rede do'
    Write-Host '  Windows, ou liberar *.githubusercontent.com no bloqueador/antivirus.'
  }
  exit 1
}
