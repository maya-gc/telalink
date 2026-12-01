# TelaLink nativo (Rust): fase 1, Windows

Um **executável único** (`telalink.exe`) que transmite a sua tela **sem navegador** do seu lado. Ele substitui o `Iniciar.bat`, o Node.js e o painel no navegador.

**Quem assiste** continua igual: abre o link e digita o PIN, em qualquer navegador, inclusive no celular.

## Por que é mais leve

| Etapa | Versão web (navegador) | Nativo |
|---|---|---|
| Captura da tela | Navegador | **Windows Graphics Capture**, a mesma do OBS e do Discord. A imagem fica na placa de vídeo |
| Conversão de cor e tamanho | Navegador (CPU ou GPU) | **Placa de vídeo** (D3D11 Video Processor), sem copiar para a memória |
| Codificação H.264 | WebCodecs/WebRTC do navegador | **Placa de vídeo** via Media Foundation: NVIDIA **NVENC**, AMD **AMF**, Intel **Quick Sync**. Sem codificador na placa, usa o do Windows pelo processador |
| Som | Captura da aba/janela | **WASAPI** (o som que sai no PC) + **Opus** |
| Processos | Navegador inteiro + Node.js | **1 processo** em Rust, sem coletor de lixo |
| Ninguém assistindo | Continua codificando | **Não codifica nada** (GPU e CPU livres) |
| Tela parada | Codifica quadros iguais | **Não processa** (o Windows só entrega quadro quando algo muda) |

Mais regras para não atrapalhar o jogo:
- O processo roda com **prioridade abaixo do normal**.
- A janela só redesenha quando algo muda.
- A banda baixa sozinha quando quem assiste mede atraso, a mesma regra da versão web.

As medições de processador e memória saem do CI a cada envio (workflow **nativo**) e ficam no resumo da execução.

## Segurança (igual à versão web)

- **Ponta a ponta:** AES-256-GCM com a chave do link (HKDF-SHA-512), e o servidor e o túnel não veem a imagem. O CI confere nos **dois sentidos** que a página de quem assiste abre o que o Rust sela.
- **Entrada:** PIN com limite de tentativas e pausa, limite por IP e por pessoa, e conferência de origem do WebSocket.
- **Acesso:** o servidor escuta só em `127.0.0.1`; de fora, só se chega pelo túnel.
- **Privilégios:** não pede administrador.
- **Rastros:** o log fica em `%APPDATA%\TelaLink\logs\nativo.log`, sem PIN nem chave.

## Como usar

1. Rode o `Atualizar-TelaLink-Nativo.bat`. Com o Rust instalado, ele compila o `telalink.exe` no seu PC; sem o Rust, ele baixa o executável pronto (pré-release `nativo-ultima`).
2. Abra. Na primeira vez, o Windows pode avisar "O Windows protegeu o computador", porque o executável ainda não tem assinatura digital. Confira o SHA-256 publicado junto e clique em *Mais informações → Executar assim mesmo*.
3. Escolha o que mostrar (tela ou janela), o som (computador, uma saída, só um programa ou nenhum, mais o microfone), a qualidade, os quadros/s, a banda e o tipo de conteúdo. Clique em **▶ Transmitir**: o convite (link + PIN) já vai copiado.
4. Ao vivo, dá para pausar e mudar qualquer opção sem derrubar quem assiste. Tudo fica salvo para a próxima vez.

O **link e o PIN continuam os mesmos** entre aberturas, como na versão web 2.8. Para trocar, use **Gerar link novo**.

### Linha de comando

```
telalink --sem-janela [--porta 8081] [--sem-link-externo] [--tela 1] [--altura 1080|0] [--fps 30|60] [--sem-som] [--so-software] [--segundos N]
telalink --teste-local [N] [--relatorio arquivo.json]   # mede ritmo, engasgos, CPU e RAM neste PC (N s por cenario)
```

## O que fica para as próximas fases

| Fase | O quê |
|---|---|
| 2 | **Conexão direta (WebRTC)** do executável para o navegador, para ter menos atraso que a retransmissão; som só de um programa (*process loopback*); escolher janela, além da tela inteira |
| 3 | **macOS** (ScreenCaptureKit + VideoToolbox, Apple Silicon e Intel) |
| 4 | **Linux** (PipeWire + VA-API/NVENC) |
| — | Assinatura digital do executável, quando houver certificado; o pipeline já publica o SHA-256 |

## Compilar

Rust 1.80+ no Windows: `cd nativo && cargo build --release` gera `target\release\telalink.exe`. O núcleo roda em qualquer sistema com `cargo test --no-default-features`.
