// Um navegador de verdade (Chromium) assiste a transmissao do telalink.exe pelo
// link + PIN, com a MESMA pagina de quem assiste da versao web.
// Uso: TL_LINK=... TL_PIN=... node nativo/tests/assistir.mjs
import { createRequire } from 'node:module';
import { join } from 'node:path';

const { chromium } = createRequire(join(process.cwd(), 'package.json'))('playwright');
const link = process.env.TL_LINK, pin = process.env.TL_PIN;
if (!link || !pin) { console.log('::error::faltam TL_LINK/TL_PIN'); process.exit(1); }

// Janela VISIVEL de proposito: ela mostra a propria tela transmitida (efeito
// espelho), entao a imagem muda o tempo todo - como um jogo ou filme.
const browser = await chromium.launch({ headless: false, args: ['--autoplay-policy=no-user-gesture-required', '--start-maximized'] });
const page = await browser.newPage();
page.on('console', (m) => { if (m.type() === 'error' || m.type() === 'warning') console.log('[pagina]', m.text()); });
await page.addInitScript(() => {
  window.__draws = [];
  const orig = CanvasRenderingContext2D.prototype.drawImage;
  CanvasRenderingContext2D.prototype.drawImage = function (...a) { if (this.canvas.id === 'relayCanvas') window.__draws.push(performance.now()); return orig.apply(this, a); };
});
let rc = 0;
try {
  await page.goto(link);
  await page.fill('#pin', pin);
  const t0 = Date.now();
  await page.click('#btnJoin');
  await page.waitForFunction(async () => (await window.__telalink.framesReceived()) > 5, null, { timeout: 45_000 });
  const primeira = Date.now() - t0;
  await page.evaluate(() => { window.__draws = []; });
  await page.waitForTimeout(20_000);
  const r = await page.evaluate(() => {
    const t = window.__draws, gaps = t.slice(1).map((x, i) => x - t[i]);
    return { quadros: t.length, fps: t.length / 20, maior_pausa_ms: Math.round(Math.max(0, ...gaps)), pausas: gaps.filter((g) => g > 400).length,
      transporte: window.__telalink.transport, buffer: window.__telalink.playout?.(), tamanho: [document.getElementById('relayCanvas').width, document.getElementById('relayCanvas').height] };
  });
  console.log(`::notice::Navegador assistiu o telalink.exe: primeira imagem em ${primeira} ms; ${r.quadros} quadros em 20 s (${r.fps.toFixed(1)}/s), ${r.tamanho.join('x')}, maior pausa ${r.maior_pausa_ms} ms, transporte ${r.transporte}`);
  await page.screenshot({ path: join(process.env.RUNNER_TEMP || '.', 'assistindo.png') });
  if (r.quadros < 40) { console.log('::error::poucos quadros chegaram'); rc = 1; }
} catch (e) {
  console.log(`::error::nao conseguiu assistir: ${e.message}`);
  console.log(await page.evaluate(() => JSON.stringify({ gate: document.getElementById('gateMsg')?.textContent, diag: window.__telalink?.diag })).catch(() => ''));
  rc = 1;
}
await browser.close();
process.exit(rc);
