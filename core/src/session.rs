//! Sessão com uma TV: conexão principal SSAP, soquete de botões
//! persistente e comandos da primeira versão.
//!
//! A thread leitora distribui respostas para quem pediu e guarda os
//! eventos de assinatura numa fila que a interface recolhe com
//! poll_events. Botões vão pelo segundo WebSocket, que fica aberto
//! durante a sessão inteira: fechar logo depois de enviar perde o
//! botão, como a prova na TV real mostrou. Se o soquete de botões
//! cair, ele é reaberto uma vez e o botão é reenviado.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};
use tungstenite::Message;

use crate::discovery;
use crate::manifest::mensagem_registro;
use crate::parse;
use crate::wol;
use crate::ws::{conectar, timeout_leitura, Ws, WsError};
use crate::Result;

#[derive(Debug, Clone, Default)]
pub struct TvConfig {
    pub ip: String,
    pub client_key: Option<String>,
    pub cert_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectInfo {
    pub ip: String,
    pub secure: bool,
    pub client_key: Option<String>,
    pub cert_sha256: Option<String>,
    pub hello: Value,
    pub mac_wifi: Option<String>,
    pub mac_wired: Option<String>,
}

struct Connection {
    ws: Arc<Mutex<Ws>>,
    pending: Arc<Mutex<HashMap<String, Sender<Value>>>>,
    alive: Arc<AtomicBool>,
}

struct Pointer {
    ws: Arc<Mutex<Ws>>,
    alive: Arc<AtomicBool>,
}

pub struct Session {
    config: Mutex<TvConfig>,
    conn: Mutex<Option<Arc<Connection>>>,
    pointer: Mutex<Option<Arc<Pointer>>>,
    events: Arc<Mutex<VecDeque<Value>>>,
    last_info: Mutex<Option<ConnectInfo>>,
    next_id: AtomicU64,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Session {
            config: Mutex::new(TvConfig::default()),
            conn: Mutex::new(None),
            pointer: Mutex::new(None),
            events: Arc::new(Mutex::new(VecDeque::new())),
            last_info: Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn configure(&self, config: TvConfig) {
        *self.config.lock().unwrap() = config;
    }

    fn push_event(&self, evento: Value) {
        if let Ok(mut fila) = self.events.lock() {
            if fila.len() > 200 {
                fila.pop_front();
            }
            fila.push_back(evento);
        }
    }

    pub fn is_connected(&self) -> bool {
        self.conn
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| c.alive.load(Ordering::SeqCst))
            .unwrap_or(false)
    }

