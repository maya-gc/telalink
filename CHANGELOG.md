# Histórico de versões

## 3.0.0-alpha.3 (branch `rust-nativo`) — 2026-12-02

### Vídeo preto e som sumindo
- **Corrigido: som "só deste programa" ficava mudo.**
  - O Windows só entrega o som de um programa no modo "com aviso", e o TelaLink só consultava, então nunca chegava amostra.
  - Agora chega o som real: no PC real, 48 mil amostras/s, com volume.
- **Imagem preta: diagnóstico e explicação na janela.**
  - O TelaLink mede, 1x por segundo, quanto da imagem enviada está preta, sem travar a placa (lê a cópia no segundo seguinte).
  - Se fica tudo preto por mais de 3 s, a janela explica: Netflix, Prime Video, Disney+ e Max bloqueiam a captura (DRM). É o mesmo comportamento da versão web, do Discord e do Meet. O TelaLink respeita essa proteção.
- **Medidor de nível do som** na janela, ao vivo.
- **Teste local com vídeo** (`--video-teste pagina.html`): abre um navegador de teste separado, com perfil próprio que é apagado no fim. Mede:
  - um vídeo local decodificado na placa (em janela e em tela cheia, capturando a tela ou só a janela);
  - o **YouTube de verdade**.
- **Medido no PC real (RTX 5060 Ti):** em todos esses casos a imagem saiu com conteúdo (0% preta) e o som saiu audível, tanto do PC inteiro quanto só do navegador.

## 3.0.0-alpha.2 (branch `rust-nativo`) — 2026-12-01

### Janela completa, como a versão web
- **O que mostrar:** qualquer monitor ou **uma janela só**.
- **Som:**
  - todo o som do computador, uma saída específica, **só o som de um programa** (e dos filhos dele) ou nenhum;
  - **microfone** somado, com volume e mudo próprios.
- **Imagem:** qualidade (Automática / Máxima / 1440p / 1080p / 720p / 480p), 30 ou 60 quadros/s, banda máxima e tipo de conteúdo (movimento ou detalhes).
- **Ao vivo, sem derrubar quem assiste:** pausar (aparece "Transmissão pausada"), trocar fonte e som, mudar qualidade, volume e banda. Quem assiste recebe o aviso do ajuste.
- **Sala:** link + PIN, copiar convite, novo PIN, trancar, remover pessoa.
- Tudo fica **salvo** em `nativo-config.json`.

### Travadinhas: causas encontradas e corrigidas (medido no PC real, RTX 5060 Ti)
- O codificador da placa **descartava quadros já prontos** que chegavam enquanto o próximo era enviado. Agora vão para uma fila interna.
- **Quadro-chave a cada ~1 s**, cada um ~8x maior que os outros: o ajuste de intervalo não era aplicado. Agora sai só quando alguém entra ou pede (maior quadro: 198 KB → 60 KB).
- PCs com **adaptador de vídeo virtual** (ex.: Parsec) podiam abrir o Direct3D na placa errada e cair no processador. Agora escolhe a placa de verdade.
- **Ritmo dos quadros:**
  - captura avisada pelo Windows a cada quadro novo, com o horário da captura;
  - limite de quadros/s por balde de fichas;
  - relógio de 1 ms;
  - prioridade de multimídia (MMCSS) para vídeo e som;
  - servidor acima do normal (o programa não roda mais "abaixo do normal").
- Quem tem fila cheia só **pede quadro-chave quando a fila esvazia**. Isso acabou com um ciclo de quadros grandes.
- **Medição (`telalink --teste-local`), 1080p na placa:**
  - 0 quadros recusados e 0 engasgos;
  - variação de chegada ~1 ms;
  - ~2,6 ms por quadro;
  - ~6% de CPU e ~130 MB de RAM.
- O `Atualizar-TelaLink-Nativo.bat` **compila no próprio PC** quando o Rust está instalado (usa o CMake do Visual Studio).

