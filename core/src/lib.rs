//! Núcleo do Controle TV.
//!
//! Fala com TVs webOS só pela rede local: descoberta SSDP, pareamento
//! SSAP em WebSocket seguro na porta 3001 com o certificado da TV
//! fixado por sha256, soquete de botões persistente, teclado IME e
//! Wake-on-LAN. Sem conta, sem nuvem, sem anúncio, sem rastreador.
//!
//! A interface com as plataformas é por comandos JSON
//! (`Session::command_json`), a mesma ponte usada pelo Android via JNI
//! e reaproveitável num controle para Windows depois. Correções aqui
//! valem para os dois lados na mesma rodada.

pub mod discovery;
pub mod manifest;
pub mod parse;
pub mod session;
pub mod wol;
mod ws;

pub use discovery::{discover, FoundTv};
pub use session::{ConnectInfo, Session, TvConfig};

/// Versão do núcleo, igual à do app em todo lugar.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub type Result<T> = std::result::Result<T, String>;
