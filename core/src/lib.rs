//! Núcleo do Remo.
//!
//! Fala com TVs só pela rede local, por adaptadores de sistema:
//! LG webOS e Samsung Tizen, com descoberta SSDP, pareamento com
//! aviso na tela da TV, WebSocket seguro com o certificado da TV
//! fixado por sha256 depois do pareamento e Wake-on-LAN.
//! Sem conta, sem nuvem, sem anúncio, sem rastreador.
//!
//! A interface com as plataformas é por comandos JSON
//! (`Session::command_json`), a mesma ponte usada pelo Android via JNI
//! e reaproveitável num controle para Windows depois. Correções aqui
//! valem para os dois lados na mesma rodada.

pub mod adapter;
pub mod adapters;
pub mod discovery;
pub mod events;
pub mod i18n;
pub mod manifest;
pub mod parse;
pub mod session;
pub mod wol;
mod ws;

pub use adapter::{Capabilities, ConnectInfo, TvAdapter, TvConfig, TvSystem};
pub use discovery::{discover, FoundTv};
pub use session::Session;

/// Versão do núcleo, igual à do app em todo lugar.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub type Result<T> = std::result::Result<T, String>;