    /// Conecta e pareia. Se a TV mostrar o aviso, um evento
    /// pairing_prompt entra na fila para a interface avisar quem usa
    /// enquanto esta chamada espera o aceite, até 90 segundos.
    pub fn connect(&self) -> Result<ConnectInfo> {
        if self.is_connected() {
            if let Some(info) = self.last_info.lock().unwrap().clone() {
                return Ok(info);
            }
        }
        self.disconnect();
        let config = self.config.lock().unwrap().clone();
        if config.ip.is_empty() {
            return Err("nenhuma TV configurada".to_string());
        }

        let url_segura = format!("wss://{}:3001/", config.ip);
        let (mut ws, cert, seguro) = match conectar(&url_segura, config.cert_sha256.as_deref()) {
            Ok((ws, cert)) => (ws, cert, true),
            Err(WsError::CertificadoTrocado) => return Err(WsError::CertificadoTrocado.to_string()),
            Err(e) => {
                if config.cert_sha256.is_some() {
                    return Err(format!(
                        "{e}. Com certificado fixado não caio para a porta pura."
                    ));
                }
                // Firmware antigo só fala WebSocket puro na 3000.
                let url_pura = format!("ws://{}:3000/", config.ip);
                match conectar(&url_pura, None) {
                    Ok((ws, _)) => (ws, None, false),
                    Err(_) => return Err(e.to_string()),
                }
            }
        };
        timeout_leitura(&ws, Duration::from_millis(200));

        let hello = self.hello(&mut ws);
        let client_key = self.registrar(&mut ws, config.client_key.as_deref())?;

        let conn = Arc::new(Connection {
            ws: Arc::new(Mutex::new(ws)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            alive: Arc::new(AtomicBool::new(true)),
        });
        *self.conn.lock().unwrap() = Some(conn.clone());
        self.spawn_reader(conn);

        // Aprende os MACs com a TV ligada, para o Wake-on-LAN depois.
        let macs = self
            .request("ssap://com.webos.service.connectionmanager/getinfo", None)
            .map(|p| parse::parse_macs(&p))
            .unwrap_or_else(|_| json!({"macWifi": null, "macWired": null}));

        let info = ConnectInfo {
            ip: config.ip.clone(),
            secure: seguro,
            client_key: client_key.clone(),
            cert_sha256: cert.clone(),
            hello,
            mac_wifi: macs["macWifi"].as_str().map(str::to_string),
            mac_wired: macs["macWired"].as_str().map(str::to_string),
        };
        {
            let mut cfg = self.config.lock().unwrap();
            cfg.client_key = client_key;
            if cert.is_some() {
                cfg.cert_sha256 = cert;
            }
        }
        *self.last_info.lock().unwrap() = Some(info.clone());
        self.push_event(json!({"type": "connected", "ip": info.ip}));
        Ok(info)
    }

    fn hello(&self, ws: &mut Ws) -> Value {
        let pedido = json!({"type": "hello", "id": "hello"}).to_string();
        if ws.send(Message::Text(pedido.into())).is_err() {
            return json!({});
        }
        let fim = Instant::now() + Duration::from_secs(3);
        while Instant::now() < fim {
            match ler_mensagem(ws) {
                Leitura::Texto(texto) => {
                    if let Ok(msg) = serde_json::from_str::<Value>(&texto) {
                        if msg["type"] == "hello" || msg["id"] == "hello" {
                            return msg["payload"].clone();
                        }
                        self.push_event(msg);
                    }
                }
                Leitura::Timeout => continue,
                Leitura::Fechou => break,
            }
        }
        json!({})
    }

    fn registrar(&self, ws: &mut Ws, client_key: Option<&str>) -> Result<Option<String>> {
        let pedido = mensagem_registro(client_key).to_string();
        ws.send(Message::Text(pedido.into()))
            .map_err(|e| format!("falha ao enviar o registro: {e}"))?;
        let fim = Instant::now() + Duration::from_secs(90);
        while Instant::now() < fim {
            match ler_mensagem(ws) {
                Leitura::Texto(texto) => {
                    let msg: Value = match serde_json::from_str(&texto) {
                        Ok(m) => m,
                        Err(_) => continue,
                    };
                    if msg["id"] != "register" {
                        self.push_event(msg);
                        continue;
                    }
                    match msg["type"].as_str() {
                        Some("response") => {
                            self.push_event(json!({"type": "pairing_prompt"}));
                        }
                        Some("registered") => {
                            return Ok(msg["payload"]["client-key"].as_str().map(str::to_string));
                        }
                        Some("error") => {
                            return Err(format!(
                                "pareamento recusado pela TV: {}",
                                msg["error"].as_str().unwrap_or("sem detalhe")
                            ));
                        }
                        _ => {}
                    }
                }
                Leitura::Timeout => continue,
                Leitura::Fechou => {
                    return Err("a TV fechou a conexão durante o pareamento".to_string())
                }
            }
        }
        Err("tempo esgotado esperando o aceite do pareamento na TV".to_string())
    }

    fn spawn_reader(&self, conn: Arc<Connection>) {
        let events = self.events.clone();
        std::thread::spawn(move || {
            while conn.alive.load(Ordering::SeqCst) {
                let leitura = {
                    let mut ws = conn.ws.lock().unwrap();
                    ler_mensagem(&mut ws)
                };
                match leitura {
                    Leitura::Texto(texto) => {
                        let msg: Value = match serde_json::from_str(&texto) {
                            Ok(m) => m,
                            Err(_) => continue,
                        };
                        let id = msg["id"].as_str().unwrap_or("").to_string();
                        let destino = conn.pending.lock().unwrap().remove(&id);
                        match destino {
                            Some(tx) => {
                                let _ = tx.send(msg);
                            }
                            None => {
                                if let Ok(mut fila) = events.lock() {
                                    if fila.len() > 200 {
                                        fila.pop_front();
                                    }
                                    fila.push_back(msg);
                                }
                            }
                        }
                    }
                    Leitura::Timeout => std::thread::sleep(Duration::from_millis(10)),
                    Leitura::Fechou => break,
                }
            }
            conn.alive.store(false, Ordering::SeqCst);
            let pendentes: Vec<Sender<Value>> = conn
                .pending
                .lock()
                .unwrap()
                .drain()
                .map(|(_, tx)| tx)
                .collect();
            for tx in pendentes {
                let _ = tx.send(json!({
                    "type": "error",
                    "error": "a conexão com a TV caiu"
                }));
            }
            if let Ok(mut fila) = events.lock() {
                fila.push_back(json!({"type": "disconnected"}));
            }
        });
    }

    pub fn disconnect(&self) {
        if let Some(pointer) = self.pointer.lock().unwrap().take() {
            pointer.alive.store(false, Ordering::SeqCst);
            if let Ok(mut ws) = pointer.ws.lock() {
                let _ = ws.close(None);
            }
        }
        if let Some(conn) = self.conn.lock().unwrap().take() {
            conn.alive.store(false, Ordering::SeqCst);
            if let Ok(mut ws) = conn.ws.lock() {
                let _ = ws.close(None);
            }
        }
    }

    fn connection(&self) -> Result<Arc<Connection>> {
        if !self.is_connected() {
            self.connect()?;
        }
        self.conn
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "sem conexão com a TV".to_string())
    }

