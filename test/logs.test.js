// Registros (logs) do inicializador: nada de segredo, codigo de saida
// preservado, rotacao e diagnostico num arquivo so.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync, readFileSync, writeFileSync, existsSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawnSync } from 'node:child_process';
import { redact, openLog } from '../scripts/executar.js';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('log: esconde chave do link, tokens e senhas', () => {
  const s = redact('link https://x.trycloudflare.com/view?room=1#k=AbCdEf_-123 TUNNEL_TOKEN=eyJabc "apiToken": "s3gr3d0" secret=xyz senha: 1234');
  for (const segredo of ['AbCdEf_-123', 'eyJabc', 's3gr3d0', 'xyz', '1234']) assert.ok(!s.includes(segredo), segredo);
  assert.match(s, /#k=\(oculto\)/);
  assert.equal(redact('token do tunel invalido'), 'token do tunel invalido', 'texto comum continua legivel');
});

test('executar.js: mostra a saida, grava no log com data/hora e devolve o codigo do script', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'tl-log-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const script = join(dir, 'falha.js');
  writeFileSync(script, "console.log('ola #k=SEGREDO123'); console.error('deu ruim'); process.exit(7);");
  const log = join(dir, 'logs', 'iniciar.log');
  const r = spawnSync(process.execPath, [join(ROOT, 'scripts', 'executar.js'), log, script], { encoding: 'utf8' });
  assert.equal(r.status, 7, 'mesmo codigo de saida');
  assert.match(r.stdout, /ola/);
  assert.match(r.stderr, /deu ruim/);
  const text = readFileSync(log, 'utf8');
  assert.match(text, /^\d{4}-\d\d-\d\d \d\d:\d\d:\d\d {2}---- /m, 'data e hora em cada linha');
  assert.match(text, /deu ruim/);
  assert.match(text, /fim de .*: codigo 7/);
  assert.ok(!text.includes('SEGREDO123'), 'segredo nao vai para o log');
});

test('log: gira acima de 5 MB (nao cresce sem limite)', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'tl-log-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const file = join(dir, 'x.log');
  writeFileSync(file, 'a'.repeat(5 * 1024 * 1024 + 10));
  const l = openLog(file);
  l.write('nova linha\n');
  assert.ok(existsSync(`${file}.1`), 'antigo guardado em .1');
  assert.ok(statSync(file).size < 200);
});

test('diagnostico: um arquivo so, com arquivos, portas, autoteste e as ultimas linhas dos logs', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'tl-diag-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const out = join(dir, 'diagnostico.txt');
  const r = spawnSync(process.execPath, [join(ROOT, 'scripts', 'diagnostico.js'), out], { encoding: 'utf8', timeout: 90_000, env: { ...process.env, TUNNEL: '0' } });
  assert.equal(r.status, 0, r.stderr);
  const d = readFileSync(out, 'utf8');
  for (const s of ['== Arquivos do programa', 'ok (', '== Portas', '8080 (painel)', '== Autoteste', 'resultado: ok', 'logs/iniciar.log']) assert.ok(d.includes(s), s);
});
