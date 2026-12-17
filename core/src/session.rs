//! Sessão com uma TV, por cima do adaptador do sistema dela.
//!
//! A ponte JSON das plataformas continua igual: comandos genéricos,
//! descobrir, ligar por Wake-on-LAN, conectar, estado, botão e
//! eventos, são tratados aqui; o resto vai para o adaptador do
//! sistema da TV salva. Trocar de sistema troca o adaptador, sem a
//! interface precisar saber.

use std::sync::Mutex;

use serde_json::{json, Value};

use crate::adapter::{ConnectInfo, TvAdapter, TvConfig, TvSystem};
use crate::adapters;
use crate::discovery;
use crate::wol;
use crate::Result;

pub struct Session {
    adapter: Mutex<Box<dyn TvAdapter>>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Session {
            adapter: Mutex::new(adapters::create(TvSystem::default())),
        }
    }

    pub fn system(&self) -> TvSystem {
        self.adapter.lock().unwrap().system()
    }

    pub fn is_connected(&self) -> bool {
        self.adapter.lock().unwrap().is_connected()
    }

    pub fn disconnect(&self) {
        self.adapter.lock().unwrap().disconnect();
    }

    /// Configura a TV e conecta. Se o sistema mudou, o adaptador
    /// antigo é desligado e o novo entra no lugar.
    pub fn connect(&self, config: TvConfig) -> Result<ConnectInfo> {
        let mut adapter = self.adapter.lock().unwrap();
        if adapter.system() != config.system {
            adapter.disconnect();
            *adapter = adapters::create(config.system);
        }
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
        let cmd: Value =
            serde_json::from_str(entrada).map_err(|e| format!("comando inválido: {e}"))?;
        let op = cmd["op"].as_str().unwrap_or("");
        let texto = |chave: &str| cmd[chave].as_str().map(str::to_string);
        match op {
            "discover" => {
                let tvs = discovery::discover(texto("localIp").as_deref());
                Ok(serde_json::to_value(tvs).unwrap_or(json!([])))
            }
            "wake" => {
                let mac = texto("mac").ok_or("mac ausente")?;
                wol::wake(&mac, texto("broadcast").as_deref())?;
                Ok(json!({"sent": true}))
            }
            "connect" => {
                let config = TvConfig {
                    system: TvSystem::from_saved(texto("system").as_deref())?,
                    ip: texto("ip").ok_or("ip ausente")?,
                    client_key: texto("clientKey"),
                    cert_sha256: texto("certSha256"),
                };
                let info = self.connect(config)?;
                Ok(serde_json::to_value(info).unwrap_or(json!({})))
            }
            "disconnect" => {
                self.disconnect();
                Ok(json!({"disconnected": true}))
            }
            "status" => {
                let adapter = self.adapter.lock().unwrap();
                Ok(json!({
                    "connected": adapter.is_connected(),
                    "system": adapter.system().id(),
                    "systemLabel": adapter.system().label(),
                    "capabilities": adapter.capabilities(),
                    "version": crate::VERSION,
                }))
            }
            "button" => {
                let nome = texto("name").ok_or("name ausente")?;
                self.adapter.lock().unwrap().button(&nome)?;
                Ok(json!({"sent": true}))
            }
            "poll_events" => {
                let eventos = self
                    .adapter
                    .lock()
                    .unwrap()
                    .poll_events(cmd["waitMs"].as_u64().unwrap_or(0));
                Ok(json!(eventos))
            }
            _ => self.adapter.lock().unwrap().command(op, &cmd),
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