## 3.0.0-alpha.1 (branch `rust-nativo`) — 2026-12-01

### Novo: TelaLink nativo para Windows (`nativo/`, Rust)
- **Um executável** (`telalink.exe`, ~5 MB) que transmite **sem navegador** do lado de quem transmite. Ele substitui o `Iniciar.bat`, o Node.js e o painel no navegador. **Quem assiste não muda**: mesmo link, mesmo PIN, mesma página, inclusive no celular.
- **Mídia:**
  - captura pelo **Windows Graphics Capture**;
  - conversão de cor e tamanho **na placa de vídeo**;
  - H.264 na placa (**NVIDIA NVENC, AMD AMF, Intel Quick Sync**, via Media Foundation), com o codificador do Windows como reserva;
  - som do PC (**WASAPI**) em **Opus**.
- **Leve:**
  - não codifica nada com ninguém assistindo nem com a tela parada;
  - prioridade abaixo do normal;
  - um processo só, sem coletor de lixo.
  - Medido no CI, sem GPU: ~5% de CPU e 72 MB de RAM transmitindo.
- **Mesma segurança da versão web:**
  - criptografia de ponta a ponta;
  - PIN com limite e pausa;
  - limite por IP;
  - conferência de origem;
  - servidor só em 127.0.0.1;
  - túnel SSH do Windows ou cloudflared;
  - link e PIN guardados para não mudar.
- **Janela nativa:** link, PIN, convite, pessoas, trancar sala, codificador em uso, CPU e memória.
- **CI (`nativo.yml`):**
  - testes do núcleo;
  - compatibilidade Rust ⇄ `crypto.js` nos dois sentidos;
  - Windows real com um navegador assistindo e medição de CPU e RAM;
  - o executável sai como artefato, com SHA-256.
- **Próximas fases:** conexão direta (WebRTC), som de um programa só, macOS e Linux. Ver `nativo/README.md`.

## 2.8.1 — 2026-11-30

### Corrigido
- **"Cliquei no Iniciar.bat, o CMD abriu e fechou na hora."**
  - Causa: o inicializador se reabria (para a janela não fechar) dentro de um bloco `( … )` do cmd, com o caminho da pasta sem aspas por dentro. Se o nome da pasta tinha `)` ou `&`, o bloco quebrava e o cmd fechava antes de mostrar qualquer mensagem. Exemplos: `TelaLink-main (1)`, que o Windows cria quando o zip é baixado de novo, ou `C:\Users\Ana (Casa)`.
  - Agora os três `.bat` não usam mais blocos e põem todo caminho entre aspas.
  - Testes estáticos barram a volta desse erro. No CI, o `Iniciar.bat` roda de verdade no cmd do Windows numa pasta `TelaLink-main (1) & teste`.
- O `Diagnostico.bat` tinha o mesmo problema, e também um `)` dentro de uma mensagem que quebrava a etapa do link externo.

### Novo
- **Tudo na pasta do TelaLink:** usa sempre o Node.js e o cloudflared baixados para `.runtime`. Os instalados no computador só entram como plano B, se o download falhar por rede; falha de SHA-256 ou de assinatura nunca cai no plano B.
- **A janela nunca fecha sozinha e explica cada erro:**
  - aberto de dentro do .zip;
  - pasta sem permissão de gravação;
  - PowerShell ausente;
  - sem internet ou conexão segura bloqueada;
  - Node.js removido ou bloqueado pelo antivírus;
  - porta ocupada;
  - servidor que caiu.
