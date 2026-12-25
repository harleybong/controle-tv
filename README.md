# Remo

Controle remoto Android para TVs, só na rede local, sem conta, sem
nuvem, sem anúncio e sem rastreador. Interface em Kotlin e núcleo em
Rust via NDK, reaproveitável num controle para Windows depois, com
correções sincronizadas entre as plataformas.

Versão atual: 1.1.0

O núcleo é organizado por adaptadores de sistema de TV, um para cada
sistema, cobrindo várias marcas de uma vez. LG webOS é o testado em
TV real. Samsung Tizen entrou na 1.1.0 implementado sem teste em TV
real ainda, marcado assim na tela, com relatório de conexão
copiável sem dado pessoal para quem testar mandar evidência. Na
fila, nesta ordem: Android TV e Google TV, Roku, e depois Philips,
Sony e Panasonic conforme houver quem teste. Cada sistema novo
entra marcado como não testado até alguém confirmar numa TV de
verdade.

## O que faz

- Abre direto na TV salva, pulando a tela inicial. A navegação é em
  barra flutuante, com quatro telas: Início, Controle, Apps e
  Teclado.
- Início: TV salva com marca, sistema e estado, ligar ou desligar,
  TVs encontradas na rede para parear, busca automática e adicionar
  pelo IP como reserva.
- Nome da TV: o app mostra o nome real configurado na TV, vindo
  da descoberta ou ao conectar, de qualquer marca, e dá para
  renomear na tela Início. O nome escolhido fica só no aparelho e
  tem prioridade; apagar volta ao nome da TV. Modelo só aparece
  como reserva quando não há nome nenhum.
- Controle: nome e estado da TV, Home, Voltar, Menu, ligar e
  desligar, setas grandes com OK no centro, volume com menos e mais,
  sem número nem barra porque em som externo por ARC a TV não
  lê o nível real do aparelho, mudo, atalho de teclado e mídia.
- Apps: entradas HDMI em pílulas onde o sistema lista entradas e
  grade de apps com nome, abertura direta ao tocar. Na Samsung a
  lista de apps e a abertura direta variam por ano do modelo e
  alguns anos não devolvem a lista.
- Teclado: campo grande para colar ou digitar, enviar para a TV,
  apagar na TV e Enter. É o uso principal, colar texto sem digitar
  com o controle. Na LG o texto entra de uma vez no campo aberto e
  campo focado não troca de aba sozinho: um ponto discreto marca a
  aba Teclado e a pessoa vai quando quiser. Na Samsung o texto vai
  caractere a caractere com o campo aberto na TV, sem espelhamento
  do campo, e nem todo app aceita.
- Descoberta SSDP dos dois sistemas com varredura de portas como
  reserva, pareamento com aviso de permitir na tela da TV,
  certificado da TV fixado por sha256 depois do pareamento, token
  da Samsung guardado só no aparelho e Wake-on-LAN para ligar a TV
  desligada. Na Samsung, ligar por Wake-on-LAN funciona melhor com
  cabo. No wifi, só de espera curta em alguns modelos.
- Relatório de conexão copiável na tela Início, sem IP, sem MAC,
  sem nome da TV e sem token, para validar um sistema ainda sem
  teste em TV real.
- Três idiomas, português, inglês e espanhol, seguindo o idioma
  do sistema por padrão, com escolha manual na tela Início. Os
  erros do núcleo Rust também saem no idioma escolhido.
- Atualização automática pelo GitHub desde a primeira versão:
  verifica a última release, baixa o APK e abre o instalador do
  sistema.
- Reconexão rápida ao reabrir, barra inferior que mostra só as
  telas do estado atual com animação suave e estrutura de tablet
  a partir de 600dp, com trilho lateral e grade larga.

## Como funciona por dentro

O núcleo Rust, na pasta `core`, tem uma interface comum de adaptador
e um adaptador por sistema de TV em `core/src/adapters`. O da LG
cuida de pareamento SSAP em WebSocket seguro na porta 3001, soquete
de botões persistente e teclado IME. O da Samsung cuida do canal
samsung.remote.control em WebSocket seguro na porta 8002 com token,
botões KEY_ em JSON, estado, modelo e nome pela API REST local na
porta 8001, lista e abertura de apps conforme o ano da TV e teclado
caractere a caractere. Descoberta SSDP e Wake-on-LAN são comuns. A
ponte com o Android fica em `android-jni`, por comandos JSON, no
mesmo padrão do Recomp Save Sync. A interface Kotlin fica em
`android`.

A chave de pareamento, o sha256 do certificado e os MACs da TV ficam
só no armazenamento privado do app, fora de backup. Nenhum dado
pessoal vai no código.

## Compilar

Requer JDK 17, Android SDK com NDK, Rust com o alvo
aarch64-linux-android e cargo-ndk.

```sh
cargo test --workspace
cd android
./gradlew assembleRelease
```

O APK sai em `android/app/build/outputs/apk/release`. A primeira
versão é só arm64-v8a.

Assinatura do release por variáveis de ambiente, sem segredo no
repositório: `KEYSTORE_PATH`, `KEYSTORE_PASSWORD`, `KEY_ALIAS` e
`KEY_PASSWORD`. Sem elas o APK sai não assinado e o build continua.
No GitHub Actions os secrets são `KEYSTORE_BASE64`,
`KEYSTORE_PASSWORD`, `KEY_ALIAS` e `KEY_PASSWORD`.

## Release

Código na main, versão igual em `Cargo.toml`,
`android/app/build.gradle.kts` e neste README. Publicar a release
com tag `vX.Y.Z`: o workflow compila, testa, confere a versão da tag
e sobe o APK direto na release com `gh release upload`.

## Limites honestos

- Testado de verdade numa TV webOS 4.4. Outras versões de webOS
  falam o mesmo SSAP, mas só o uso confirma cada uma.
- Samsung Tizen implementado sem teste em TV real ainda. O caminho
  inteiro é provado por testes com TV simulada local, e o relatório
  de conexão copiável existe para a primeira confirmação real.
- O teclado da TV pode se comportar diferente em cada app. Na
  Samsung não há espelhamento do campo nem aviso de campo focado.
- Na Samsung não há leitura de volume nem de mudo neste canal, e
  entradas HDMI não são listadas. Os botões de volume e mudo
  funcionam igual aos do controle.
- Ligar a TV desligada depende de Wake-on-LAN aceito pela rede e
  pela TV, com o MAC aprendido enquanto ela estava ligada.
- Para depois: escuta privada, DLNA foto e vídeo e widget.

## Apoie o projeto

O Remo é gratuito, sem anúncio e sem rastreador. Se ele te
ajuda, dá para apoiar pelo Ko-fi: https://ko-fi.com/harleynascimento

## Licença

MIT. Veja o arquivo LICENSE.