    fn send_json(&self, conn: &Connection, msg: &Value) -> Result<()> {
        let mut ws = conn.ws.lock().unwrap();
        ws.send(Message::Text(msg.to_string().into())).map_err(|e| {
            conn.alive.store(false, Ordering::SeqCst);
            format!("falha ao enviar para a TV: {e}")
        })
    }

    /// Pedido SSAP com resposta. Reconecta uma vez se a conexão caiu.
    pub fn request(&self, uri: &str, payload: Option<Value>) -> Result<Value> {
        match self.request_once(uri, payload.clone()) {
            Ok(v) => Ok(v),
            Err(e) => {
                if self.is_connected() {
                    Err(e)
                } else {
                    self.connect()?;
                    self.request_once(uri, payload)
                }
            }
        }
    }

    fn request_once(&self, uri: &str, payload: Option<Value>) -> Result<Value> {
        let conn = self.connection()?;
        let id = format!("req_{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let (tx, rx): (Sender<Value>, Receiver<Value>) = channel();
        conn.pending.lock().unwrap().insert(id.clone(), tx);
        let mut msg = json!({"type": "request", "id": id, "uri": uri});
        if let Some(p) = payload {
            msg["payload"] = p;
        }
        if let Err(e) = self.send_json(&conn, &msg) {
            conn.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        let resposta = rx
            .recv_timeout(Duration::from_secs(10))
            .map_err(|_| format!("a TV não respondeu a {uri}"))?;
        if resposta["type"] == "error" {
            return Err(resposta["error"]
                .as_str()
                .unwrap_or("erro sem detalhe da TV")
                .to_string());
        }
        let payload = resposta["payload"].clone();
        if payload["returnValue"] == false {
            return Err(payload["errorText"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| format!("a TV recusou {uri}")));
        }
        Ok(payload)
    }

    /// Assina um serviço SSAP. Os eventos chegam pela fila de
    /// poll_events com o id devolvido aqui.
    pub fn subscribe(&self, uri: &str, payload: Option<Value>) -> Result<String> {
        let conn = self.connection()?;
        let id = format!("sub_{}", self.next_id.fetch_add(1, Ordering::SeqCst));
        let mut msg = json!({"type": "subscribe", "id": id, "uri": uri});
        if let Some(p) = payload {
            msg["payload"] = p;
        }
        self.send_json(&conn, &msg)?;
        Ok(id)
    }

    pub fn unsubscribe(&self, id: &str) -> Result<()> {
        let conn = self.connection()?;
        self.send_json(&conn, &json!({"type": "unsubscribe", "id": id}))
    }

    pub fn poll_events(&self, wait_ms: u64) -> Vec<Value> {
        let fim = Instant::now() + Duration::from_millis(wait_ms);
        loop {
            {
                let mut fila = self.events.lock().unwrap();
                if !fila.is_empty() {
                    return fila.drain(..).collect();
                }
            }
            if Instant::now() >= fim {
                return Vec::new();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn ensure_pointer(&self) -> Result<Arc<Pointer>> {
        if let Some(p) = self.pointer.lock().unwrap().clone() {
            if p.alive.load(Ordering::SeqCst) {
                return Ok(p);
            }
        }
        let payload = self.request(
            "ssap://com.webos.service.networkinput/getPointerInputSocket",
            None,
        )?;
        let caminho = payload["socketPath"]
            .as_str()
            .ok_or("a TV não devolveu o soquete de botões")?
            .to_string();
        let config = self.config.lock().unwrap().clone();
        let (ws, _cert) =
            conectar(&caminho, config.cert_sha256.as_deref()).map_err(|e| e.to_string())?;
        timeout_leitura(&ws, Duration::from_millis(100));
        let pointer = Arc::new(Pointer {
            ws: Arc::new(Mutex::new(ws)),
            alive: Arc::new(AtomicBool::new(true)),
        });
        *self.pointer.lock().unwrap() = Some(pointer.clone());
        let leitor = pointer.clone();
        std::thread::spawn(move || {
            while leitor.alive.load(Ordering::SeqCst) {
                let leitura = {
                    let mut ws = leitor.ws.lock().unwrap();
                    ler_mensagem(&mut ws)
                };
                match leitura {
                    Leitura::Timeout => std::thread::sleep(Duration::from_millis(10)),
                    Leitura::Fechou => break,
                    Leitura::Texto(_) => {}
                }
            }
            leitor.alive.store(false, Ordering::SeqCst);
        });
        Ok(pointer)
    }

    fn send_pointer_frame(&self, frame: &str) -> Result<()> {
        for tentativa in 0..2 {
            let pointer = self.ensure_pointer()?;
            let resultado = {
                let mut ws = pointer.ws.lock().unwrap();
                ws.send(Message::Text(frame.to_string().into()))
            };
            match resultado {
                Ok(()) => return Ok(()),
                Err(e) => {
                    pointer.alive.store(false, Ordering::SeqCst);
                    *self.pointer.lock().unwrap() = None;
                    if tentativa == 1 {
                        return Err(format!("falha ao enviar o botão: {e}"));
                    }
                }
            }
        }
        unreachable!()
    }

    pub fn button(&self, nome: &str) -> Result<()> {
        if !parse::button_valido(nome) {
            return Err(format!("botão desconhecido: {nome}"));
        }
        self.send_pointer_frame(&parse::button_frame(nome))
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
                self.configure(TvConfig {
                    ip: texto("ip").ok_or("ip ausente")?,
                    client_key: texto("clientKey"),
                    cert_sha256: texto("certSha256"),
                });
                let info = self.connect()?;
                Ok(serde_json::to_value(info).unwrap_or(json!({})))
            }
            "disconnect" => {
                self.disconnect();
                Ok(json!({"disconnected": true}))
            }
            "status" => Ok(json!({
                "connected": self.is_connected(),
                "version": crate::VERSION,
            })),
            "button" => {
                self.button(&texto("name").ok_or("name ausente")?)?;
                Ok(json!({"sent": true}))
            }
            "move" => {
                self.send_pointer_frame(&parse::move_frame(
                    cmd["dx"].as_i64().unwrap_or(0),
                    cmd["dy"].as_i64().unwrap_or(0),
                ))?;
                Ok(json!({"sent": true}))
            }
            "click" => {
                self.send_pointer_frame(parse::CLICK_FRAME)?;
                Ok(json!({"sent": true}))
            }
            "scroll" => {
                self.send_pointer_frame(&parse::scroll_frame(
                    cmd["dx"].as_i64().unwrap_or(0),
                    cmd["dy"].as_i64().unwrap_or(0),
                ))?;
                Ok(json!({"sent": true}))
            }
            "request" => {
                let uri = texto("uri").ok_or("uri ausente")?;
                let payload = cmd.get("payload").cloned();
                self.request(&uri, payload)
            }
            "subscribe" => {
                let uri = texto("uri").ok_or("uri ausente")?;
                let id = self.subscribe(&uri, cmd.get("payload").cloned())?;
                Ok(json!({"id": id}))
            }
            "unsubscribe" => {
                self.unsubscribe(&texto("id").ok_or("id ausente")?)?;
                Ok(json!({"sent": true}))
            }
            "poll_events" => Ok(json!(self.poll_events(cmd["waitMs"].as_u64().unwrap_or(0)))),
            "list_apps" => {
                let payload =
                    self.request("ssap://com.webos.applicationManager/listLaunchPoints", None)?;
                Ok(serde_json::to_value(parse::parse_apps(&payload)).unwrap_or(json!([])))
            }
            "launch_app" => self.request(
                "ssap://system.launcher/launch",
                Some(json!({"id": texto("id").ok_or("id ausente")?})),
            ),
            "list_inputs" => {
                let payload = self.request("ssap://tv/getExternalInputList", None)?;
                Ok(serde_json::to_value(parse::parse_inputs(&payload)).unwrap_or(json!([])))
            }
            "switch_input" => self.request(
                "ssap://tv/switchInput",
                Some(json!({"inputId": texto("id").ok_or("id ausente")?})),
            ),
            "get_volume" => {
                let payload = self.request("ssap://audio/getVolume", None)?;
                Ok(parse::parse_volume(&payload))
            }
            "set_volume" => self.request(
                "ssap://audio/setVolume",
                Some(json!({"volume": cmd["volume"].as_i64().ok_or("volume ausente")?})),
            ),
            "volume_up" => self.request("ssap://audio/volumeUp", None),
            "volume_down" => self.request("ssap://audio/volumeDown", None),
            "set_mute" => self.request(
                "ssap://audio/setMute",
                Some(json!({"mute": cmd["muted"].as_bool().unwrap_or(true)})),
            ),
            "turn_off" => self.request("ssap://system/turnOff", None),
            "power_state" => {
                self.request("ssap://com.webos.service.tvpower/power/getPowerState", None)
            }
            "foreground_app" => self.request(
                "ssap://com.webos.applicationManager/getForegroundAppInfo",
                None,
            ),
            "learn_network" => {
                let payload =
                    self.request("ssap://com.webos.service.connectionmanager/getinfo", None)?;
                Ok(parse::parse_macs(&payload))
            }
            "ime_subscribe" => {
                let id =
                    self.subscribe("ssap://com.webos.service.ime/registerRemoteKeyboard", None)?;
                Ok(json!({"id": id}))
            }
            "ime_insert" => self.request(
                "ssap://com.webos.service.ime/insertText",
                Some(json!({
                    "text": texto("text").ok_or("text ausente")?,
                    "replace": cmd["replace"].as_i64().unwrap_or(0),
                })),
            ),
            "ime_delete" => self.request(
                "ssap://com.webos.service.ime/deleteCharacters",
                Some(json!({"count": cmd["count"].as_i64().unwrap_or(1)})),
            ),
            "ime_enter" => self.request("ssap://com.webos.service.ime/sendEnterKey", None),
            _ => Err(format!("operação desconhecida: {op}")),
        }
    }
}

enum Leitura {
    Texto(String),
    Timeout,
    Fechou,
}

fn ler_mensagem(ws: &mut Ws) -> Leitura {
    match ws.read() {
        Ok(Message::Text(texto)) => Leitura::Texto(texto.to_string()),
        Ok(Message::Binary(dados)) => Leitura::Texto(String::from_utf8_lossy(&dados).into_owned()),
        Ok(Message::Ping(dados)) => {
            let _ = ws.send(Message::Pong(dados));
            Leitura::Timeout
        }
        Ok(Message::Pong(_)) => Leitura::Timeout,
        Ok(Message::Close(_)) => Leitura::Fechou,
        Ok(Message::Frame(_)) => Leitura::Timeout,
        Err(tungstenite::Error::Io(e))
            if e.kind() == std::io::ErrorKind::WouldBlock
                || e.kind() == std::io::ErrorKind::TimedOut =>
        {
            Leitura::Timeout
        }
        Err(_) => Leitura::Fechou,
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
        assert_eq!(saida["result"]["version"], crate::VERSION);
    }

    #[test]
    fn botao_invalido_nao_vai_para_tv() {
        let session = Session::new();
        assert!(session.button("QUALQUER").is_err());
    }

    #[test]
    fn poll_events_vazio_nao_trava() {
        let session = Session::new();
        assert!(session.poll_events(0).is_empty());
    }
}
