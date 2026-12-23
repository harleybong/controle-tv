//! Adaptador LG webOS: conexão principal SSAP, soquete de botões
//! persistente e os comandos específicos do sistema.
//!
//! Testado em TV webOS 4.4 real. A thread leitora distribui
//! respostas para quem pediu e guarda os
//! eventos de assinatura numa fila que a interface recolhe com
//! poll_events. Botões vão pelo segundo WebSocket, que fica aberto
//! durante a sessão inteira: fechar logo depois de enviar perde o
//! botão, como a prova na TV real mostrou. Se o soquete de botões
//! cair, ele é reaberto uma vez e o botão é reenviado.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tungstenite::Message;

use crate::adapter::{Capabilities, ConnectInfo, TvAdapter, TvConfig, TvSystem};
use crate::discovery;
use crate::i18n;
use crate::manifest::mensagem_registro;
use crate::parse;
use crate::ws::{conectar, timeout_leitura, Ws, WsError};
use crate::Result;

struct Connection {
    ws: Arc<Mutex<Ws>>,
    pending: Arc<Mutex<HashMap<String, Sender<Value>>>>,
    alive: Arc<AtomicBool>,
}

struct Pointer {
    ws: Arc<Mutex<Ws>>,
    alive: Arc<AtomicBool>,
}

/// Fila de eventos com aviso: quem recolhe dorme na Condvar até um
/// evento chegar ou o prazo vencer, sem laço de espera ativa.
struct EventQueue {
    fila: Mutex<VecDeque<Value>>,
    aviso: Condvar,
}

impl EventQueue {
    fn new() -> Self {
        EventQueue {
            fila: Mutex::new(VecDeque::new()),
            aviso: Condvar::new(),
        }
    }

    fn push(&self, evento: Value) {
        if let Ok(mut fila) = self.fila.lock() {
            if fila.len() > 200 {
                fila.pop_front();
            }
            fila.push_back(evento);
            self.aviso.notify_all();
        }
    }

    fn drain_wait(&self, wait_ms: u64) -> Vec<Value> {
        let fim = Instant::now() + Duration::from_millis(wait_ms);
        let mut fila = match self.fila.lock() {
            Ok(f) => f,
            Err(_) => return Vec::new(),
        };
        loop {
            if !fila.is_empty() {
                return fila.drain(..).collect();
            }
            let restante = fim.saturating_duration_since(Instant::now());
            if restante.is_zero() {
                return Vec::new();
            }
            let (guard, _) = match self.aviso.wait_timeout(fila, restante) {
                Ok(par) => par,
                Err(_) => return Vec::new(),
            };
            fila = guard;
        }
    }
}

pub struct LgAdapter {
    config: Mutex<TvConfig>,
    conn: Mutex<Option<Arc<Connection>>>,
    pointer: Mutex<Option<Arc<Pointer>>>,
    events: Arc<EventQueue>,
    last_info: Mutex<Option<ConnectInfo>>,
    next_id: AtomicU64,
}

impl Default for LgAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl LgAdapter {
    pub fn new() -> Self {
        LgAdapter {
            config: Mutex::new(TvConfig::default()),
            conn: Mutex::new(None),
            pointer: Mutex::new(None),
            events: Arc::new(EventQueue::new()),
            last_info: Mutex::new(None),
            next_id: AtomicU64::new(1),
        }
    }

    pub fn configure(&self, config: TvConfig) {
        *self.config.lock().unwrap() = config;
    }

    fn push_event(&self, evento: Value) {
        self.events.push(evento);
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
            return Err(i18n::msg("no_tv_configured"));
        }

