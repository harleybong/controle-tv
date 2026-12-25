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

use crate::i18n;
use crate::Result;

/// Sistema de TV suportado por um adaptador.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TvSystem {
    #[default]
    LgWebOs,
    SamsungTizen,
}

impl TvSystem {
    /// Nome estável gravado na TV salva e usado nos comandos JSON.
    pub fn id(&self) -> &'static str {
        match self {
            TvSystem::LgWebOs => "lg-webos",
            TvSystem::SamsungTizen => "samsung-tizen",
        }
    }

    /// Nome para mostrar na tela.
    pub fn label(&self) -> &'static str {
        match self {
            TvSystem::LgWebOs => "LG webOS",
            TvSystem::SamsungTizen => "Samsung Tizen",
        }
    }

    /// Lê o sistema gravado. Ausente ou vazio é o formato antigo da
    /// TV salva, que era sempre LG webOS, e migra para ele. Valor
    /// desconhecido é erro, nunca chute silencioso.
    pub fn from_saved(id: Option<&str>) -> Result<TvSystem> {
        match id {
            None | Some("") | Some("lg-webos") => Ok(TvSystem::LgWebOs),
            Some("samsung-tizen") => Ok(TvSystem::SamsungTizen),
            Some(outro) => Err(i18n::fmt("unknown_tv_system", &[outro])),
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
    /// Dados já guardados de uma conexão anterior. Com eles o
    /// conectar não relê nome, modelo e MACs no caminho crítico,
    /// que era parte da demora ao reabrir o app.
    pub known_tv_name: Option<String>,
    pub known_tv_model: Option<String>,
    pub known_mac_wifi: Option<String>,
    pub known_mac_wired: Option<String>,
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
    /// Nome real que a própria TV devolve, comum a todas as
    /// marcas: cada adaptador preenche do seu protocolo, Samsung
    /// pela API local, Android TV pelo nome do aparelho, Roku pelo
    /// nome configurado, LG pela descoberta SSDP ou pelo SSAP.
    /// Nunca carrega modelo disfarçado de nome: quem só tem modelo
    /// deixa este campo vazio e preenche tv_model.
    pub tv_name: Option<String>,
    /// Modelo da TV, separado do nome real. A interface usa como
    /// reserva de exibição só quando não há nome nenhum.
    pub tv_model: Option<String>,
    /// Aviso de algo que falhou sem impedir a conexão, para a
    /// interface mostrar em vez de engolir o erro.
    pub warning: Option<String>,
}

/// Nome exibido da TV, mesma regra em todas as marcas e na
/// interface: nome escolhido por quem usa, depois nome real que a
/// TV devolve, depois modelo, depois o genérico. Modelo nunca
/// passa na frente de nome real.
pub fn display_name(
    custom: Option<&str>,
    tv_name: Option<&str>,
    tv_model: Option<&str>,
    generic: &str,
) -> String {
    [custom, tv_name, tv_model]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|n| !n.is_empty())
        .unwrap_or(generic)
        .to_string()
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
    fn prioridade_do_nome_exibido() {
        let custom = Some("Nome escolhido");
        let real = Some("Aparelho da varanda");
        let modelo = Some("MODELO-EXEMPLO");
        assert_eq!(display_name(custom, real, modelo, "TV"), "Nome escolhido");
        assert_eq!(
            display_name(None, real, modelo, "TV"),
            "Aparelho da varanda"
        );
        assert_eq!(
            display_name(Some("  "), None, modelo, "TV"),
            "MODELO-EXEMPLO"
        );
        assert_eq!(display_name(None, None, None, "TV"), "TV");
    }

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

    #[test]
    fn sistema_samsung_ida_e_volta() {
        assert_eq!(TvSystem::SamsungTizen.id(), "samsung-tizen");
        assert_eq!(TvSystem::SamsungTizen.label(), "Samsung Tizen");
        assert_eq!(
            TvSystem::from_saved(Some("samsung-tizen")).unwrap(),
            TvSystem::SamsungTizen
        );
    }
}
