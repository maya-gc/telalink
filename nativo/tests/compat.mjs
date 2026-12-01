// Compatibilidade Rust -> navegador: o crypto.js e o media-util.js da pagina de
// quem assiste precisam abrir exatamente o que o TelaLink nativo sela.
// Uso: node nativo/tests/compat.mjs <vetores-rust.json>
import { readFileSync } from 'node:fs';
import assert from 'node:assert/strict';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const PUB = join(dirname(fileURLToPath(import.meta.url)), '..', '..', 'public');
const { deriveKeys, SecureChannel, fromB64url } = await import(join(PUB, 'crypto.js'));
const { unpackPacket } = await import(join(PUB, 'media-util.js'));

const v = JSON.parse(readFileSync(process.argv[2], 'utf8'));
const keys = await deriveKeys(fromB64url(v.chave), v.sala);
const canal = new SecureChannel(keys.sig, v.contexto);
const a = await canal.open('h2v', v.envelopes[0]);
assert.deepEqual(a, { kind: 'hello', policy: 'relay' });
const b = await canal.open('h2v', v.envelopes[1]);
assert.equal(b.text, 'acentuação ok');
await assert.rejects(canal.open('h2v', v.envelopes[1]), /replay/, 'replay recusado');
await assert.rejects(new SecureChannel(keys.sig, `${v.sala}|outra`).open('h2v', v.envelopes[0]), 'outra pessoa nao abre');

const video = await unpackPacket(keys.media, Buffer.from(v.video_b64, 'base64'));
assert.equal(video.kind, 1);
assert.equal(video.isKey, true);
assert.equal(video.seq, 7);
assert.equal(video.timestamp, 9_876_543);
assert.equal(video.duration, 33_333);
assert.deepEqual(video.meta, { codec: 'avc1.640034', w: 1280, h: 720 });
assert.deepEqual([...video.data], [0, 0, 0, 1, 0x65, 0x88]);

const audio = await unpackPacket(keys.media, Buffer.from(v.audio_b64, 'base64'));
assert.equal(audio.kind, 2);
assert.deepEqual(audio.meta, { sr: 48000, ch: 2 });
assert.deepEqual([...audio.data], [0xfc, 0xff, 0xfe]);

const adulterado = Buffer.from(v.video_b64, 'base64');
adulterado[1] = 0;                                   // tira a marca de quadro-chave
await assert.rejects(unpackPacket(keys.media, adulterado), 'cabecalho adulterado e recusado');
console.log('ok: o navegador abre o que o TelaLink nativo sela (sinalizacao, video e audio)');