        let url_segura = format!("wss://{}:3001/", config.ip);
        let (mut ws, cert, seguro) = match conectar(&url_segura, config.cert_sha256.as_deref()) {
            Ok((ws, cert)) => (ws, cert, true),
            Err(WsError::CertificadoTrocado) => return Err(WsError::CertificadoTrocado.to_string()),
            Err(e) => {
                if config.cert_sha256.is_some() {
                    return Err(i18n::fmt("pinned_cert_no_plain", &[&e.to_string()]));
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

        // TV já pareada: hello curto, a resposta que importa é a
        // do registro. Primeiro pareamento mantém a espera cheia.
        let hello = self.hello(
            &mut ws,
            if config.client_key.is_some() {
                Duration::from_millis(600)
            } else {
                Duration::from_secs(3)
            },
        );
        let client_key = self.registrar(&mut ws, config.client_key.as_deref())?;

        let conn = Arc::new(Connection {
            ws: Arc::new(Mutex::new(ws)),
            pending: Arc::new(Mutex::new(HashMap::new())),
            alive: Arc::new(AtomicBool::new(true)),
        });
        *self.conn.lock().unwrap() = Some(conn.clone());
        self.spawn_reader(conn);

        // Aprende os MACs com a TV ligada, para o Wake-on-LAN depois.
        // Se falhar, a conexão continua, mas o erro vai no aviso em
        // vez de sumir: sem MAC o Wake-on-LAN não funciona e quem
        // usa precisa saber.
        // MACs já guardados não são relidos no caminho crítico.
        let (macs, warning) = if config.known_mac_wifi.is_some() && config.known_mac_wired.is_some()
        {
            (
                json!({
                    "macWifi": config.known_mac_wifi,
                    "macWired": config.known_mac_wired,
                }),
                None,
            )
        } else {
            match self.request("ssap://com.webos.service.connectionmanager/getinfo", None) {
                Ok(p) => (parse::parse_macs(&p), None),
                Err(e) => (
                    json!({
                        "macWifi": config.known_mac_wifi,
                        "macWired": config.known_mac_wired,
                    }),
                    Some(i18n::fmt("mac_read_warning", &[&e])),
                ),
            }
        };

        // Nome real da TV e modelo, campos comuns a todas as
        // marcas e separados: modelo nunca entra como nome. Na
        // webOS 4.4 o SSAP só devolve o modelo, então o nome
        // configurado vem da descoberta SSDP direcionada ao IP,
        // o mesmo nome que aparece ao transmitir a tela. Se tudo
        // falhar, segue sem nome, sem aviso: é enfeite, não função.
        // Nome e modelo guardados pulam SSAP e SSDP. Faltando
        // algum, lê o que falta, e a busca do nome por SSDP sai
        // do caminho crítico quando já há nome guardado: a
        // atualização dele vai em segundo plano, por evento.
        let (tv_model, tv_name) = if config.known_tv_name.is_some()
            && config.known_tv_model.is_some()
        {
            (config.known_tv_model.clone(), config.known_tv_name.clone())
        } else {
            let sistema = self.request("ssap://system/getSystemInfo", None).ok();
            let modelo = sistema
                .as_ref()
                .and_then(parse::parse_tv_model)
                .or_else(|| config.known_tv_model.clone());
            let nome = sistema
                .as_ref()
                .and_then(parse::parse_tv_name)
                .or_else(|| config.known_tv_name.clone())
                .or_else(|| discovery::ssdp_name_for_ip(&config.ip, Duration::from_millis(1500)));
            (modelo, nome)
        };

        let info = ConnectInfo {
            system: TvSystem::LgWebOs.id().to_string(),
            ip: config.ip.clone(),
            secure: seguro,
            client_key: client_key.clone(),
            cert_sha256: cert.clone(),
            hello,
            mac_wifi: macs["macWifi"].as_str().map(str::to_string),
            mac_wired: macs["macWired"].as_str().map(str::to_string),
            tv_name: tv_name.clone(),
            tv_model,
            warning,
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
        // Nome real atualizado em segundo plano, sem segurar a
        // reconexão. Só avisa se mudou de verdade.
        if config.client_key.is_some() {
            let events = self.events.clone();
            let ip = config.ip.clone();
            let conhecido = tv_name.clone();
            std::thread::spawn(move || {
                if let Some(nome) = discovery::ssdp_name_for_ip(&ip, Duration::from_millis(1500)) {
                    if Some(&nome) != conhecido.as_ref() {
                        events.push(json!({"type": "tv_name", "tv_name": nome}));
                    }
                }
            });
        }
        Ok(info)
    }

    fn hello(&self, ws: &mut Ws, espera: Duration) -> Value {
        let pedido = json!({"type": "hello", "id": "hello"}).to_string();
        if ws.send(Message::Text(pedido.into())).is_err() {
            return json!({});
        }
        let fim = Instant::now() + espera;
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
            .map_err(|e| i18n::fmt("register_send_failed", &[&e.to_string()]))?;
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
                            let detalhe = msg["error"]
                                .as_str()
                                .map(str::to_string)
                                .unwrap_or_else(|| i18n::msg("no_detail"));
                            return Err(i18n::fmt("pairing_refused", &[&detalhe]));
                        }
                        _ => {}
                    }
                }
                Leitura::Timeout => continue,
                Leitura::Fechou => return Err(i18n::msg("pairing_closed")),
            }
        }
        Err(i18n::msg("pairing_timeout"))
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
                            None => events.push(msg),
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
                    "error": i18n::msg("connection_dropped")
                }));
            }
            events.push(json!({"type": "disconnected"}));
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
            .ok_or_else(|| i18n::msg("no_connection"))
    }

    fn send_json(&self, conn: &Connection, msg: &Value) -> Result<()> {
        let mut ws = conn.ws.lock().unwrap();
        ws.send(Message::Text(msg.to_string().into())).map_err(|e| {
            conn.alive.store(false, Ordering::SeqCst);
            i18n::fmt("send_failed", &[&e.to_string()])
        })
    }

    /// Pedido SSAP com resposta. Reconecta uma vez se a conexão caiu.
    pub fn request(&self, uri: &str, payload: Option<Value>) -> Result<Value> {
        match self.request_once(uri, payload.clone(), Duration::from_secs(10)) {
            Ok(v) => Ok(v),
            Err(e) => {
                if self.is_connected() {
                    Err(e)
                } else {
                    self.connect()?;
                    self.request_once(uri, payload, Duration::from_secs(10))
                }
            }
        }
    }

    /// Verificação curta ao voltar ao app: 1 segundo e sem
    /// reconectar por dentro. Sem resposta, marca caída e quem
    /// chama reconecta na hora, em vez de esperar 10 segundos.
    pub fn ping(&self) -> Result<Value> {
        if !self.is_connected() {
            return Err(i18n::msg("no_connection"));
        }
        let payload = self.request_once("ssap://audio/getVolume", None, Duration::from_secs(1))?;
        Ok(parse::parse_volume(&payload))
    }

    fn request_once(&self, uri: &str, payload: Option<Value>, espera: Duration) -> Result<Value> {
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
        let resposta = match rx.recv_timeout(espera) {
            Ok(r) => r,
            Err(_) => {
                // Sem resposta no prazo a conexão não é
                // confiável: marca caída para o estado não mentir e
                // a próxima requisição reconectar.
                conn.pending.lock().unwrap().remove(&id);
                conn.alive.store(false, Ordering::SeqCst);
                return Err(i18n::fmt("tv_no_response", &[uri]));
            }
        };
        if resposta["type"] == "error" {
            return Err(resposta["error"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| i18n::msg("tv_error_no_detail")));
        }
        let payload = resposta["payload"].clone();
        if payload["returnValue"] == false {
            return Err(payload["errorText"]
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| i18n::fmt("tv_refused", &[uri])));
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
        self.events.drain_wait(wait_ms)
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
            .ok_or_else(|| i18n::msg("no_pointer_socket"))?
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
                        return Err(i18n::fmt("button_send_failed", &[&e.to_string()]));
                    }
                }
            }
        }
        unreachable!()
    }

    pub fn button(&self, nome: &str) -> Result<()> {
        if !parse::button_valido(nome) {
            return Err(i18n::fmt("unknown_button", &[nome]));
        }
        self.send_pointer_frame(&parse::button_frame(nome))
    }

    fn texto(cmd: &Value, chave: &str) -> Option<String> {
        cmd[chave].as_str().map(str::to_string)
    }
}

