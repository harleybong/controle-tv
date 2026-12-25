//! Adaptadores por sistema de TV, um arquivo por sistema.
//!
//! Ordem do plano multimarcas: LG webOS, Samsung Tizen, Android TV e
//! Google TV, Roku, e depois Philips, Sony e Panasonic conforme
//! houver quem teste em TV real.

pub mod lg;
pub mod samsung;

use crate::adapter::{TvAdapter, TvSystem};

/// Cria o adaptador do sistema pedido.
pub fn create(system: TvSystem) -> Box<dyn TvAdapter> {
    match system {
        TvSystem::LgWebOs => Box::new(lg::LgAdapter::new()),
        TvSystem::SamsungTizen => Box::new(samsung::SamsungAdapter::new()),
    }
}
