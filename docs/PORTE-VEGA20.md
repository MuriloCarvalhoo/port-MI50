# Porte para a Radeon Pro VII / MI50 (Vega 20)

Este documento registra o que foi feito, medido, descartado e aprendido ao levar o VIctory para uma
placa Vega 20 no Linux. Ele cobre de 26/11/2026 a 06/12/2026.

- **Máquina:** 2x Xeon E5-2680 v4 (28 núcleos, 2 nós NUMA, placa-mãe X99), Radeon Pro VII / MI50
  (Vega 20, gfx906, 16 GB), Linux com RADV, Proton e vkd3d-proton.
- **Meta:** o jogo com imagem real do mundo, personagem jogável, a 30 FPS.
- **Estado:** o mundo desenha com 0 pipelines recusados na preparação. O FPS no mundo fica entre 9 e 14.
  A meta de 30 FPS não foi atingida.

Convenções: **(hipótese)** marca o que não foi provado. Os números valem para o build e a cena citados.
A cena muda de rodada para rodada. Os passos são citados pelo assunto, não por hash, porque o histórico
local foi condensado num commit.

---

## 1. Origem e licença

- Esta árvore deriva do [lobomfz/VIctory-xmem](https://github.com/lobomfz/VIctory-xmem), sob GPL-3.0
  (arquivo `LICENSE`). O crédito do código base é dos autores do upstream.
- A base é o `main` do upstream até 05/12/2026 (commit `8c4e6633`).
- O porte acrescenta três traduções que a Vega 20 exige: meia onda, emulação de mesh shader e
  baricêntricas por canto. Acrescenta também correções, chaves de experimento e ferramentas de medida.
- Nada do jogo está no repositório. Vale a regra nº 1 do `.gitignore` e do `cargo xtask policy`.

---

## 2. Resumo

- O porte teve duas fases. A **fase 1** (26 e 27/11) usou outra base, o `VIctory-7900XTX`, com Proton.
  A **fase 2** (01/12 em diante) usa esta base, o `VIctory-xmem`, que tem memória unificada por RADV
  com patch.
- A fase 1 levou os pipelines recusados de 244 (compute) e 137 (baricêntricas) para 0. O jogo ficou em
  cerca de 1 FPS. A causa medida foi o `wineserver`: 98,43% da CPU dele em `is_valid_view_addr`.
- A fase 2 trouxe para o xmem a meia onda, a emulação de mesh e as baricêntricas por canto. As recusas
  na preparação caíram de 916 em 2.743 para 0. O mundo passou a desenhar.
- FPS no mundo na fase 2: cerca de 4, depois 10,8 com a fila de draws de mesh em lote, depois 11 a 14.
  Com FSR 4 de PC (render 960x540): 14 a 14,7.
- O quadro de 75 a 100 ms fica dividido entre a cadeia de CPU do próprio jogo e a placa
  (`gpu_busy` 92–94%). Nenhum experimento de GPU de 02/12 mudou o FPS além do ruído.

---

## 3. O que a Vega 20 não tem e como o porte traduz

| Falta na Vega 20 | Efeito sem tradução | Tradução no porte |
|---|---|---|
| Onda de 32 (a placa só tem onda de 64) | 917 erros `Required WaveSize range [32, 32], but supported range is [64, 64]` | **Meia onda:** a onda de 32 roda em metade de uma onda de 64 |
| Mesh shader | Todo pipeline de mesh é recusado | **Emulação:** o mesh vira compute que grava num buffer, e um vertex shader de passagem desenha o resultado (`docs/mesh-emulation.md`) |
| Baricêntricas nativas | 137 pipelines recusados | **Baricêntricas por canto:** pelo vertex shader do mesh emulado e por um geometry shader de passagem |

Sem as três, cerca de 920 a 950 pipelines são recusados e o mundo fica preto. O log mostra FPS alto e
falso (cerca de 34) nessa situação.

A placa também não tem MFMA nem FP8. Isso não afeta o jogo. Afeta o FSR 4 de Xbox, que é recusado.
O FSR 4.1.2 de PC roda.

---

## 4. Linha do tempo

### 4.1 Referência de outro PC (23 a 25/11)

As medidas originais do `VIctory-7900XTX` são de um i9-12900K com RX 7900 XTX no Windows 11. Elas não
valem para a Vega. Servem de referência de arquitetura: no console, CPU e GPU dividem a memória. No PC,
tudo que um lado escreve e o outro lê precisa ser notado e movido. Os custos grandes são notar escritas,
mover e esperar.

### 4.2 Fase 1: Proton sobre o VIctory-7900XTX (26/11)

Proton Experimental, vkd3d-proton 3.2.0.

| Passo | Medida |
|---|---|
| Lançador do Proton e scripts de rodada | mundo aos 239 s, sem queda |
| Compilador de shader da Microsoft (`VICTORY_D3DCOMPILER`) | draws por quadro de 24–217 para 250–1.100 |
| Meia onda | compute recusado: 244 → 0 |
| Emulação de mesh shader | 775–2.620 draws por quadro. A cena de abertura aparece |
| Baricêntrica lida como 0 | **refutado:** 137 pipelines seguiram recusados. Era descartar, não traduzir |
| Baricêntricas reais (vertex shader do mesh emulado e geometry shader de passagem) | recusados: 137 → 0 |
| Construtor de ray tracing (`VICTORY_BVH_BUILDER=1`) | 53 de 53 programas. Descartes de 540 para 1 por quadro. Quadro de 2,2 a 8,5 s. VRAM em 12,9 GB |
| Cache de shaders pela fonte do tradutor (`VICTORY_SHADER_KEY=source`) | 25.790 shaders em 306 s com 28 núcleos. Cache de 919 MB. 195 contêineres sem programa não traduzem |
| Log por função (`VICTORY_FNLOG`) | ver as medidas abaixo |

Medidas da fase 1:

- Quadros de 1.863 e 6.338 ms. **A placa fica parada de 85 a 96% do quadro.**
- `GetWriteWatch` leva de 1,5 a 5 ms por chamada no Wine. No Windows leva de 30 a 70 µs.
- Em 128 s, as chamadas ao sistema sobre a memória do jogo somam cerca de 425 s de thread.
- O `wineserver` gasta 98,43% do tempo em `is_valid_view_addr`. Essa função percorre uma lista ligada
  de todas as views a cada `map_view`. Havia 28.695 views aos 15 s de mundo e 61.781 aos 55 s. 99,9%
  delas tinham 64 KiB. O kernel tinha só 4.271 mapeamentos para as mesmas views.
- Havia 649 perguntas de write watch por quadro.
- Resultado geral: cerca de 1 FPS, com preparo de 960 a 1.975 ms por quadro.

### 4.3 Fase 1: views diretas (27/11)

- Medida fora do jogo: 60.000 views de 64 KiB custam 18,33 s pelo Wine (de 100,5 a 515,7 µs cada,
  crescendo) e 0,23 s pelo `mmap` do Linux (3 a 4 µs, sem crescer).
- A seção passou a ser um `memfd` do port. O Wine abre o `memfd` e faz dele uma seção Win32. Os bytes
  são iguais nos dois lados.
- Com `VICTORY_DIRECT_VIEWS`: 9,0 a 9,9 µs por view até 60.000 views. No teste de mapeamento, 42.667
  contra 18.261 mapas por segundo.
- No jogo, com a chave ligada: mundo aos 78 s, quadros de 555 a 1.548 ms. A rodada de comparação com a
  chave desligada não foi registrada.

### 4.4 Troca de base para o xmem (01/12)

- Motivo: o xmem roda nesta placa sem cópia de memória por quadro. Ele usa 196 mapeamentos no lugar de
  61.000 views. Mas recusava 916 de 2.743 pipelines por falta de meia onda, mesh e baricêntricas.
- Portados: meia onda, emulação de mesh e baricêntricas por canto.
- 304 testes do `victory-shader` passam. O `cargo check` do build de Windows passa.
- Primeira rodada: **2.743 de 2.743 pipelines, 0 recusados.** 25.694 shaders traduzidos, 195 não
  traduzem.

### 4.5 Fase 2: o jogo no mundo (01/12)

- O `main` do xmem na Vega: 918 pipelines recusados, tela preta com legendas e som.
- `VICTORY_OUTPUT=1920x1080` e `VICTORY_SKIP_BINK=1` no `run.conf`.
- Controle de PS4: `DisableHidraw=1` no registro do prefixo. A tela de salvamento automático só
  aceitava o botão A do controle (issue #73 do upstream).
- `CONSOLE=series-s`: mundo preto. A DLL de FSR do Xbox é recusada pela política. Em 720p, queda
  `0xc0000094`. Revertido nesse dia. Ver 4.7 para o que mudou depois.
- Depois de atualizar o `main`, Mesa e vkd3d foram recompilados por causa de patches novos.
- Quedas `0xc0000005` a cada 3 a 5 minutos. Primeiro atribuídas ao controle, por correlação.
  **Refutado:** sem controle o jogo caiu aos 33 s. A causa era a paginação (`VICTORY_PAGES=1`).
- O jogo saiu de um HD rotacional e foi para um NVMe. `./run.sh shaders` caiu de 90 s para 10 s.
  As quedas continuaram.
- Medida de teto com uma chave temporária que pulava os draws de mesh emulados: **a emulação de mesh
  custava cerca de 200 dos 250 ms do quadro.** Sem esses draws, 21,8 FPS, com a imagem quebrada.
- Ciclo de otimização da emulação de mesh (build de diagnóstico, tela virtual, 60 s no mundo):

| Etapa | Quadro | FPS | GPU ocupada |
|---|---|---|---|
| Antes (outra cena) | ~250 ms | ~4 | 99–100% |
| Fila de draws em lote: os passes primeiro, os draws depois de uma barreira | 125 ms | 8,0 | 80% |
| Reserva do rascunho por pipeline (2x o maior visto, mínimo de 16 grupos) | 107 ms | 9,4 | 75% |
| Cada draw na fila guarda viewports, scissors, fator de blend, referência de stencil e limites de profundidade | 93 ms | 10,8 | 82% |
| A própria placa coloca os grupos no rascunho | — | — | 0 recusados, nenhuma tabela cheia |

- Medida de 90 s no mundo, sem FSR: estável entre 11,4 e 13,5 FPS (74 a 88 ms). Média 11,0. Pior 2,3.
- Com FSR 4 de PC (`VICTORY_FSR_4K=performance`, render 960x540, FidelityFX 4.1.2, perfil Series X) e
  pipelines preparados: 13,8 a 14,7 FPS (68 a 72 ms). Espera pela placa 67 ms. Preparo 45 ms. 3.413
  draws de mesh por quadro, a 19,7 µs cada.
- Um quarto dos pixels rendeu só cerca de 2 FPS. O limite está na geometria, não no preenchimento.
- `./run.sh warm`: 784 s. 94.078 de 94.213 pipelines em disco. 135 recusados, sem causa investigada.

### 4.6 Perfil e experimentos de GPU (02/12)

- Medida no mundo: de 9,6 a 12,5 FPS. Média 11,7, picos de 17,5.
- **Causa da queda com `VICTORY_PAGES=1`:** em `lazy::retire`, o `VirtualProtect(PAGE_NOACCESS)` do
  Wine devolve "Acesso negado", mas deixa a página sem acesso mesmo assim. A tabela continuava marcando
  a página como real e o tratador ignorava a falha. Correção: consultar a proteção real depois da falha.
- Paginação com a correção, 40 s no mundo:

| Configuração | FPS | Quadro | Preparo | Cópias | GPU ocupada |
|---|---|---|---|---|---|
| `VICTORY_PAGES=0` | 11,7 | 93 ms | 50 ms | 38 ms | 93–99% |
| `VICTORY_PAGES=1` | 11,1 | 90 ms | 19 ms | 8,8 ms | 80% |
| `VICTORY_PAGES=1`, preso ao nó NUMA 1 | 10,4 | 96 ms | 18 ms | 7,3 ms | 88% |

- Banda: PCIe 3.0 x16 (limite da X99). O ReBAR cobre os 16 GB. Nada a ajustar.
- `VICTORY_RT_STAMPS=1`: cerca de 55 ms de `Dispatch` de compute por quadro, em cerca de 3.100
  dispatches. Em cena pesada: 968 shaders de compute, 101 ms de compute, 7 FPS.
- `VICTORY_PACK_GROUPS=1` (dois grupos de até 32 threads num grupo de 64): o shader `512416d975ace48b`
  foi de 44,7 para 47,2 µs por dispatch. 80% dos dispatches têm um grupo só. **Sem ganho.**
- `VICTORY_UAV_BARRIERS=0`: imagem toda quebrada. Serve só para medir teto.
- `perf` (276 mil amostras, 10,2 FPS): nenhuma thread passa de 68%. Cerca de 55 ms por quadro iam em
  copiar cerca de 50 MB da memória do jogo via `ReadProcessMemory` (`copy_mapped`), a 0,9 GB/s.
- `VICTORY_TIMELINE`: cadeia do quadro de cerca de 82 ms. Cerca de 34 ms em código do jogo numa thread
  que também decodificava Opus (cerca de 12 ms por quadro) em `XApuEnqueueCommand`.
- `VICTORY_APU_ASYNC=1`: o Opus vai para uma thread por conexão. A thread do jogo caiu de 28% para 1%
  de tempo no port. O FPS foi de 10,4 para 9,0, dentro do ruído (5 a 16 FPS).
- Governador `performance` no lugar de `schedutil`: 10,3 a 10,4 FPS. Sem ganho. Os núcleos já estavam
  em 2,7 a 2,8 GHz.
- `VICTORY_RT_STAMPS_GAPS=1`: cerca de 5.000 intervalos entre dispatches, média de 1,1 µs, 96% abaixo
  de 2 µs. Total de cerca de 6 ms por quadro. O tempo está dentro dos shaders (cerca de 15 µs por
  dispatch), não entre eles.
- Merge do `main` com a mudança "pull" do upstream: `preparing` de cerca de 65 para 19 ms, `copy` de
  cerca de 51 para 6 ms. FPS 9,0. `gpu_wait` 36 ms. GPU 87%.
- ISA dos shaders mais caros:

| Shader | ms por quadro | Instruções | VGPR (ondas por SIMD) | Com os atalhos de float |
|---|---|---|---|---|
| `4a05640ec16718ad` | 10,7 | 3.984 | 64 (4) | 2.696 instruções, 48 VGPR |
| `512416d975ace48b` | 9,9 | 24.229 | 84 (3) | 15.446 instruções, 64 VGPR |
| `1ea7e2dbf731c8dc` | 5,4 | — | — | pede WaveSize 32. O `translate` não gera pipeline |
| `5b6eed17c131f881` | 3,2 | 5.137 | 256 (1) | 3.383 instruções, VGPR segue em 256 |
| `f8425d3c03df62a0` | 2,1 | 1.056 | 84 (3) | igual |

- De 30 a 36% das instruções eram a multiplicação "legacy" (0 vezes qualquer coisa dá 0), emulada com
  `v_and`, `v_min_u32`, `v_cmp_lg_i32` e `v_cndmask`. Só no `512416` são 2.068 comparações com zero.
- O atalho `rdna_float` já existia, mas só ligava com onda mínima de 32. Os testes
  `rdna_forms_give_what_the_spelled_out_ones_give` e `v_mul_legacy_f32_treats_denormals_as_zero`
  passaram na Vega 20. O porte ligou os atalhos em toda placa AMD.
- Resultado por dispatch: `512416` de 37,0 para 31,6 µs (−15%). `5b6e` de 66,4 para 61,4. `4a05` de
  42,1 para 37,7. FPS de 9,8 para 9,6, dentro do ruído.
- (hipótese) Toda conta de float vem marcada `precise`, e o RADV não funde `mul` com `add`.
- Cache: cada configuração de flags tem a sua pasta de shaders. Cada rodada apaga em segundo plano as
  pastas das outras configurações. Antes havia 14 GB acumulados.
- Erro registrado: rodar logo depois de trocar flags, sem `./run.sh warm`, deu 0,2 FPS. A placa ficou
  98% parada, porque o jogo compilava pipelines durante a rodada.

### 4.7 Rodadas depois do merge do `main` de 02/12

O merge trouxe 20 commits do upstream (chaves de detalhe do motor, menu F1, `VICTORY_SKIP_INTRO`), sem
conflito. Build de diagnóstico do zero em 1 min 17 s. `./run.sh warm`: 90.150 pipelines em 414 s, 131
recusados pelo host. Todas as rodadas: monitor real, 60 s no mundo, `VICTORY_RT_STAMPS=1`.

| Rodada | FPS médio | Espera pela GPU | Compute do jogo por quadro | Observação |
|---|---|---|---|---|
| Series X, sem aquecer | 1,0 | — | — | inválida: 654 a 1.537 pipelines sendo feitos |
| Series X | 7,8 | 119,5 ms | 55–107 ms em 3.000–6.100 dispatches | ainda 442 pipelines sendo feitos na janela |
| Series X, detalhe reduzido (`VICTORY_LOD_SCALE=0.35`, `VICTORY_SMALL_CULL=2.5`, `VICTORY_VEHICLE_LOD_BIAS=0.5`) e `VICTORY_FSR_4K=performance` | 8,8 | 104,6 ms | 46–99 ms em 2.550–6.100 | render 960x540 |
| Series X, `VICTORY_UAV_BARRIERS=0` | 7,4 | 119,0 ms | 43–91 ms em 2.300–5.650 | imagem quebrada |
| Series S, `VICTORY_FSR_HOST=1` | 8,1 | 111,7 ms | 44–82 ms em 2.200–4.500 | FSR 4.1.2 de PC, de 1280x720 para 1920x1080. 4.171 draws de mesh por quadro. Sem queda |

- **Refutado: as barreiras do jogo como causa do compute caro.** Sem elas, o compute por quadro e a
  espera pela GPU ficam iguais. O custo está em cada dispatch (cerca de 16 µs).
- **O perfil Series S entra no mundo com `VICTORY_FSR_HOST=1`.** Sem a flag dava mundo preto. Não houve
  ganho de FPS. Não conferido: se a imagem estava correta na tela.
- Detalhe reduzido com FSR 4 `performance`: +1 FPS, dentro do ruído entre rodadas.
- As rodadas no monitor real deram de 7 a 9 FPS. As de tela virtual da tarde deram de 9,8 a 10,6.
  Causa não investigada (cena, merge ou compositor).

### 4.8 Tempo por função (02/12)

O crate `victory-fnlog` veio da fase 1. Ele põe um `enter!` em 5.470 funções por script. É uma sonda
e fica fora do commit. O que mudou em relação ao original:

- Cada thread soma as próprias chamadas numa tabela só dela, sem trava e sem heap. Uma thread à parte
  grava as somas. A versão com uma linha por chamada perdia quase tudo: 9,1 bilhões de registros
  perdidos em 60 s, cerca de 150 milhões de chamadas por segundo.
- Um arquivo de gatilho liga a medida só durante a janela dentro do mundo.
- 134 funções de menos de 60 ns e mais de 5.000 chamadas por quadro ficaram sem `enter!`. Elas eram
  71% das 9,06 milhões de chamadas por quadro. O tempo delas conta como próprio de quem chama.

Custo da medição (Series X, cache quente, monitor real, 60 s): com as 5.470 funções, 80,2 ms com a
medida desligada contra 93,5 ms ligada. Sem as 134 curtas, 81,5 ms contra 88,4 ms, com 2,67 milhões de
chamadas por quadro e 0 perdidas.

### 4.9 Tempo na placa por trecho da lista (02/12)

Sonda fora do commit: o `rtstamps` abre um par de carimbos a cada troca de tipo de trabalho na lista.

A sonda completa (um par por dispatch) pesa: os carimbos somam 92,6 ms por quadro em 11 threads. Os
122 ms de quadro medidos com ela não servem de referência. O modo leve carimba só os trechos de lista e
não tem custo mensurável: 75,6 ms contra 73,8 e 76,9 ms sem carimbos.

Series X, monitor, 60 s, cache quente, modo leve, ms por quadro na placa:

| Trecho | ms por quadro |
|---|---|
| Dispatches de compute do jogo | 36,4 |
| Mesh emulado, passes de compute | 15,2 |
| Mesh emulado, draws | 10,1 |
| Draws do jogo | 6,2 |
| Cópias, clears e barreiras | 1,7 |
| Troca de alvo | 0,2 |
| **Soma** | **69,8 de 81,5 ms de quadro** |

- O compute do jogo não tem um shader dominante. São 743 shaders de compute distintos e 3.114
  dispatches por quadro. 576 shaders rodam uma vez por quadro e somam 19,7 ms. Nenhum dispatch custa
  menos de 4,3 µs. Três shaders passam de 1 ms por dispatch (5,4 ms no total).
- O mesh emulado custa cerca de 25 ms por quadro (passes mais draws), para cerca de 4.780 draws.
- A thread que submete espera no limite de 256 listas (`relay_wait`): 38,75 ms no Series X e 35,24 ms
  no Series S. A CPU espera a placa.
- **Refutado de novo, com a sonda leve: barreiras de UAV como custo do compute.** Com barreiras,
  compute de 35,6 ms e quadro de 75,6 ms. Sem barreiras, 38,8 ms e 78,7 ms.
- Dúvida: sobram 11,7 ms entre a soma e o quadro. Não medido: fila COPY, present e intervalo entre
  listas.

Fila de compute do jogo:

- O jogo cria uma fila de compute e submete nela 6.200 de 192.409 listas (3,2%, cerca de 14 por
  quadro). O port roda tudo numa fila DIRECT.
- Tempo na placa por quadro: dispatches em listas DIRECT 29,7 ms. Dispatches em listas de compute
  5,8 ms.
- **Teto de rodar a fila de compute do jogo em paralelo: 5,8 ms por quadro** (de 75,3 para 69,5 ms no
  melhor caso). Não resolve sozinho.

### 4.10 Sondas no RADV (02/12)

Sonda temporária em `src/amd/vulkan/radv_cmd_buffer.c`, fora do commit. Cada troca de driver esfria o
cache: o `warm` seguinte levou 590 s.

- Esperas de compute do driver: 1.674.598 em 9.699.328 dispatches (17%, uma a cada 5,8). Com
  `VICTORY_UAV_BARRIERS=0`: 11%, e o compute do jogo não muda (31,2 contra 30,6 ms).
  **Refutado: as esperas do driver como custo do compute.**
- **Tirar todas as esperas trava a placa:** `ring gfx timeout`, reset do anel e
  `device removed 0x887A0005`. Não repetir.
- Pré-carregamento do shader de compute (`radv_emit_compute_prefetch`, CP DMA sem teto de tamanho em
  GFX9): sem ele, a soma dos trechos cai de 70,3 para 66,3 ms. Ganho de cerca de 4 ms, com uma rodada
  de cada. Não seguido.
- Aberto: se dispatches seguidos rodam em série ou juntos na placa. Teste proposto: forçar espera
  depois de todo dispatch.

### 4.11 Comparação com o fork larp-amd (06/12)

O `larp-amd` é outro fork do VIctory, com um fix para RX 6000 (`heap_first_lane`).

- **Resultado na Vega 20: tela preta no mundo.** O título da janela mostra de 15 a 28 FPS com 340 a
  470 draws por quadro. O jogo descarta de 370 a 850 draws por quadro sem pipeline.
- Recusas: 2.165 pipelines de compute com `0x80070057` e todo pipeline de mesh. O larp não tem
  emulação de mesh.
- As 2.165 recusas são 912 programas distintos. (hipótese) O larp supõe que um host de onda 64 também
  roda onda 32. A Vega 20 só tem 64. A meia onda deste porte resolve esse caso.
- O fix de RX 6000 não muda nada no RADV. Ele lê o índice do heap com `WaveReadLaneFirst`, e o ACO já
  faz isso com todo descritor não marcado como não uniforme. O fix contorna um defeito do driver AMD
  do Windows. Ele trata travamento, não FPS.
- As duas árvores não têm história git em comum. Portar algo de lá é cópia manual.
- As correções de jogo do larp (missão do barco, primeira pessoa, mouse no mapa) não foram portadas.
  Nenhuma muda FPS. A da missão do barco tira objetos da lista do quadro. Se entrar, entra como dívida.

### 4.12 Merge do `main` de 05/12 (06/12)

O `main` do upstream estava 406 commits à frente. O merge teve 4 conflitos, resolvidos mantendo os dois
lados:

- `list.rs`: a forma nova do upstream (barreiras sem `Vec`) com a chave `VICTORY_UAV_BARRIERS`.
- `apu.rs`: a thread própria do `VICTORY_APU_ASYNC` com o rascunho de PCM reaproveitado do upstream.
  A thread ganhou um rascunho próprio.
- `bitcode.rs` e `lower.rs`: funções e campos de teste dos dois lados.

O merge não desfaz nada do porte. Todas as linhas dos commits próprios continuam na árvore. O upstream
passou a tratar onda de 32 em programas de pixel num host de onda 64. A meia onda deste porte cuida do
compute. Os testes de meia onda passam.

Aceitação: `./run.sh warm` fez 99.093 de 99.242 pipelines em 742 s, com 148 recusados pelo host. Antes
do merge eram de 131 a 173. O tradutor foi da versão 12 para a 21, então tudo foi traduzido de novo.

Testes do tradutor na placa, com
`PKG=victory-shader PROFILE=diag ./build.sh test --lib -- --test-threads=1`. Os testes desenham na
Vega pelo Wine. Em paralelo o resultado varia e o processo morre. Com uma thread a suíte leva cerca de
190 s.

| Árvore | Passam | Falham |
|---|---|---|
| Antes do merge, como estava | a suíte abortava no meio | 3 testes de baricêntrica travavam a placa |
| Antes do merge, com as 4 correções abaixo | 430 | 4 |
| Depois do merge, com as 4 correções | 469 | 1 |

Correções de teste que entraram:

1. `barycentric_tests/hardware.rs`: o rascunho da emulação de mesh mudou (tabela de grupos no começo,
   depois o pool) e o teste continuou gravando os vértices no começo. O vertex shader lia `2.0` como
   posição do grupo e buscava memória a 1 GiB. Efeito: falha de página e `ring gfx timeout`, 3 por
   execução. O teste agora grava a tabela e passa `b0.y`. O erro era do teste, não da emulação.
2. `emit/host.rs`, `mesh_pipeline_with`: o vkd3d-proton encerra o processo ao criar pipeline com mesh
   shader numa placa sem mesh shader. A função agora consulta `D3D12_FEATURE_D3D12_OPTIONS7` e devolve
   erro. Os testes pulam, como já previam.
3. `wave64_tests.rs` e `waterfall_tests.rs`: pipelines de compute que declaram `WaveSize(32)` são
   recusados na Vega. Os testes pulam com `runs_wave32()`, o mesmo padrão de `valu_tests.rs`.

A falha que sobra é `legacy_multiply_adds_fuse_their_product_and_flush_their_sources`: o caso 0 de
`v_mad_legacy_f32` dá 0, e o esperado é `0xA8800000`. A diferença é antiga e não foi corrigida.

Rodada no mundo depois do merge: build de diagnóstico, monitor real, 60 s no mundo, perfil Series S,
`VICTORY_FSR_HOST=1`, `VICTORY_OUTPUT=1920x1080`, processo preso ao nó NUMA 0.

| Medida | Depois do merge (06/12) | Antes do merge (02/12, Series S, com carimbos) |
|---|---|---|
| Quadro, média | 119,7 ms (8,4 FPS) | 126,6 ms (7,9 FPS) |
| Quadro, mediana de 11 amostras | 84,7 ms (11,8 FPS) | — |
| Preparo | 9,3 ms | 36,6 ms |
| Draws de mesh emulado por quadro | 3.714 | 4.199 |
| Draws descartados por quadro | 251 | 281 |
| Runs encerrados por rascunho cheio | 62,5 | 68,7 |
| GPU ocupada | 82% | — |

- Sem queda e sem `ring gfx timeout`. VRAM até 9,1 GB.
- A média de 119,7 ms inclui um quadro de 553 ms. Com 11 amostras, a diferença de FPS para 02/12 é
  ruído. Os contadores ficam na mesma faixa: o merge não mudou o comportamento da emulação.
- **Não conferido: a imagem.** Não houve captura de tela. O critério de "mundo" foi o do
  `mesh-round.sh` (500 ou mais draws de mesh por quadro).
- Não medido: Series X depois do merge, rodada sem prender ao nó 0 e o Mesa com o patch novo do
  upstream. As rodadas usaram o Mesa compilado em 02/12.
- **Não repetir:** rodar a suíte na placa sem a correção 1. Cada execução trava o anel gráfico 3 vezes.

---

## 5. Estado atual

- Pipelines recusados: 0 na preparação, contra 916 a 952 no `main` sem o porte. De 131 a 173 recusados
  pelo host no `warm` completo, sem causa conhecida. 195 contêineres sem programa não traduzem.
- FPS no mundo: de 9 a 14, conforme a cena e a medida. Com FSR 4 de PC: de 14 a 14,7.
- Ray tracing desligado (`VICTORY_BVH_BUILDER=0`): 14 dos 53 programas do construtor não têm pipeline
  no host.
- Testes do tradutor na placa: 469 passam e 1 falha (`legacy_multiply_adds_fuse_...`). A diferença é
  antiga e não foi corrigida.
- **Dívida:** de 250 a 300 draws por quadro são descartados (`native pipeline missed at first use`,
  422 pipelines distintos numa rodada). Isso fere a regra "traduzir, nunca descartar". (hipótese) São
  os pipelines que o host recusa no `warm`.
- Não conferido: a imagem com `rdna_float` ligado e a imagem do perfil Series S.

---

## 6. Flags e ferramentas

### 6.1 Flags usadas no porte

| Flag | Padrão | O que faz | Resultado na Vega 20 |
|---|---|---|---|
| `VICTORY_PAGES` | 1 | Paginação entre RAM e VRAM | Depois da correção do `lazy::retire` não cai. 11,1 contra 11,7 FPS com `0` |
| `VICTORY_WARM` | 1 | Prepara os pipelines antes de abrir | Com `0` abre logo e trava no começo |
| `VICTORY_BVH_BUILDER` | — | Construtor de ray tracing | `0` nesta base |
| `VICTORY_OUTPUT` | 2560x1440 | Tamanho de saída | `1920x1080` |
| `VICTORY_SKIP_BINK` | — | Pula os vídeos | `1` |
| `CONSOLE=series-s` | Series X | Perfil Series S | Entra no mundo só com `VICTORY_FSR_HOST=1` |
| `VICTORY_FSR_4K=performance` | — | FSR 4 de PC | 14 a 14,7 FPS, render 960x540 |
| `VICTORY_PACK_GROUPS=1` | 0 | Dois grupos de até 32 threads num grupo de 64 | Sem ganho |
| `VICTORY_UAV_BARRIERS=0` | 1 | Tira as barreiras de UAV do jogo | Imagem quebrada. Só para medir teto |
| `VICTORY_APU_ASYNC=1` | 0 | Opus numa thread por conexão | FPS dentro do ruído |
| `VICTORY_RT_STAMPS=1` | 0 | Tempo de GPU por shader | Base das medidas da seção 4 |
| `VICTORY_RT_STAMPS_TOP=<n>` | 12 | Quantos programas listar | — |
| `VICTORY_RT_STAMPS_GAPS=1` | 0 | Soma os intervalos entre dispatches | 1,1 µs em média |
| `VICTORY_TIMELINE` | — | Início e fim de trechos, esperas e quem acordou quem | Cadeia do quadro |
| `VICTORY_RDNA_FLOAT=0` | ligado em AMD | Desliga os atalhos de float | Ligado: −15% no `512416` |
| `VICTORY_HOST_RDNA=1` | — | Só no `translate` | Contagem de ISA |
| `VICTORY_SHADER_SAVE` | — | Salva o shader original e o traduzido | Extração da ISA |
| `VICTORY_KEYS` | — | Teclas programadas, só no build de diagnóstico | Entra no mundo sozinho |
| `DisableHidraw=1` (registro do prefixo) | — | Controle de PS4 como XInput | Controle reconhecido |

As flags só da fase 1 (`VICTORY_DIRECT_VIEWS`, `VICTORY_D3DCOMPILER`, `VICTORY_SHADER_KEY`,
`VICTORY_FNLOG`) não existem nesta base.

### 6.2 Ferramentas

- `./run.sh shaders | warm | play`. O `warm` é obrigatório antes de medir depois de trocar uma flag
  ou recompilar o tradutor.
- `PROFILE=diag ./build.sh` e `tools/mesh-round.sh`: entra no mundo sozinho. Com `SCOPE=` vazio roda
  na sessão real. Sem a variável roda em `gamescope --backend headless`.
- ISA de um shader: `RADV_DEBUG=shaders,nocache victory.exe translate --pipelines Z:<arquivo.cdxil>`,
  seção "After lowering to hw instructions".
- Amostragem: `perf record -F 999 -p <pid>` no processo do jogo com mais threads. Símbolos com
  `llvm-symbolizer --obj=target/x86_64-pc-windows-msvc/diag/victory.exe` (carrega em `0x140000000`).
- Testes de Windows no Wine: `source env.sh` e `PKG=victory-hle ./build.sh test --lib apu`.

---

## 7. Experimentos e veredito

| Experimento | Resultado | Veredito |
|---|---|---|
| Meia onda | compute recusado 244 → 0 | ficou |
| Emulação de mesh | mesh desenha. Custava ~200 de 250 ms | ficou, otimizada |
| Baricêntrica lida como 0 | 137 ainda recusados | refutado |
| Baricêntricas por canto | 137 → 0 | ficou |
| Views diretas por `mmap` (fase 1) | 9 µs contra 100–516 µs por view | sem comparação no jogo |
| Troca de base para o xmem | 916 → 0 recusados. Mundo desenha | ficou |
| HD → NVMe | shaders de 90 s para 10 s. Quedas iguais | ficou. Não era a queda |
| Fila de mesh em lote | 250 → 125 ms | ficou |
| Reserva do rascunho por pipeline | 125 → 107 ms | ficou |
| Estados guardados por draw | 107 → 93 ms (10,8 FPS) | ficou |
| FSR 4 de PC | de 12–13 para 14–14,7 FPS | opcional |
| Correção do `lazy::retire` | `VICTORY_PAGES=1` não cai | ficou |
| Prender ao nó NUMA 1 | 10,4 contra 11,1 FPS | sem ganho |
| `VICTORY_PACK_GROUPS=1` | sem ganho. `4a05` de 37,7 para 60,5 µs | desligado |
| `VICTORY_UAV_BARRIERS=0` | imagem quebrada | só medida |
| `VICTORY_APU_ASYNC=1` | thread do jogo de 28% para 1% no port. FPS no ruído | desligado |
| Governador `performance` | 10,3–10,4 FPS | sem ganho |
| Merge do `main` com "pull" | `preparing` 65 → 19 ms, `copy` 51 → 6 ms | ficou |
| Atalhos de float em toda AMD | `512416` −15% por dispatch. FPS no ruído | ficou |
| Cache por configuração | libera ~14 GB | ficou |
| Fila de compute em paralelo | teto de 5,8 ms por quadro | não feito |
| Tirar o pré-carregamento de compute no RADV | ~4 ms, uma rodada de cada | não seguido |

---

## 8. Refutado

Cada item tem uma execução que o refuta. Os números estão na seção 4.

- **Baricêntrica lida como 0:** não resolveu nenhum dos 137 recusados e descartava informação.
- **Controle de PS4 causando as quedas:** sem controle caiu aos 33 s. A causa era o `lazy::retire`.
- **HD rotacional causando quedas ou tela preta:** as quedas seguiram no NVMe.
- **Os 195 shaders sem tradução causando tela preta:** o porte tem os mesmos 195 com 0 recusas.
- **Perfil Series S como ganho fácil:** entra no mundo, sem ganho de FPS.
- **Laço por índice não uniforme de descritor nos shaders caros:** quase nenhum `v_readfirstlane` na
  ISA.
- **Empacotar grupos:** o custo é latência e dispatches em série, não lanes paradas.
- **Juntar dispatches:** o intervalo entre eles é de 1,1 µs. Teto de cerca de 6 ms por quadro.
- **Barreiras de UAV e esperas do driver como custo do compute:** refutado três vezes (4.7, 4.9, 4.10).
- **Banda de leitura da CPU e NUMA:** sem ajuste possível e sem ganho medido.
- **Governador `performance`:** os núcleos já estavam no turbo de todos os núcleos.
- **Opus fora da thread do jogo como ganho de FPS:** saiu da thread, o FPS não mudou.
- **Resolução como alavanca:** um quarto dos pixels deu cerca de 2 FPS.
- **Fix de RX 6000 do larp-amd como ganho na Vega:** o ACO já faz o que o fix faz.

---

## 9. Aprendizados

1. **Na Vega 20 o primeiro problema é aceitação, não velocidade.** Sem meia onda, mesh emulado e
   baricêntricas, o mundo fica preto com FPS alto e falso.
2. **Contar os pipelines recusados antes de ler o FPS.** Tela preta a 34 FPS não é resultado.
3. **O Wine muda a ordem dos custos.** `GetWriteWatch` custa 30–70 µs no Windows e 1,5–5 ms no Wine.
   O `wineserver` percorre uma lista de views a cada mapeamento. Por isso a memória unificada do xmem
   (196 mapeamentos) foi uma base melhor do que otimizar a fase 1.
4. **O Wine pode mentir no erro.** `VirtualProtect` devolve "Acesso negado" e muda a proteção mesmo
   assim. Depois de uma falha, consultar o estado real.
5. **Medir o teto antes de otimizar.** Pular os draws de mesh mostrou cerca de 200 de 250 ms na
   emulação e guiou o ciclo que levou de 4 a 10,8 FPS.
6. **O gargalo muda de lado.** Depois da fila de mesh, a CPU segurava o quadro. Depois do merge do
   `main`, o quadro voltou a ficar equilibrado. Medir os dois lados antes de escolher onde mexer.
7. **A sonda tem custo, e ele precisa ser medido.** A sonda completa de carimbos inflou o compute de
   36 para 50 ms. O log por função com uma linha por chamada perdia 9,1 bilhões de registros.
8. **Atalho de hardware precisa de teste na placa, não de dedução.** Os atalhos de float só foram
   ligados depois de passar no teste na Vega 20.
9. **Trocar uma flag que muda o tradutor invalida o cache.** Trocar o driver também. Sem
   `./run.sh warm` a rodada sai com 0,2 a 1 FPS.
10. **A/B de FPS com 7 ou 8 amostras é ruído.** Comparar pelo tempo de GPU por shader ou por trecho.
11. **Correlação não é causa.** Controle e disco pareciam causa das quedas. Não eram.
12. **Janela coberta e monitor desligado estragam a medida.** Janela coberta atrasa cada quadro em
    cerca de 1 s. Com o monitor desligado o jogo trava ao iniciar. Usar `gamescope --backend headless`.
13. **16 GB de VRAM é o limite real.** Outro processo que use a placa disputa essa VRAM. Conferir
    `mem_info_vram_used` antes de rodar.
14. **Conferir com `ps` antes de lançar.** Duas rodadas na mesma pasta estragam as duas medidas.
15. **Caminho absoluto em link e configuração quebra ao mover a pasta.** Aconteceu com o link `deps`,
    o ICD do Mesa, o venv do meson e os `build.ninja`.

---

## 10. Regras de trabalho do porte

1. **Traduzir, nunca descartar.** Tudo o que o jogo pede é traduzido para o hardware. Pular draw,
   zerar entrada ou usar substituto não é correção. Se não houver como traduzir agora, vira dívida
   declarada.
2. **Sondas de diagnóstico** levam o prefixo `PROBE_` e saem antes de qualquer commit.
3. **Hipótese descartada** só conta com uma execução que a refute.
4. **Dúvida real fica escrita como dúvida.** Hipótese não vira causa no relatório.
5. **Antes de inventar, comparar** com os forks irmãos e anotar prós e contras de cada um.
6. **Velocidade só vale** com janela visível, cache quente, imagem do mundo e nenhum build em
   paralelo.

---

## 11. Próximos passos e dívidas

1. Compute do jogo (cerca de 36 ms por quadro): `5b6eed17c131f881` usa 256 VGPR (uma onda por SIMD).
   `1ea7e2dbf731c8dc` passa pela meia onda e a ISA dele não foi extraída. Testar a hipótese do
   `precise` bloqueando `v_mad_f32`.
2. Geometria (cerca de 25 ms por quadro no mesh emulado): medir quantos programas de mesh distintos
   existem por quadro antes de pensar em tradução de mesh para vertex shader.
3. Descobrir se dispatches seguidos rodam em série ou juntos na placa.
4. Medir os 11,7 ms que faltam entre a soma dos trechos e o quadro (fila COPY, present, intervalo
   entre listas).
5. Investigar os 131 a 173 pipelines recusados no `warm`, os 195 contêineres sem programa e os 250 a
   300 draws descartados por quadro.
6. Compute assíncrono: o port tem uma fila de host, uma cerca e só listas DIRECT. O teto medido é de
   5,8 ms por quadro.
7. Decidir `VICTORY_PAGES=1` como padrão: não cai mais e tira cerca de 30 ms de CPU, com FPS igual.
8. Conferir a imagem com `rdna_float` ligado e no perfil Series S.
9. Dívidas declaradas: ray tracing desligado (14 de 53 programas sem pipeline), luz indireta com
   substituto ambiente não conferida nesta base, limites da emulação de mesh
   (`docs/mesh-emulation.md`).
10. Teste barato pendente: rodar num kernel estável. As medidas foram feitas num kernel experimental.
11. Recompilar o Mesa com o `patches/mesa.patch` novo do upstream e medir de novo.
12. Os testes de pixel que desenham por mesh shader de verdade pulam na Vega, inclusive os de onda de
    32 do upstream. Caminho proposto: desenhar o triângulo pelo vertex shader da emulação de mesh
    quando o host não tem mesh shader.
