# Remo

Controle remoto Android para TVs, só na rede local, sem conta, sem
nuvem, sem anúncio e sem rastreador. Interface em Kotlin e núcleo em
Rust via NDK, reaproveitável num controle para Windows depois, com
correções sincronizadas entre as plataformas.

Versão atual: 1.0.2

O núcleo é organizado por adaptadores de sistema de TV, um para cada
sistema, cobrindo várias marcas de uma vez. LG webOS é o primeiro e
o testado em TV real. Na fila, nesta ordem: Samsung Tizen, Android
TV e Google TV, Roku, e depois Philips, Sony e Panasonic conforme
houver quem teste. Cada sistema novo entra marcado como não testado
até alguém confirmar numa TV de verdade.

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
- Apps: entradas HDMI em pílulas e grade de apps com ícone e nome,
  abertura direta ao tocar.
- Teclado: campo grande para colar ou digitar, enviar para a TV,
  apagar na TV e Enter. É o uso principal, colar texto sem digitar
  com o controle. Campo de texto focado na TV não troca de aba
  sozinho: um ponto discreto marca a aba Teclado e a pessoa vai
  quando quiser.
- Descoberta SSDP com varredura da porta 3001 como reserva,
  pareamento SSAP com aviso na tela da TV, certificado da TV fixado
  por sha256 depois do primeiro pareamento e Wake-on-LAN para ligar
  a TV desligada.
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
cuida de descoberta SSDP, pareamento SSAP em WebSocket seguro na
porta 3001, soquete de botões persistente, teclado IME e
Wake-on-LAN. A ponte com o Android fica em `android-jni`, por
comandos JSON, no mesmo padrão do Recomp Save Sync. A interface
Kotlin fica em `android`.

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
- O teclado da TV pode se comportar diferente em cada app.
- Ligar a TV desligada depende de Wake-on-LAN aceito pela rede e
  pela TV, com o MAC aprendido enquanto ela estava ligada.
- Para depois: escuta privada, DLNA foto e vídeo e widget.

## Apoie o projeto

O Remo é gratuito, sem anúncio e sem rastreador. Se ele te
ajuda, dá para apoiar pelo Ko-fi: https://ko-fi.com/harleynascimento

## Licença

MIT. Veja o arquivo LICENSE.