impl TvAdapter for LgAdapter {
    fn system(&self) -> TvSystem {
        TvSystem::LgWebOs
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            buttons: true,
            apps: true,
            inputs: true,
            volume: true,
            keyboard: true,
            wake_on_lan: true,
            tested: true,
        }
    }

    fn configure(&self, config: TvConfig) {
        LgAdapter::configure(self, config);
    }

    fn connect(&self) -> Result<ConnectInfo> {
        LgAdapter::connect(self)
    }

    fn disconnect(&self) {
        LgAdapter::disconnect(self);
    }

    fn is_connected(&self) -> bool {
        LgAdapter::is_connected(self)
    }

    fn button(&self, name: &str) -> Result<()> {
        LgAdapter::button(self, name)
    }

    fn poll_events(&self, wait_ms: u64) -> Vec<Value> {
        LgAdapter::poll_events(self, wait_ms)
    }

    fn command(&self, op: &str, cmd: &Value) -> Result<Value> {
        let texto = |chave: &str| Self::texto(cmd, chave);
        match op {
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
                let uri = texto("uri").ok_or_else(|| i18n::fmt("missing_field", &["uri"]))?;
                let payload = cmd.get("payload").cloned();
                self.request(&uri, payload)
            }
            "subscribe" => {
                let uri = texto("uri").ok_or_else(|| i18n::fmt("missing_field", &["uri"]))?;
                let id = self.subscribe(&uri, cmd.get("payload").cloned())?;
                Ok(json!({"id": id}))
            }
            "unsubscribe" => {
                self.unsubscribe(&texto("id").ok_or_else(|| i18n::fmt("missing_field", &["id"]))?)?;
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
                Some(json!({"id": texto("id").ok_or_else(|| i18n::fmt("missing_field", &["id"]))?})),
            ),
            "list_inputs" => {
                let payload = self.request("ssap://tv/getExternalInputList", None)?;
                Ok(serde_json::to_value(parse::parse_inputs(&payload)).unwrap_or(json!([])))
            }
            "switch_input" => self.request(
                "ssap://tv/switchInput",
                Some(json!({"inputId": texto("id").ok_or_else(|| i18n::fmt("missing_field", &["id"]))?})),
            ),
            "ping" => self.ping(),
            "get_volume" => {
                let payload = self.request("ssap://audio/getVolume", None)?;
                Ok(parse::parse_volume(&payload))
            }
            "set_volume" => self.request(
                "ssap://audio/setVolume",
                Some(json!({"volume": cmd["volume"].as_i64().ok_or_else(|| i18n::fmt("missing_field", &["volume"]))?})),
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
                    "text": texto("text").ok_or_else(|| i18n::fmt("missing_field", &["text"]))?,
                    "replace": cmd["replace"].as_i64().unwrap_or(0),
                })),
            ),
            "ime_delete" => self.request(
                "ssap://com.webos.service.ime/deleteCharacters",
                Some(json!({"count": cmd["count"].as_i64().unwrap_or(1)})),
            ),
            "ime_enter" => self.request("ssap://com.webos.service.ime/sendEnterKey", None),
            _ => Err(i18n::fmt("unknown_operation_lg", &[op])),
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
    fn lg_declara_capacidades_e_sistema() {
        let adapter = LgAdapter::new();
        assert_eq!(adapter.system(), TvSystem::LgWebOs);
        let caps = adapter.capabilities();
        assert!(caps.buttons && caps.apps && caps.inputs);
        assert!(caps.volume && caps.keyboard && caps.wake_on_lan);
        assert!(caps.tested);
        assert!(adapter.command("nada", &json!({})).is_err());
    }

    #[test]
    fn botao_invalido_nao_vai_para_tv() {
        let session = LgAdapter::new();
        assert!(session.button("QUALQUER").is_err());
    }

    #[test]
    fn poll_events_vazio_nao_trava() {
        let session = LgAdapter::new();
        assert!(session.poll_events(0).is_empty());
    }

    #[test]
    fn fila_de_eventos_acorda_quem_espera() {
        let fila = Arc::new(EventQueue::new());
        let espera = fila.clone();
        let inicio = Instant::now();
        let leitor = std::thread::spawn(move || espera.drain_wait(5_000));
        std::thread::sleep(Duration::from_millis(50));
        fila.push(json!({"type": "connected"}));
        let eventos = leitor.join().unwrap();
        assert_eq!(eventos.len(), 1);
        assert!(inicio.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn desconectar_marca_estado_e_preserva_a_fila() {
        // Reconexão na volta ao app depende disto: estado honesto
        // depois da queda e eventos guardados para entregar.
        let adapter = LgAdapter::new();
        adapter.push_event(json!({"type": "disconnected"}));
        adapter.disconnect();
        assert!(!adapter.is_connected());
        let eventos = adapter.poll_events(0);
        assert_eq!(eventos.len(), 1);
        assert_eq!(eventos[0]["type"], "disconnected");
    }

    #[test]
    fn fila_de_eventos_respeita_o_prazo() {
        let fila = EventQueue::new();
        let inicio = Instant::now();
        assert!(fila.drain_wait(60).is_empty());
        assert!(inicio.elapsed() >= Duration::from_millis(50));
    }
}
