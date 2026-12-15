# Lightning

Launcher leve e **não oficial** para a sua biblioteca de jogos da Epic Games, feito em Rust com interface [Slint](https://slint.dev). Abre em menos de um segundo e usa uma fração da memória do launcher oficial.

> Este projeto não tem vínculo com a Epic Games. "Epic Games" e marcas relacionadas pertencem aos seus donos. Ele usa APIs internas da Epic, que podem mudar sem aviso; use por sua conta e risco.

## O que faz

- **Biblioteca**: capas, busca, favoritos, jogos ocultos, coleções próprias, ordenação (A-Z, jogados recentemente, tamanho) e DLCs dentro da página do jogo principal.
- **Instalar, atualizar e jogar** sem o launcher oficial: download paralelo direto da CDN da Epic, fila de downloads com pausar/retomar e limite de velocidade, atualizações que baixam só os arquivos que mudaram, verificação e reparo pelo SHA-1, pré-requisitos (DirectX/VC++), argumentos de inicialização e modo offline. Lê manifestos binários e no formato JSON antigo.
- **Pastas de biblioteca** no estilo da Steam (várias pastas, espaço por disco, mover jogos entre discos) e **importação** de jogos já instalados pelo launcher oficial.
- **Saves na nuvem**: mostra o save mais novo guardado na Epic e restaura, com cópia de segurança dos saves locais.
- **Conquistas** da Epic com o progresso da conta.
- **Loja nativa**: grátis da semana, promoções, lançamentos, busca com ordenação e filtro, lista de desejos com aviso de promoção. Só o checkout abre a página oficial. Resgate automático dos grátis (opcional) e resgate de códigos.
- **Amigos e chat**: presença em tempo real, conversas diretas e em grupo, pedidos de amizade, busca por nome e contas vinculadas.
- **Notificações** do Windows e central de avisos; ícone na bandeja, iniciar com o Windows e atualização automática do próprio Lightning.
- **Acessibilidade**: botões e controles com nomes para leitores de tela.

## Como compilar

Requer Windows 10/11, [Rust](https://rustup.rs) estável e o runtime do WebView2 (já vem no Windows 11).

```sh
cargo build --release
./target/release/lightning-launcher.exe
```

## Como funciona por dentro

| Área | Onde |
|---|---|
| Login, biblioteca e catálogo | `src/epic.rs` |
| Manifesto de builds, instalação e atualização | `src/manifest.rs`, `src/install.rs` |
| Amigos, presença (Epic Connect/STOMP) e chat assinado | `src/social.rs` |
| Dados da loja (GraphQL executado pelo WebView escondido) | `src/storefront.rs`, `src/ui/store.rs` |
| Estado da interface e telas | `src/ui/`, `ui/` |

Os dados do usuário (sessão, configurações, manifestos e cache) ficam em `%APPDATA%\fast-launcher` e nunca entram no repositório.

O formato do manifesto e o fluxo de login seguem o trabalho do projeto [Legendary](https://github.com/derrod/legendary).

## Licença

[MIT](LICENSE).

## Download

O executável pronto para Windows fica na página de [Releases](https://github.com/MarcosBrendonDePaula/lightning-launcher/releases). Cada versão nova (tag `v*`) é compilada automaticamente pelo GitHub Actions.