- **Logs** na pasta `logs\`, sem PIN, chave do link nem tokens, e fora do repositório:
  - `iniciar.log`, com cada etapa, data e hora, e o anterior guardado como `iniciar-anterior.log`;
  - `instalar-node.log`;
  - a saída do servidor, incluindo erros inesperados.
  - Rotação acima de 5 MB.
- **`Diagnostico.bat`** gera `logs\diagnostico.txt`, um arquivo só para mandar a quem ajuda. Ele reúne sistema, arquivos, `.runtime`, cloudflared, portas, internet, autoteste e as últimas linhas dos logs, e mostra a pasta do usuário como `%USERPROFILE%`.
- macOS/Linux: `iniciar-mac-linux.sh` também grava `logs/iniciar.log`.

## 2.8.0 — 2026-11-26

### Corrigido
- **Filmes "travando, acelerando e depois mostrando"** para quem assiste. Ver `docs/FLUIDEZ-E-LINK.md`.
  - Retransmissão: novo buffer de reprodução, com quadros no horário de captura e atraso adaptativo; o som usa o mesmo atraso.
  - Numa rede que engasga 700 ms a cada ~4 s: antes 3 congelamentos e 30 quadros "correndo" em 15 s; agora só o primeiro engasgo e nenhuma correria.
- A banda da retransmissão não baixava com internet/túnel lento. Agora quem assiste informa o atraso medido.
- Rajadas de quadros não fazem mais o decodificador descartar tudo até o próximo quadro-chave.
- Conexão direta: buffer de recepção de 200 ms, que sobe sozinho até 600 ms se a imagem congelar (Chrome, Edge, Brave, Firefox; no Safari, o do próprio navegador).
- Conexão direta: conteúdo em movimento mantém os quadros por segundo e baixa a resolução quando falta banda.

### Novo
- **Mesmo link e PIN** ao recarregar o painel, encerrar e começar de novo ou reabrir o programa.
  - Quem assiste toca em "Entrar de novo".
  - Quem abrir o link com o painel fechado entra sozinho quando a transmissão recomeça.
- **Gerar link novo** desativa o link antigo na hora.
- **Endereço fixo** opcional com domínio próprio (túnel nomeado da Cloudflare): ⚙ → Avançado → Link fixo. O token fica criptografado e fora da linha de comando.
- O diagnóstico de quem assiste inclui a fluidez e o atraso do buffer.
- Testes `fluidez.test.js` (rede ruim simulada, `bench/rede-ruim.mjs`) e `link.test.js`.

## 2.7.0 — 2026-11-08

### Corrigido
- **"Transmitiu pelo Brave e eu não via nada."** A proteção contra *fingerprinting* do Brave bloqueia a conexão direta, e quem assistia ficava ~13 s em "Conectando…" sem explicação. Agora a imagem chega em **menos de 1 s** em todas as combinações testadas (Brave protegido transmitindo, assistindo ou nos dois lados), e a conexão direta continua sendo usada quando é possível.
- Quem transmite pelo Brave é avisado no painel e recebe a dica para liberar a conexão direta.
- macOS: quando o Chromium não publica endereços (mDNS), a conexão direta ainda é tentada pelos caminhos de quem assiste antes de trocar para a retransmissão.
- Safari 27: as estatísticas da conexão podiam ficar sem resposta e travar as checagens; agora têm tempo limite.

### Novo
- Tela de quem assiste mostra as **etapas** da conexão e, se algo travar, o que fazer e **📋 Copiar diagnóstico** (sem PIN, chave ou sala).
- Painel destaca quem está há mais de 15 s conectando.
- **Celular**: um toque mostra/esconde os controles, dois toques = tela cheia, botões grandes embaixo, área segura do iPhone, paisagem na tela cheia, tela do PIN maior.
- Estudo `docs/ESTUDO-APLICATIVO-NATIVO.md` (CMMI DAR): Rust/Go/C#/Tauri/Electron × web; decisão de manter a web e plano por fases.
- Testes `brave.test.js` (WebRTC restrito em navegador real) e `celular.test.js` (Pixel 7 e iPhone 13 com toque).

## 2.6.0 — 2026-11-04

### Desempenho (medições em `docs/DESEMPENHO.md`)
- **Codificação compartilhada**: a partir de N pessoas (padrão 2, ajustável), quem entra recebe pela retransmissão, que codifica uma vez para todos. Com 5 pessoas: memória 1783 → 892 MB.
- **Prioridade "Leve" (padrão)**: placa de vídeo primeiro; sem ela, o codec mais leve (H.264, ~20% menos processador que o VP9). "Mais nitidez" mantém o VP9.
- **Captura só da resolução necessária** (ex.: 1080p num monitor 4K); subir a qualidade ao vivo continua funcionando, com verificação.
- Pré-visualização e detector de tela preta pausam com o painel em segundo plano.
- Servidor: sem cópias repetidas ao juntar pacotes, pacote montado uma vez para todos, máscara do WebSocket em blocos de 32 bits (coletas de lixo 2,6 → 0,6/s com 20 pessoas).
- Painel mostra se cada pessoa recebe vídeo codificado pela **placa de vídeo** ou pelo **processador**.
- Teste de desempenho do servidor (`desempenho.test.js`) e ferramentas de medição em `bench/`.

### Som (`docs/SOM-POR-PROGRAMA.md`)
- **Só o som do programa compartilhado** (Chrome/Edge 141+): ao escolher uma janela, vai só o som dela; sons do próprio painel ficam de fora.
- **Somar microfone ou outro dispositivo** (cabo virtual, mixagem estéreo, placa de captura), com volume próprio e botão para ligar/desligar ao vivo — também no Firefox e no Safari.
- Avisos claros quando a janela escolhida vem sem som.

## 2.5.0 — 2026-10-30

### Corrigido
- **Salvar as configurações durante a transmissão não interrompe mais nada.** Escolher "Máxima (original)" ao vivo pedia ao navegador para recapturar a tela em resolução maior, o que congelava a imagem (e em alguns PCs encerrava a captura e a transmissão). Agora a tela é capturada já na resolução nativa e a qualidade é ajustada só no envio, na hora.
- Mudanças na captura (ex.: 30 → 60 quadros/s) são conferidas e desfeitas sozinhas se a imagem parar.

### Novo
- As configurações valem **nos dois lados**: quem assiste é avisado da nova qualidade; ligar a **Máxima segurança** passa quem assiste para a retransmissão na hora, e voltar ao modo padrão retoma a conexão direta.
- Trocar o tipo de link durante a transmissão fica para a próxima (não derruba quem assiste).
- Se a captura da tela parar, a transmissão **não fecha**: quem assiste vê "pausada" e aparece "Escolher a tela de novo".
- **Compatibilidade com Chrome, Edge, Brave, Opera, Firefox e Safari** (inclusive iPhone/iPad e Android para assistir): detecção de recursos, codec negociado entre todos que assistem, retransmissão e som no Firefox/Safari, "toque para ativar o som", tela cheia no iPhone, avisos do que cada navegador não faz. Ver `docs/NAVEGADORES.md`.
- Workflow **navegadores**: testes reais em Firefox, WebKit, Edge, Chrome, Brave e no **Safari de verdade** (macOS), a cada envio e toda semana.

## 2.4.1 — 2026-10-29

### Novo
- `docs/ANTI-CHEAT-E-ANTIVIRUS.md`: o que Vanguard, Easy Anti-Cheat, VAC, BattlEye e FACEIT procuram e por que o TelaLink não se parece com isso; cuidados de uso (ghosting).
- Teste automático (`anticheat.test.js`) que reprova a versão se aparecer: executável/driver/módulo nativo, código que mexa em outros processos, memória, teclado ou mouse, programa fora da lista fixa, pedido de administrador, janela escondida ou execução de código decodificado.
- Aviso se o TelaLink for aberto como administrador; servidor e túnel com prioridade abaixo do normal (não disputam processador com jogos).
- Dica de uso com jogos em ⚙ Configurações.

## 2.4.0 — 2026-10-29

### Novo
- **Instalação automática**: na primeira vez, o `Iniciar.bat` (e o `iniciar-mac-linux.sh`) baixa sozinho o **Node.js** e o **cloudflared** oficiais para a pasta `.runtime`, sem administrador; cada download exige **SHA-256** da lista oficial e **assinatura digital** do fabricante. Testado com downloads reais nos 3 sistemas, toda semana.
- **QR code do convite** para abrir no celular.
- **Novo PIN** e aviso de tentativas de PIN erradas.
- Aviso quando o **endereço do link muda** (o serviço gratuito troca de tempos em tempos), com link e QR atualizados.
- Relógio "ao vivo", título da aba com o número de pessoas, avisos (com som opcional) de entrada e saída, confirmação antes de fechar a aba.
- **Reconexão automática** de quem assiste; com conexão direta, a imagem continua mesmo se o servidor/link cair.
- **Tema claro** automático e ícone próprio.

### Segurança (auditoria completa: `docs/AUDITORIA-DE-SEGURANCA.md`)
- Erros de PIN **pausam** a sala por 5 min em vez de travá-la para sempre (impede derrubar a transmissão só com o link).
- Limites de conexões por IP, de mensagens por conexão e de tempo sem entrar em sala; ping de vida.
- IP confiável conforme o provedor do túnel (não dá para forjar `X-Forwarded-For`).
- Túnel SSH não oferece mais as **chaves SSH pessoais** ao servidor nem lê `~/.ssh/config`.
- cloudflared com configuração isolada (um `config.yaml` pessoal não interfere).
- Ações do GitHub Actions fixadas por SHA; cabeçalhos de segurança ampliados.
- Se um navegador futuro recusar o ajuste de banda no SDP, a conexão segue sem ele.

### Documentação
- `docs/RISCOS-LEGAIS-E-CONTINUIDADE.md`: LGPD, direitos autorais, Marco Civil, criptografia, licenças, termos dos serviços de link, bloqueios possíveis e plano B.
- `THIRD-PARTY-NOTICES.md`.

## 2.3.0 — 2026-10-28

### Corrigido
- **Imagem em 360p para quem assiste**: a transmissão começava com ~0,3 Mbps (padrão do navegador) e ficava em 640×360 por cerca de 15 s; o modo "movimento" ainda reduzia a resolução primeiro. Agora começa com banda alta e chega em **1080p em ~2 s** (medido em teste).
- Trocar a qualidade durante a transmissão podia encolher a imagem duas vezes (ex.: 720p virava 480p). Agora a escala é calculada sobre a altura real dos quadros.
- Captura limitava a largura a 16:9, cortando a resolução de monitores ultralargos.

### Novo
- Qualidades **Máxima (original, até 4K)**, **Muito alta (1440p)**, Alta (1080p), Média (720p), Econômica (480p) e Automática (até 1080p); banda maior em todas (ex.: 1080p até 8 Mbps, 4K até 25 Mbps; 60 qps ganham +50%).
- **Limite de internet usada** ajustável (2 a 30 Mbps) em ⚙ Configurações.
- Codec escolhido pelo que o PC codifica **por hardware** (VP9/H.264/AV1), senão VP9.
- **Retransmissão**: H.264 ou VP9 por hardware quando disponível (VP8 como reserva), banda adaptativa (reduz rápido, sobe devagar) e resolução conforme a banda no modo automático.
- **Indicador de qualidade**: quem assiste vê "1080p · 30 qps · 6,2 Mbps"; o painel mostra o mesmo por pessoa, com o codec e o motivo quando há limitação (internet ou processador).

## 2.2.0 — 2026-10-28

### Novo
- **Transmitir em 3 cliques**: abrir, escolher **Minha tela** ou **Imagens**, e o convite (link + PIN) já vai copiado.
- **Link externo sem instalar nada**: túnel SSH (localhost.run) com o `ssh.exe` do Windows, verificado pela assinatura da Microsoft. O Cloudflare continua disponível e é preferido quando instalado.
- **Controles ao vivo**: pausar, som/volume (0–200%), qualidade (Automática/Alta/Média/Econômica), trocar fonte sem derrubar ninguém, trancar sala e remover pessoa.
- **Modo imagens**: fotos e prints como slides, com ◀ ▶ e adição a qualquer momento.
- **Quem assiste**: volume, mudo, Caber/Preencher/Tamanho real, janela flutuante, tela cheia e atalhos; preferências lembradas.
- **⚙ Configurações** simples (qualidade, quadros, tipo de conteúdo, som, segurança, link externo); TURN foi para "Opções avançadas".

### Segurança
- O túnel aponta para uma **porta externa dedicada**; tudo que chega por ela é tratado como externo (painel, configurações e papel de host bloqueados).
- `ssh` só é usado com assinatura Microsoft válida; chave do servidor gravada no primeiro uso (`accept-new`) em arquivo próprio.

### Corrigido
- Áudio da retransmissão em PCs com 44,1 kHz (agora o áudio é gerado a 48 kHz, aceito pelo Opus).

## 2.1.0 — 2026-10-28

### Novo
- Painel mostra o quadro **Conexão e segurança** (modo, TURN cadastrado, consumo do mês) com botão **Configurar**.
- **Testar conexão** salva o que está na tela e explica o motivo da falha (credencial recusada, servidor inacessível, sem resposta).
- Testes de navegador real da tela de cadastro, para cada método (Cloudflare, coturn, usuário/senha), contra um servidor TURN de teste com autenticação real.
- Laboratório de redes isoladas aprovado: outra casa (direta, ~2 s), VPN, empresa e 4G/CGNAT (retransmissão, ~3–6 s).

### Alterado
- Espectador troca para a retransmissão em ~4 s quando nenhuma tentativa de conexão direta é respondida (antes 12 s).

## 2.0.0 — 2026-10-28

### Novo
- **Criptografia de ponta a ponta**: chave de 256 bits no fragmento do link; sinalização e retransmissão cifradas com AES-256-GCM (HKDF-SHA-512), com anti-replay.
- **Retransmissão pelo link**: quando a conexão direta não é possível (VPN, empresa, 4G/CGNAT), vídeo VP8 e áudio Opus passam pela própria conexão https, cifrados. Troca automática em ~2,5 s quando não há caminho WebRTC.
- **Modo Máxima segurança** (sempre retransmissão cifrada, resistente a computação quântica).
- **Tela "Conexão e segurança"**: TURN opcional (Cloudflare, coturn próprio, usuário/senha), descrições e nível de segurança de cada opção, botão de teste e trava de consumo mensal.
- **Detector de tela preta** com orientação (YouTube em "Janela" → usar "Aba"; DRM não é contornado).
- Escolha do tipo de conteúdo (movimento × texto) e opções de captura melhores.
- Painel mostra o caminho usado por cada espectador.
- **Laboratório de redes isoladas** no GitHub Actions (casa, empresa, CGNAT, VPN).
- Documentação de qualidade: arquitetura, ameaças (STRIDE), requisitos com rastreabilidade, plano de testes, processo.

### Segurança
- PIN guardado como HMAC-SHA-512 com chave por sala.
- Credenciais TURN temporárias, entregues só após o PIN; limite de 50 espectadores por sala.
- Content-Security-Policy estrita; páginas sem script inline.
- Configurações fora do projeto, segredos com DPAPI.

### Alterado
- `cloudflared` deixa de ser embutido: instalação pelo winget e verificação da assinatura digital da Cloudflare (resolve alerta de antivírus). Tenta HTTP/2 quando a rede bloqueia QUIC.
- Projeto renomeado para **TelaLink**.

## 1.1.0 — 2026-10-28
- Link externo via Cloudflare Quick Tunnel; painel restrito ao PC local; proteções anti-força-bruta.
- Correção: `Iniciar.bat` fechava sozinho (caracteres `<` `>` em `echo`).

## 1.0.0 — 2026-10-27
- Primeira versão: compartilhamento de tela por WebRTC com link + PIN.
