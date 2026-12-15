# Lightning

Launcher leve e **não oficial** para a sua biblioteca de jogos da Epic Games, feito em Rust com interface [Slint](https://slint.dev). Abre em menos de um segundo e usa uma fração da memória do launcher oficial.

> Este projeto não tem vínculo com a Epic Games. "Epic Games" e marcas relacionadas pertencem aos seus donos. Ele usa APIs internas da Epic, que podem mudar sem aviso; use por sua conta e risco.

## O que faz

- **Biblioteca**: seus jogos com capas, busca, filtro de instalados e prateleira de jogados recentemente.
- **Instalar, atualizar e jogar** sem o launcher oficial: download paralelo direto da CDN da Epic, fila de downloads, atualizações que baixam só os arquivos que mudaram e abertura do jogo já logado na conta.
- **Pastas de biblioteca** no estilo da Steam: várias pastas, espaço livre por disco e pasta padrão.
- **Loja nativa**: grátis da semana, promoções, lançamentos, busca e página do jogo. Só o checkout abre a página oficial.
- **Resgate automático** dos jogos grátis (opcional): o checkout abre sozinho com o jogo no carrinho; você só confirma.
- **Amigos e chat**: lista de amigos com presença em tempo real, conversas, pedidos de amizade e busca por nome.
- **Notificações** do Windows e central de avisos no app: mensagens, pedidos, jogos grátis, instalações e atualizações.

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
