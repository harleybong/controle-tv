//! Sessão com uma TV, por cima do adaptador do sistema dela.
//!
//! A ponte JSON das plataformas continua igual: comandos genéricos,
//! descobrir, ligar por Wake-on-LAN, conectar, estado, botão e
//! eventos, são tratados aqui; o resto vai para o adaptador do
//! sistema da TV salva. Trocar de sistema troca o adaptador, sem a
//! interface precisar saber.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::adapter::{ConnectInfo, TvAdapter, TvConfig, TvSystem};
use crate::adapters;
use crate::discovery;
use crate::i18n;
use crate::wol;
use crate::Result;

pub struct Session {
    // A trava protege só a troca do adaptador e é segurada por
    // instantes: quem chama clona o Arc e solta a trava antes de
    // executar. Segurar a trava durante poll_events, que espera até
    // 1 segundo em loop na thread de eventos, famintava todo
    // comando, porque mutex do Rust não é justo. Foi o defeito da
    // v0.1.1: conectava, mas botão e apps nunca ganhavam a trava.
    adapter: Mutex<Arc<dyn TvAdapter>>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Session {
            adapter: Mutex::new(Arc::from(adapters::create(TvSystem::default()))),
        }
    }

    fn adapter(&self) -> Arc<dyn TvAdapter> {
        self.adapter.lock().unwrap().clone()
    }

    pub fn system(&self) -> TvSystem {
        self.adapter().system()
    }

    pub fn is_connected(&self) -> bool {
        self.adapter().is_connected()
    }

    pub fn disconnect(&self) {
        self.adapter().disconnect();
    }

    /// Configura a TV e conecta. Se o sistema mudou, o adaptador
    /// antigo é desligado e o novo entra no lugar.
    pub fn connect(&self, config: TvConfig) -> Result<ConnectInfo> {
        let adapter = {
            let mut atual = self.adapter.lock().unwrap();
            if atual.system() != config.system {
                atual.disconnect();
                *atual = Arc::from(adapters::create(config.system));
            }
            atual.clone()
        };
        adapter.configure(config);
        adapter.connect()
    }

    /// Ponte JSON das plataformas. Entrada: {"op": "...", ...}.
    /// Saída: {"ok": true, "result": ...} ou {"ok": false, "error": "..."}.
    pub fn command_json(&self, entrada: &str) -> String {
        let saida = match self.command_inner(entrada) {
            Ok(result) => json!({"ok": true, "result": result}),
            Err(e) => json!({"ok": false, "error": e}),
        };
        saida.to_string()
    }

    fn command_inner(&self, entrada: &str) -> Result<Value> {
        let cmd: Value = serde_json::from_str(entrada)
            .map_err(|e| i18n::fmt("invalid_command", &[&e.to_string()]))?;
        // Idioma escolhido na interface, em cada comando: os erros
        // do núcleo saem nesse idioma sem mudar o resto da ponte.
        if let Some(lang) = cmd["lang"].as_str() {
            i18n::set_language(lang);
        }
        let op = cmd["op"].as_str().unwrap_or("");
        let texto = |chave: &str| cmd[chave].as_str().map(str::to_string);
        match op {
            "discover" => {
                let tvs = discovery::discover(texto("localIp").as_deref());
                Ok(serde_json::to_value(tvs).unwrap_or(json!([])))
            }
            "wake" => {
                // Aceita a lista nova de MACs, wifi e cabo, e o
                // campo antigo de um MAC só. O IP salvo entra como
                // destino unicast além dos broadcasts.
                let mut macs: Vec<String> = cmd["macs"]
                    .as_array()
                    .map(|lista| {
                        lista
                            .iter()
                            .filter_map(|m| m.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(mac) = texto("mac") {
                    macs.push(mac);
                }
                if macs.is_empty() {
                    return Err(i18n::fmt("missing_field", &["mac"]));
                }
                let refs: Vec<&str> = macs.iter().map(String::as_str).collect();
                wol::wake_multi(&refs, texto("broadcast").as_deref(), texto("ip").as_deref())?;
                Ok(json!({"sent": true}))
            }
            "connect" => {
                let config = TvConfig {
                    system: TvSystem::from_saved(texto("system").as_deref())?,
                    ip: texto("ip").ok_or_else(|| i18n::fmt("missing_field", &["ip"]))?,
                    client_key: texto("clientKey"),
                    cert_sha256: texto("certSha256"),
                    known_tv_name: texto("knownTvName"),
                    known_tv_model: texto("knownTvModel"),
                    known_mac_wifi: texto("knownMacWifi"),
                    known_mac_wired: texto("knownMacWired"),
                };
                let info = self.connect(config)?;
                Ok(serde_json::to_value(info).unwrap_or(json!({})))
            }
            "set_language" => Ok(json!({"lang": i18n::current().code()})),
            "disconnect" => {
                self.disconnect();
                Ok(json!({"disconnected": true}))
            }
            "status" => {
                let adapter = self.adapter();
                Ok(json!({
                    "connected": adapter.is_connected(),
                    "system": adapter.system().id(),
                    "systemLabel": adapter.system().label(),
                    "capabilities": adapter.capabilities(),
                    "version": crate::VERSION,
                }))
            }
            "button" => {
                let nome = texto("name").ok_or_else(|| i18n::fmt("missing_field", &["name"]))?;
                self.adapter().button(&nome)?;
                Ok(json!({"sent": true}))
            }
            "connection_report" => {
                // Relatório copiável sem dado pessoal, do sistema
                // da TV salva, mesmo sem conexão aberta. Se o
                // adaptador atual é de outro sistema, um temporário
                // responde sem trocar a sessão. Se é o mesmo e está
                // desconectado, ele recebe o endereço para sondar a
                // TV. Conectado, nada é reconfigurado.
                let system = TvSystem::from_saved(texto("system").as_deref())?;
                let ip = texto("ip").unwrap_or_default();
                let atual = self.adapter();
                if atual.system() != system {
                    let temporario = adapters::create(system);
                    temporario.configure(TvConfig {
                        system,
                        ip,
                        client_key: texto("clientKey"),
                        cert_sha256: texto("certSha256"),
                        known_tv_model: texto("knownTvModel"),
                        ..TvConfig::default()
                    });
                    temporario.command(op, &cmd)
                } else {
                    if !atual.is_connected() && !ip.is_empty() {
                        atual.configure(TvConfig {
                            system,
                            ip,
                            client_key: texto("clientKey"),
                            cert_sha256: texto("certSha256"),
                            known_tv_model: texto("knownTvModel"),
                            ..TvConfig::default()
                        });
                    }
                    atual.command(op, &cmd)
                }
            }
            "poll_events" => {
                let eventos = self
                    .adapter()
                    .poll_events(cmd["waitMs"].as_u64().unwrap_or(0));
                Ok(json!(eventos))
            }
            _ => self.adapter().command(op, &cmd),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comando_desconhecido_e_erro_json() {
        let session = Session::new();
        let saida: Value = serde_json::from_str(&session.command_json(r#"{"op":"nada"}"#)).unwrap();
        assert_eq!(saida["ok"], false);
        let saida: Value = serde_json::from_str(&session.command_json("lixo")).unwrap();
        assert_eq!(saida["ok"], false);
    }

    #[test]
    fn status_sem_conexao() {
        let session = Session::new();
        let saida: Value =
            serde_json::from_str(&session.command_json(r#"{"op":"status"}"#)).unwrap();
        assert_eq!(saida["ok"], true);
        assert_eq!(saida["result"]["connected"], false);
        assert_eq!(saida["result"]["system"], "lg-webos");
        assert_eq!(saida["result"]["capabilities"]["tested"], true);
        assert_eq!(saida["result"]["version"], crate::VERSION);
    }

    /// Adaptador falso cujo poll_events espera o tempo inteiro,
    /// igual ao da LG sem eventos na fila.
    struct AdaptadorLento {
        botoes: Arc<Mutex<Vec<String>>>,
    }

    impl TvAdapter for AdaptadorLento {
        fn system(&self) -> TvSystem {
            TvSystem::LgWebOs
        }
        fn capabilities(&self) -> crate::adapter::Capabilities {
            crate::adapter::Capabilities {
                buttons: true,
                apps: true,
                inputs: true,
                volume: true,
                keyboard: true,
                wake_on_lan: true,
                tested: true,
            }
        }
        fn configure(&self, _config: TvConfig) {}
        fn connect(&self) -> Result<ConnectInfo> {
            Err("sem TV no teste".to_string())
        }
        fn disconnect(&self) {}
        fn is_connected(&self) -> bool {
            true
        }
        fn button(&self, name: &str) -> Result<()> {
            self.botoes.lock().unwrap().push(name.to_string());
            Ok(())
        }
        fn poll_events(&self, wait_ms: u64) -> Vec<Value> {
            std::thread::sleep(std::time::Duration::from_millis(wait_ms));
            Vec::new()
        }
        fn command(&self, _op: &str, _cmd: &Value) -> Result<Value> {
            Ok(json!({}))
        }
    }

    #[test]
    fn comando_nao_espera_poll_events() {
        // Regressão da v0.1.1: poll_events segurava o mutex do
        // adaptador durante a espera e a thread de eventos chamava
        // em loop, então botão e apps nunca executavam.
        let botoes = Arc::new(Mutex::new(Vec::new()));
        let session = Arc::new(Session {
            adapter: Mutex::new(Arc::new(AdaptadorLento {
                botoes: botoes.clone(),
            })),
        });
        let recolhedor = session.clone();
        let fio = std::thread::spawn(move || {
            for _ in 0..5 {
                recolhedor.command_json(r#"{"op":"poll_events","waitMs":1000}"#);
            }
        });
        std::thread::sleep(std::time::Duration::from_millis(50));
        let inicio = std::time::Instant::now();
        let saida: Value =
            serde_json::from_str(&session.command_json(r#"{"op":"button","name":"UP"}"#)).unwrap();
        assert_eq!(saida["ok"], true);
        assert!(
            inicio.elapsed() < std::time::Duration::from_millis(500),
            "botão esperou {:?} atrás do poll_events",
            inicio.elapsed()
        );
        assert_eq!(botoes.lock().unwrap().as_slice(), ["UP"]);
        drop(session);
        let _ = fio.join();
    }

    #[test]
    fn erro_sai_no_idioma_do_comando() {
        let session = Session::new();
        let saida: Value =
            serde_json::from_str(&session.command_json(r#"{"op":"nada","lang":"en"}"#)).unwrap();
        assert_eq!(saida["ok"], false);
        assert!(
            saida["error"]
                .as_str()
                .unwrap()
                .contains("unknown operation"),
            "{}",
            saida["error"]
        );
        let saida: Value =
            serde_json::from_str(&session.command_json(r#"{"op":"nada","lang":"es"}"#)).unwrap();
        assert!(
            saida["error"]
                .as_str()
                .unwrap()
                .contains("operación desconocida"),
            "{}",
            saida["error"]
        );
        // Volta ao português para não vazar idioma para outro teste.
        session.command_json(r#"{"op":"set_language","lang":"pt"}"#);
    }

    #[test]
    fn relatorio_samsung_sem_conexao_e_sem_dado_pessoal() {
        let session = Session::new();
        let saida: Value = serde_json::from_str(
            &session.command_json(
                r#"{"op":"connection_report","system":"samsung-tizen","ip":"192.168.0.50","clientKey":"token-secreto","knownTvModel":"MODELO-EXEMPLO"}"#,
            ),
        )
        .unwrap();
        assert_eq!(saida["ok"], true, "{saida}");
        let relatorio = saida["result"]["report"].as_str().unwrap();
        assert!(relatorio.contains("Samsung Tizen"));
        assert!(relatorio.contains("MODELO-EXEMPLO"));
        assert!(!relatorio.contains("192.168.0.50"));
        assert!(!relatorio.contains("token-secreto"));
        // A sessão continua no sistema anterior.
        assert_eq!(session.system(), TvSystem::LgWebOs);
    }

    #[test]
    fn conectar_sistema_desconhecido_e_erro() {
        let session = Session::new();
        let saida: Value = serde_json::from_str(
            &session.command_json(r#"{"op":"connect","ip":"192.168.0.10","system":"outro"}"#),
        )
        .unwrap();
        assert_eq!(saida["ok"], false);
    }
}
