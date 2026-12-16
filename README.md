# Controle TV

Controle remoto Android para TVs LG webOS, só na rede local, sem
conta, sem nuvem, sem anúncio e sem rastreador. Interface em Kotlin
e núcleo em Rust via NDK, reaproveitável num controle para Windows
depois, com correções sincronizadas entre as plataformas.

Versão atual: 0.1.0

## O que faz

- Abre direto na TV salva, pulando a tela de seleção. O hub continua
  acessível pelo botão Trocar TV, com a TV salva no topo com estado
  e ligar ou desligar, TVs encontradas na rede para parear, busca
  automática e adicionar pelo IP como reserva.
- Aba Controle: nome e estado da TV, ligar e desligar, Home, Voltar,
  Menu, setas grandes com OK no centro, volume com número, mudo,
  atalho de teclado e mídia.
- Aba Apps e HDMI: entradas em grade no topo e lista de apps com
  ícone e nome, abertura direta ao tocar.
- Aba Teclado: campo grande para colar ou digitar, enviar para a TV,
  apagar na TV e Enter. É o uso principal, colar texto sem digitar
  com o controle.
- Descoberta SSDP com varredura da porta 3001 como reserva,
  pareamento SSAP com aviso na tela da TV, certificado da TV fixado
  por sha256 depois do primeiro pareamento e Wake-on-LAN para ligar
  a TV desligada.
- Atualização automática pelo GitHub desde a primeira versão:
  verifica a última release, baixa o APK e abre o instalador do
  sistema.

## Como funciona por dentro

O núcleo Rust, na pasta `core`, cuida de descoberta, pareamento,
conexão SSAP em WebSocket seguro na porta 3001, soquete de botões
persistente, teclado IME e Wake-on-LAN. A ponte com o Android fica
em `android-jni`, por comandos JSON, no mesmo padrão do Recomp Save
Sync. A interface Kotlin fica em `android`.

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
