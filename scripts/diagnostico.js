// =============================================================================
//  diagnostico.js - junta num arquivo so (logs/diagnostico.txt) tudo o que
//  ajuda a descobrir por que o TelaLink nao abre. Chamado pelo Diagnostico.bat.
//  Nada de segredo: sem PIN, chave do link ou tokens (passa pelo redact) e a
//  pasta do usuario aparece como %USERPROFILE%.
// =============================================================================
import { appendFileSync, existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { createServer } from 'node:net';
import { spawnSync } from 'node:child_process';
import { homedir } from 'node:os';
import { join, dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { redact } from './executar.js';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');
const OUT = process.argv[2] || join(ROOT, 'logs', 'diagnostico.txt');
export const REQUIRED = ['src/server.js', 'src/ws-lite.js', 'src/tunnel.js', 'src/tunnel-manager.js', 'src/settings.js', 'src/turn.js', 'src/sistema.js',
  'public/host.html', 'public/host.js', 'public/viewer.html', 'public/viewer.js', 'public/common.js', 'public/crypto.js', 'public/relay.js',
  'public/output.js', 'public/media-util.js', 'public/style.css', 'scripts/selfcheck.js', 'scripts/executar.js', 'scripts/instalar-node.ps1',
  'scripts/baixar-cloudflared.js', 'package.json'];

const home = homedir();
const clean = (t) => redact(String(t)).split(home).join('%USERPROFILE%');
const out = (line = '') => { const l = clean(line); console.log(l); try { appendFileSync(OUT, l + '\r\n'); } catch {} };
const section = (t) => { out(''); out(`== ${t}`); };

const portFree = (port) => new Promise((resolve) => {
  const s = createServer().once('error', (e) => resolve(e.code === 'EADDRINUSE' ? 'OCUPADA (outra copia do TelaLink aberta?)' : `erro: ${e.code}`))
    .once('listening', () => s.close(() => resolve('livre'))).listen(port, '127.0.0.1');
});
const reach = async (url) => {
  try { const r = await fetch(url, { method: 'HEAD', signal: AbortSignal.timeout(8000) }); return `ok (${r.status})`; }
  catch (e) { return `FALHOU: ${e.cause?.code || e.cause?.message || e.message}`; }
};
const tail = (file, n = 60) => {
  if (!existsSync(file)) return null;
  const lines = readFileSync(file, 'utf8').split(/\r?\n/);
  return lines.slice(-n);
};

export async function diagnosticar() {
  section('TelaLink');
  let ver = '?';
  try { ver = JSON.parse(readFileSync(join(ROOT, 'package.json'), 'utf8')).version; } catch {}
  out(`versao ${ver} | Node.js ${process.version} (${process.execPath}) | ${process.platform}/${process.arch}`);
  out(`pasta: ${ROOT}`);

  section('Arquivos do programa');
  const missing = REQUIRED.filter((f) => !existsSync(join(ROOT, ...f.split('/'))));
  out(missing.length ? `FALTANDO: ${missing.join(', ')}` : `ok (${REQUIRED.length} arquivos)`);

  section('Pasta .runtime (o que o TelaLink baixou)');
  const rt = join(ROOT, '.runtime');
  if (!existsSync(rt)) out('nao existe ainda (o Iniciar.bat cria na primeira vez)');
  else {
    for (const f of readdirSync(rt)) {
      let info = '';
      try { const st = statSync(join(rt, f)); info = st.isDirectory() ? '(pasta)' : `${st.size} bytes`; } catch {}
      out(`  ${f} ${info}`);
    }
    if (existsSync(join(rt, 'node-path.txt'))) out(`node-path.txt -> ${readFileSync(join(rt, 'node-path.txt'), 'utf8').trim()}`);
  }

  section('Link externo (cloudflared)');
  try {
    const { findCloudflared } = await import('../src/tunnel.js');
    const c = findCloudflared();
    out(c ? `encontrado: ${c.path}${c.verified ? ` (assinatura ok: ${c.signer})` : ''}` : 'nao encontrado (o link usa o SSH do Windows)');
  } catch (e) { out(`problema: ${e.message}`); }
  const ssh = spawnSync(process.platform === 'win32' ? 'where' : 'which', ['ssh'], { encoding: 'utf8' });
  out(`ssh do sistema: ${ssh.status === 0 ? ssh.stdout.trim().split(/\r?\n/)[0] : 'nao encontrado'}`);

  section('Portas');
  out(`8080 (painel): ${await portFree(8080)}`);
  out(`8081 (link externo): ${await portFree(8081)}`);

  section('Internet');
  out(`nodejs.org: ${await reach('https://nodejs.org/dist/index.json')}`);
  out(`github.com: ${await reach('https://api.github.com/')}`);

  section('Autoteste');
  const sc = spawnSync(process.execPath, [join(ROOT, 'scripts', 'selfcheck.js')], { encoding: 'utf8', timeout: 60_000 });
  for (const l of `${sc.stdout || ''}${sc.stderr || ''}`.trim().split(/\r?\n/)) out(l);
  out(`resultado: ${sc.status === 0 ? 'ok' : `FALHOU (codigo ${sc.status})`}`);

  for (const name of ['iniciar.log', 'iniciar-anterior.log', 'instalar-node.log']) {
    const lines = tail(join(ROOT, 'logs', name));
    section(`Ultimas linhas de logs/${name}`);
    if (!lines) { out('(nao existe)'); continue; }
    for (const l of lines) out(l);
  }
  out('');
  out(`Arquivo para mandar: ${OUT}`);
}

if (process.argv[1] && resolve(process.argv[1]).toLowerCase() === fileURLToPath(import.meta.url).toLowerCase()) await diagnosticar();
