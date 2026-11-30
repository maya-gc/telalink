// =============================================================================
//  executar.js - roda um script do TelaLink mostrando a saida na janela E
//  gravando no log (o .bat sozinho nao consegue fazer as duas coisas).
//  Uso: node scripts/executar.js <arquivo.log> <script.js> [args...]
//  - devolve o mesmo codigo de saida do script;
//  - log com data/hora em cada linha, girado acima de 5 MB (.1);
//  - apaga do log o que for segredo (chave do link, tokens).
// =============================================================================
import { spawn } from 'node:child_process';
import { appendFileSync, existsSync, mkdirSync, renameSync, statSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

const MAX_LOG = 5 * 1024 * 1024;

// Nada de segredo no log: chave do link (#k=...), tokens de tunel/TURN e senhas.
export function redact(text) {
  return String(text)
    .replace(/#k=[A-Za-z0-9_-]+/g, '#k=(oculto)')
    .replace(/\b(TUNNEL_TOKEN|token|apiToken|secret|credential|senha)(["']?\s*[:=]\s*["']?)[^\s"',}]+/gi, '$1$2(oculto)')
    .replace(/eyJ[A-Za-z0-9+/=_-]{40,}/g, '(token oculto)');
}

export function stamp(d = new Date()) {
  const p = (n, l = 2) => String(n).padStart(l, '0');
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

export function openLog(file) {
  try {
    mkdirSync(dirname(file), { recursive: true });
    if (existsSync(file) && statSync(file).size > MAX_LOG) renameSync(file, `${file}.1`);
  } catch { /* sem log nao impede o programa */ }
  let partial = '';
  const write = (chunk) => {
    const text = partial + chunk.toString();
    const lines = text.split(/\r?\n/);
    partial = lines.pop();
    if (!lines.length) return;
    try { appendFileSync(file, lines.map((l) => `${stamp()}  ${redact(l)}`).join('\r\n') + '\r\n'); } catch {}
  };
  const flush = () => { if (partial) { const p = partial; partial = ''; write(p + '\n'); } };
  return { write, flush };
}

const isMain = process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url;
if (isMain) {
  const [logFile, script, ...args] = process.argv.slice(2);
  if (!logFile || !script) { console.error('uso: node scripts/executar.js <log> <script.js> [args]'); process.exit(2); }
  const log = openLog(logFile);
  log.write(`---- ${script} ${args.join(' ')}\n`);
  const child = spawn(process.execPath, [script, ...args], { stdio: ['inherit', 'pipe', 'pipe'], windowsHide: false });
  child.stdout.on('data', (c) => { process.stdout.write(c); log.write(c); });
  child.stderr.on('data', (c) => { process.stderr.write(c); log.write(c); });
  // Ctrl+C chega aos dois processos; o filho encerra sozinho e o codigo vem dele.
  process.on('SIGINT', () => {});
  child.on('error', (err) => { log.write(`[ERRO] nao foi possivel rodar ${script}: ${err.message}\n`); log.flush(); process.exit(1); });
  child.on('exit', (code, signal) => {
    log.flush();
    log.write(`---- fim de ${script}: codigo ${code ?? signal}\n`); log.flush();
    process.exit(code ?? 1);
  });
}
