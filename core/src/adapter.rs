//! Interface comum dos adaptadores por sistema de TV.
//!
//! Um adaptador por sistema cobre várias marcas: LG webOS primeiro,
//! depois Samsung Tizen, Android TV e Google TV, Roku e os demais do
//! plano multimarcas. A interface das plataformas fala só com esta
//! camada, por comandos JSON, e cada adaptador declara o que a TV
//! suporta para a tela esconder o que não existe nela.
//!
//! Regras de todo adaptador: só rede local, sem conta, sem nuvem,
//! sem anúncio, sem rastreador; certificado da TV fixado depois do
//! pareamento, sem cair para conexão insegura em silêncio; nada de
//! polling rápido em segundo plano; sistema só é marcado como
//! testado depois de confirmação em TV real.

use serde::Serialize;
use serde_json::Value;

use crate::Result;

/// Sistema de TV suportado por um adaptador.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TvSystem {
    #[default]
    LgWebOs,
}

impl TvSystem {
    /// Nome estável gravado na TV salva e usado nos comandos JSON.
    pub fn id(&self) -> &'static str {
        match self {
            TvSystem::LgWebOs => "lg-webos",
        }
    }

    /// Nome para mostrar na tela.
    pub fn label(&self) -> &'static str {
        match self {
            TvSystem::LgWebOs => "LG webOS",
        }
    }

    /// Lê o sistema gravado. Ausente ou vazio é o formato antigo da
    /// TV salva, que era sempre LG webOS, e migra para ele. Valor
    /// desconhecido é erro, nunca chute silencioso.
    pub fn from_saved(id: Option<&str>) -> Result<TvSystem> {
        match id {
            None | Some("") | Some("lg-webos") => Ok(TvSystem::LgWebOs),
            Some(outro) => Err(format!("sistema de TV desconhecido: {outro}")),
        }
    }
}

/// O que uma TV suporta, para a interface montar só o que existe.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Capabilities {
    pub buttons: bool,
    pub apps: bool,
    pub inputs: bool,
    pub volume: bool,
    pub keyboard: bool,
    pub wake_on_lan: bool,
    /// Testado em TV real. Sem isso, entra como implementado sem
    /// teste e a tela diz isso com honestidade.
    pub tested: bool,
}

/// Configuração de uma TV, igual para todo adaptador. Credencial e
/// certificado fixado ficam só no aparelho de quem usa.
#[derive(Debug, Clone, Default)]
pub struct TvConfig {
    pub system: TvSystem,
    pub ip: String,
    pub client_key: Option<String>,
    pub cert_sha256: Option<String>,
}

/// Resultado de conectar e parear, devolvido para a interface gravar
/// na TV salva.
#[derive(Debug, Clone, Serialize)]
pub struct ConnectInfo {
    pub system: String,
    pub ip: String,
    pub secure: bool,
    pub client_key: Option<String>,
    pub cert_sha256: Option<String>,
    pub hello: Value,
    pub mac_wifi: Option<String>,
    pub mac_wired: Option<String>,
    /// Nome que a própria TV devolve ao conectar, comum a todas as
    /// marcas: cada adaptador preenche do seu protocolo, Samsung
    /// pela API local, Android TV pelo nome do aparelho, Roku pelo
    /// nome configurado, LG pelo SSAP. A interface mostra esse nome
    /// quando quem usa não escolheu um nome próprio no aparelho, e
    /// o renomear local não depende de marca nenhuma.
    pub tv_name: Option<String>,
    /// Aviso de algo que falhou sem impedir a conexão, para a
    /// interface mostrar em vez de engolir o erro.
    pub warning: Option<String>,
}

/// Contrato de um adaptador de sistema de TV.
///
/// As operações genéricas, descobrir, ligar por Wake-on-LAN, conectar,
/// estado e eventos, passam pela sessão. As específicas de cada
/// sistema, como listar apps ou escrever texto, chegam por
/// `command`, com o nome da operação e o JSON inteiro do comando.
pub trait TvAdapter: Send + Sync {
    fn system(&self) -> TvSystem;
    fn capabilities(&self) -> Capabilities;
    fn configure(&self, config: TvConfig);
    fn connect(&self) -> Result<ConnectInfo>;
    fn disconnect(&self);
    fn is_connected(&self) -> bool;
    fn button(&self, name: &str) -> Result<()>;
    fn poll_events(&self, wait_ms: u64) -> Vec<Value>;
    fn command(&self, op: &str, cmd: &Value) -> Result<Value>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sistema_antigo_migra_para_lg() {
        assert_eq!(TvSystem::from_saved(None).unwrap(), TvSystem::LgWebOs);
        assert_eq!(TvSystem::from_saved(Some("")).unwrap(), TvSystem::LgWebOs);
        assert_eq!(
            TvSystem::from_saved(Some("lg-webos")).unwrap(),
            TvSystem::LgWebOs
        );
        assert!(TvSystem::from_saved(Some("outro")).is_err());
    }

    #[test]
    fn id_e_rotulo_da_lg() {
        assert_eq!(TvSystem::LgWebOs.id(), "lg-webos");
        assert_eq!(TvSystem::LgWebOs.label(), "LG webOS");
    }
}
