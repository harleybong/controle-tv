//! Adaptador Samsung Tizen, TVs de 2016 em diante.
//!
//! Implementado sem teste em TV real até alguém confirmar numa TV de
//! verdade. A tela diz isso e o relatório de conexão copiável, sem
//! dado pessoal, existe para quem testar mandar evidência de volta.
//!
//! Protocolo conferido na referência aberta citada no plano
//! multimarcas, o adaptador ioBroker Samsung Tizen, e em projetos
//! abertos do mesmo canal: WebSocket seguro na porta 8002, canal
//! samsung.remote.control, nome do cliente em base64, aviso de
//! permitir na tela no primeiro pareamento e token guardado para as
//! próximas conexões. Botões são códigos KEY_ em JSON no método
//! ms.remote.control. Nome, modelo, MAC, estado de energia e suporte
//! a token vêm da API REST local na porta 8001, GET /api/v2/. Apps
//! instalados vêm do evento ed.installedApp.get, que alguns anos de
//! modelo nunca respondem, e a abertura direta usa ed.apps.launch
//! com a rota REST de aplicativos como segundo caminho, porque o
//! ano da TV muda qual dos dois funciona. Teclado é caractere a
//! caractere com SendInputString e SendInputEnd, sem espelhamento
//! do campo da TV. Só rede local, sem conta e sem nuvem.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tungstenite::Message;

use crate::adapter::{Capabilities, ConnectInfo, TvAdapter, TvConfig, TvSystem};
use crate::events::EventQueue;
use crate::i18n;
use crate::parse::AppItem;
use crate::ws::{conectar, ler_mensagem, timeout_leitura, Leitura, Ws, WsError};
use crate::Result;

/// Nome do cliente mostrado na TV ao parear. O token fica amarrado
/// a este nome, então ele não muda entre versões.
const CLIENT_NAME: &str = "Remo";

struct Connection {
    ws: Arc<Mutex<Ws>>,
    alive: Arc<AtomicBool>,
}

/// O que a API REST local devolve da TV, já limpo. MAC e nome ficam
/// só no aparelho, nunca vão para o relatório de conexão.
#[derive(Debug, Clone, Default)]
pub struct DeviceInfo {
    pub name: Option<String>,
    pub model: Option<String>,
    pub wifi_mac: Option<String>,
    pub power_state: Option<String>,
    pub token_auth: Option<bool>,
    pub network_type: Option<String>,
    pub os: Option<String>,
    pub rest_version: Option<String>,
}

pub struct SamsungAdapter {
    config: Mutex<TvConfig>,
    conn: Mutex<Option<Arc<Connection>>>,
    events: Arc<EventQueue>,
    last_info: Mutex<Option<ConnectInfo>>,
    last_device: Mutex<Option<DeviceInfo>>,
    apps_waiter: Arc<Mutex<Option<Sender<Value>>>>,
    /// Categoria do último erro, sem endereço nem token, para o
    /// relatório de conexão poder sair do aparelho sem dado pessoal.
    last_error: Mutex<Option<String>>,
    /// Portas do canal seguro, do canal puro e da REST local. Os
    /// valores reais são 8002, 8001 e 8001. O teste com TV simulada
    /// troca pelas portas livres dele.
    ws_port: u16,
    plain_port: u16,
    rest_port: u16,
}

impl Default for SamsungAdapter {
    fn default() -> Self {
        Self::new()
    }
}

impl SamsungAdapter {
    pub fn new() -> Self {
        SamsungAdapter {
            config: Mutex::new(TvConfig {
                system: TvSystem::SamsungTizen,
                ..TvConfig::default()
            }),
            conn: Mutex::new(None),
            events: Arc::new(EventQueue::new()),
            last_info: Mutex::new(None),
            last_device: Mutex::new(None),
            apps_waiter: Arc::new(Mutex::new(None)),
            last_error: Mutex::new(None),
            ws_port: 8002,
            plain_port: 8001,
            rest_port: 8001,
        }
    }

    fn note_error(&self, categoria: &str) {
        *self.last_error.lock().unwrap() = Some(categoria.to_string());
    }

    pub fn is_connected(&self) -> bool {
        self.conn
            .lock()
            .unwrap()
            .as_ref()
            .map(|c| c.alive.load(Ordering::SeqCst))
            .unwrap_or(false)
    }

    /// Conecta e pareia. Sem token guardado, a TV mostra o aviso de
    /// permitir na tela e um evento pairing_prompt entra na fila
    /// para a interface avisar quem usa enquanto esta chamada espera
    /// o aceite, até 90 segundos. Recusa não vira laço de novas
    /// tentativas, senão a TV mostra o aviso sem parar.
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

        // Estado, modelo e nome pela API REST local. Falhar aqui não
        // impede o canal de controle, só deixa os dados guardados
        // valendo, com aviso quando nem o MAC dá para aprender.
        let device = device_info_port(&config.ip, self.rest_port, Duration::from_millis(1200)).ok();
        if device.is_some() {
            *self.last_device.lock().unwrap() = device.clone();
        }
        let em_espera = device
            .as_ref()
            .and_then(|d| d.power_state.as_deref())
            .map(|p| p.eq_ignore_ascii_case("standby"))
            .unwrap_or(false);

        let token = config
            .client_key
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty() && *t != "0")
            .map(str::to_string);
        let mut url = format!(
            "wss://{}:{}/api/v2/channels/samsung.remote.control?name={}",
            config.ip,
            self.ws_port,
            base64_encode(CLIENT_NAME.as_bytes())
        );
        if let Some(token) = &token {
            url.push_str("&token=");
            url.push_str(&percent_encode(token));
        }

        let (mut ws, cert, seguro) = match conectar(&url, config.cert_sha256.as_deref()) {
            Ok((ws, cert)) => (ws, cert, true),
            Err(WsError::CertificadoTrocado) => {
                self.note_error("cert_changed");
                return Err(WsError::CertificadoTrocado.to_string());
            }
            Err(e) => {
                if config.cert_sha256.is_some() {
                    self.note_error("pinned_cert_no_plain");
                    return Err(i18n::fmt("pinned_cert_no_plain", &[&e.to_string()]));
                }
                // Modelo antigo sem suporte a token fala WebSocket
                // puro na 8001. Só cai para ele quando a própria TV
                // declarou não suportar token, nunca em silêncio
                // para quem já pareou no canal seguro.
                let sem_token = device
                    .as_ref()
                    .and_then(|d| d.token_auth)
                    .map(|suporta| !suporta)
                    .unwrap_or(false);
                if sem_token {
                    let url_pura = format!(
                        "ws://{}:{}/api/v2/channels/samsung.remote.control?name={}",
                        config.ip,
                        self.plain_port,
                        base64_encode(CLIENT_NAME.as_bytes())
                    );
                    match conectar(&url_pura, None) {
                        Ok((ws, _)) => (ws, None, false),
                        Err(_) => {
                            self.note_error("websocket_failed");
                            return Err(e.to_string());
                        }
                    }
                } else if em_espera {
                    // Em espera a REST responde e o canal seguro
                    // fica fechado. Dizer isso é mais honesto que um
                    // erro de soquete genérico.
                    self.note_error("standby");
                    return Err(i18n::msg("samsung_standby"));
                } else {
                    self.note_error("websocket_failed");
                    return Err(e.to_string());
                }
            }
        };
        timeout_leitura(&ws, Duration::from_millis(200));

        if token.is_none() {
            self.events.push(json!({"type": "pairing_prompt"}));
        }
        let token_novo = self.esperar_canal(&mut ws, token.is_some())?;
        let client_key = token_novo.or(token);

        let conn = Arc::new(Connection {
            ws: Arc::new(Mutex::new(ws)),
            alive: Arc::new(AtomicBool::new(true)),
        });
        *self.conn.lock().unwrap() = Some(conn.clone());
        self.spawn_reader(conn);

        let (mac_wifi, mac_wired, warning) = macs_da_tv(&device, &config);
        let tv_model = device
            .as_ref()
            .and_then(|d| d.model.clone())
            .or_else(|| config.known_tv_model.clone());
        let tv_name = device
            .as_ref()
            .and_then(|d| d.name.clone())
            .filter(|nome| Some(nome) != tv_model.as_ref())
            .or_else(|| config.known_tv_name.clone());

        let info = ConnectInfo {
            system: TvSystem::SamsungTizen.id().to_string(),
            ip: config.ip.clone(),
            secure: seguro,
            client_key: client_key.clone(),
            cert_sha256: cert.clone(),
            hello: json!({
                "powerState": device.as_ref().and_then(|d| d.power_state.clone()),
                "tokenAuthSupport": device.as_ref().and_then(|d| d.token_auth),
            }),
            mac_wifi,
            mac_wired,
            tv_name,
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
        *self.last_error.lock().unwrap() = None;
        self.events
            .push(json!({"type": "connected", "ip": info.ip}));
        Ok(info)
    }

    /// Espera o evento de canal aberto. O token do pareamento vem
    /// nele, em data.token. Aviso de não autorizado significa que a
    /// TV está mostrando o permitir na tela, então a espera continua
    /// e a interface é avisada. Tempo esgotado da TV e erro do canal
    /// são recusa, sem nova tentativa automática.
    fn esperar_canal(&self, ws: &mut Ws, tinha_token: bool) -> Result<Option<String>> {
        let espera = if tinha_token {
            Duration::from_secs(30)
        } else {
            Duration::from_secs(90)
        };
        let fim = Instant::now() + espera;
        while Instant::now() < fim {
            match ler_mensagem(ws) {
                Leitura::Texto(texto) => {
                    let msg: Value = match serde_json::from_str(&texto) {
                        Ok(m) => m,
                        Err(_) => continue,
                    };
                    match msg["event"].as_str() {
                        Some("ms.channel.connect") => {
                            return Ok(token_da_mensagem(&msg));
                        }
                        Some("ms.channel.unauthorized") => {
                            self.events.push(json!({"type": "pairing_prompt"}));
                        }
                        Some(evento @ ("ms.channel.timeOut" | "ms.error")) => {
                            self.note_error("pairing_refused");
                            return Err(i18n::fmt("pairing_refused", &[evento]));
                        }
                        _ => self.events.push(msg),
                    }
                }
                Leitura::Timeout => continue,
                Leitura::Fechou => {
                    self.note_error("pairing_closed");
                    return Err(i18n::msg("pairing_closed"));
                }
            }
        }
        self.note_error("pairing_timeout");
        Err(i18n::msg("pairing_timeout"))
    }

    fn spawn_reader(&self, conn: Arc<Connection>) {
        let events = self.events.clone();
        // A thread leitora entrega a lista de apps a quem pediu,
        // pelo mesmo canal de espera guardado no adaptador.
        let waiter_do_adaptador = self.apps_waiter.clone();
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
                        let evento = msg["event"].as_str().unwrap_or("").to_string();
                        if evento == "ed.installedApp.get" {
                            if let Some(tx) = waiter_do_adaptador.lock().unwrap().take() {
                                let _ = tx.send(msg);
                                continue;
                            }
                        }
                        if evento.contains("disconnect") {
                            break;
                        }
                        events.push(msg);
                    }
                    Leitura::Timeout => std::thread::sleep(Duration::from_millis(10)),
                    Leitura::Fechou => break,
                }
            }
            conn.alive.store(false, Ordering::SeqCst);
            if let Some(tx) = waiter_do_adaptador.lock().unwrap().take() {
                let _ = tx.send(json!({"event": "closed"}));
            }
            events.push(json!({"type": "disconnected"}));
        });
    }

    pub fn disconnect(&self) {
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

    fn send_json(&self, msg: &Value) -> Result<()> {
        let conn = self.connection()?;
        let mut ws = conn.ws.lock().unwrap();
        ws.send(Message::Text(msg.to_string().into())).map_err(|e| {
            conn.alive.store(false, Ordering::SeqCst);
            self.note_error("send_failed");
            i18n::fmt("send_failed", &[&e.to_string()])
        })
    }

    fn send_key(&self, codigo: &str) -> Result<()> {
        self.send_json(&key_message(codigo))
    }

    pub fn button(&self, nome: &str) -> Result<()> {
        let codigo = key_for(nome)
            .map(str::to_string)
            .or_else(|| {
                // Código KEY_ direto, validado, para botões que a
                // lista comum ainda não cobre.
                let valido = nome.starts_with("KEY_")
                    && nome.len() > 4
                    && nome
                        .chars()
                        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
                if valido {
                    Some(nome.to_string())
                } else {
                    None
                }
            })
            .ok_or_else(|| i18n::fmt("unknown_button", &[nome]))?;
        self.send_key(&codigo)
    }

    fn list_apps(&self) -> Result<Value> {
        self.connection()?;
        let (tx, rx) = channel::<Value>();
        *self.apps_waiter.lock().unwrap() = Some(tx);
        let pedido = json!({
            "method": "ms.channel.emit",
            "params": {"event": "ed.installedApp.get", "to": "host"}
        });
        if let Err(e) = self.send_json(&pedido) {
            *self.apps_waiter.lock().unwrap() = None;
            return Err(e);
        }
        // Alguns anos de modelo nunca respondem a lista. Esperar com
        // prazo e devolver vazio deixa a tela dizer isso com
        // honestidade, em vez de travar ou fingir que carregou.
        match rx.recv_timeout(Duration::from_secs(6)) {
            Ok(msg) if msg["event"] == "ed.installedApp.get" => {
                let apps = parse_installed_apps(&msg);
                Ok(serde_json::to_value(apps).unwrap_or(json!([])))
            }
            _ => {
                *self.apps_waiter.lock().unwrap() = None;
                self.note_error("apps_no_answer");
                Ok(json!([]))
            }
        }
    }

    fn launch_app(&self, id: &str) -> Result<Value> {
        let (app_id, tipo) = split_app_id(id);
        // Primeiro o canal de controle, com o tipo que a própria TV
        // devolveu na lista. Depois a rota REST de aplicativos como
        // segundo caminho, ignorando o resultado dela: em alguns
        // anos só um dos dois abre, e abrir duas vezes o mesmo app
        // não muda o estado.
        self.send_json(&launch_message(app_id, tipo))?;
        let ip = self.config.lock().unwrap().ip.clone();
        let _ = http_request(
            &ip,
            self.rest_port,
            "POST",
            &format!("/api/v2/applications/{}", percent_encode(app_id)),
            Duration::from_millis(1200),
        );
        Ok(json!({"sent": true}))
    }

    fn insert_text(&self, texto: &str) -> Result<Value> {
        // Caractere a caractere, do jeito que este canal aceita, sem
        // prometer espelhamento do campo da TV. Quebra de linha vira
        // Enter, igual ao teclado de verdade.
        for caractere in texto.chars() {
            if caractere == '\n' {
                self.send_key("KEY_ENTER")?;
            } else {
                let mut buf = [0u8; 4];
                let pedaco = caractere.encode_utf8(&mut buf);
                self.send_json(&text_message(pedaco))?;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.send_json(&text_end_message())?;
        Ok(json!({"sent": true}))
    }

    /// Relatório de conexão copiável, sem dado pessoal: sem IP, sem
    /// MAC, sem nome da TV, sem token e sem identificador do
    /// aparelho. Só sistema, modelo, estado e o que já foi provado
    /// nesta conexão, para quem testar em TV real mandar evidência.
    fn connection_report(&self) -> Value {
        let config = self.config.lock().unwrap().clone();
        let device = self.last_device.lock().unwrap().clone().or_else(|| {
            device_info_port(&config.ip, self.rest_port, Duration::from_millis(1500)).ok()
        });
        if device.is_some() {
            *self.last_device.lock().unwrap() = device.clone();
        }
        let sim_nao = |valor: Option<bool>| match valor {
            Some(true) => i18n::msg("report_yes"),
            Some(false) => i18n::msg("report_no"),
            None => i18n::msg("report_unknown"),
        };
        let texto_ou = |valor: Option<String>| {
            valor
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| i18n::msg("report_unknown"))
        };
        let seguro = self
            .last_info
            .lock()
            .unwrap()
            .as_ref()
            .map(|info| info.secure);
        let linhas = [
            format!("Remo {}", crate::VERSION),
            format!("system: {}", TvSystem::SamsungTizen.label()),
            format!("tested: {}", i18n::msg("report_untested")),
            format!("connected: {}", sim_nao(Some(self.is_connected()))),
            format!("secure_channel: {}", sim_nao(seguro)),
            format!(
                "token_saved: {}",
                sim_nao(Some(
                    config
                        .client_key
                        .as_deref()
                        .map(|t| !t.trim().is_empty())
                        .unwrap_or(false)
                ))
            ),
            format!(
                "cert_pinned: {}",
                sim_nao(Some(config.cert_sha256.is_some()))
            ),
            format!(
                "model: {}",
                texto_ou(
                    device
                        .as_ref()
                        .and_then(|d| d.model.clone())
                        .or_else(|| config.known_tv_model.clone())
                )
            ),
            format!(
                "os: {}",
                texto_ou(device.as_ref().and_then(|d| d.os.clone()))
            ),
            format!(
                "power_state: {}",
                texto_ou(device.as_ref().and_then(|d| d.power_state.clone()))
            ),
            format!(
                "token_auth_support: {}",
                sim_nao(device.as_ref().and_then(|d| d.token_auth))
            ),
            format!(
                "network_type: {}",
                texto_ou(device.as_ref().and_then(|d| d.network_type.clone()))
            ),
            format!(
                "rest_version: {}",
                texto_ou(device.as_ref().and_then(|d| d.rest_version.clone()))
            ),
            format!(
                "last_error: {}",
                self.last_error
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| "none".to_string())
            ),
        ];
        json!({"report": linhas.join("\n")})
    }

    fn texto(cmd: &Value, chave: &str) -> Option<String> {
        cmd[chave].as_str().map(str::to_string)
    }
}

impl TvAdapter for SamsungAdapter {
    fn system(&self) -> TvSystem {
        TvSystem::SamsungTizen
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            buttons: true,
            apps: true,
            // Este canal não lista entradas. A tela esconde a seção
            // em vez de inventar portas que a TV pode não ter.
            inputs: false,
            volume: true,
            keyboard: true,
            wake_on_lan: true,
            tested: false,
        }
    }

    fn configure(&self, config: TvConfig) {
        *self.config.lock().unwrap() = config;
    }

    fn connect(&self) -> Result<ConnectInfo> {
        SamsungAdapter::connect(self)
    }

    fn disconnect(&self) {
        SamsungAdapter::disconnect(self);
    }

    fn is_connected(&self) -> bool {
        SamsungAdapter::is_connected(self)
    }

    fn button(&self, name: &str) -> Result<()> {
        SamsungAdapter::button(self, name)
    }

    fn poll_events(&self, wait_ms: u64) -> Vec<Value> {
        self.events.drain_wait(wait_ms)
    }

    fn command(&self, op: &str, cmd: &Value) -> Result<Value> {
        let texto = |chave: &str| Self::texto(cmd, chave);
        match op {
            "ping" => {
                // Verificação curta ao voltar ao app: estado pela
                // REST local, sem reconectar por dentro. Em espera
                // devolve o estado e quem chama decide, sem laço de
                // reconexão contra uma TV desligada. Volume e mudo
                // não são lidos por este canal, então vão vazios em
                // vez de um número inventado.
                let ip = self.config.lock().unwrap().ip.clone();
                match device_info_port(&ip, self.rest_port, Duration::from_millis(1500)) {
                    Ok(device) => {
                        let estado = device.power_state.clone();
                        *self.last_device.lock().unwrap() = Some(device);
                        Ok(json!({
                            "volume": Value::Null,
                            "muted": Value::Null,
                            "powerState": estado,
                            "connected": self.is_connected(),
                        }))
                    }
                    Err(e) => {
                        if self.is_connected() {
                            Ok(json!({
                                "volume": Value::Null,
                                "muted": Value::Null,
                                "powerState": Value::Null,
                                "connected": true,
                            }))
                        } else {
                            Err(e)
                        }
                    }
                }
            }
            "get_volume" => Ok(json!({"volume": Value::Null, "muted": Value::Null})),
            "volume_up" => {
                self.send_key("KEY_VOLUP")?;
                Ok(json!({"sent": true}))
            }
            "volume_down" => {
                self.send_key("KEY_VOLDOWN")?;
                Ok(json!({"sent": true}))
            }
            "set_mute" => {
                // Sem leitura de estado de mudo neste canal, o botão
                // alterna na TV igual ao controle de verdade.
                self.send_key("KEY_MUTE")?;
                Ok(json!({"sent": true}))
            }
            "turn_off" => {
                // KEY_POWEROFF desliga. KEY_POWER alterna e religaria
                // uma TV que já estivesse em espera.
                self.send_key("KEY_POWEROFF")?;
                std::thread::sleep(Duration::from_millis(150));
                self.disconnect();
                Ok(json!({"sent": true}))
            }
            "power_state" => {
                let ip = self.config.lock().unwrap().ip.clone();
                let device = device_info_port(&ip, self.rest_port, Duration::from_secs(2))?;
                *self.last_device.lock().unwrap() = Some(device.clone());
                Ok(json!({"PowerState": device.power_state}))
            }
            "list_apps" => self.list_apps(),
            "launch_app" => {
                self.launch_app(&texto("id").ok_or_else(|| i18n::fmt("missing_field", &["id"]))?)
            }
            "list_inputs" => Ok(json!([])),
            "switch_input" => {
                let id = texto("id").ok_or_else(|| i18n::fmt("missing_field", &["id"]))?;
                let codigo = input_key(&id).ok_or_else(|| i18n::fmt("unknown_button", &[&id]))?;
                self.send_key(codigo)?;
                Ok(json!({"sent": true}))
            }
            "ime_subscribe" => {
                // Este canal não avisa campo de texto focado. A aba
                // Teclado continua manual, sem ponto de aviso falso.
                Ok(json!({"id": "samsung-sem-evento-de-campo"}))
            }
            "ime_insert" => self
                .insert_text(&texto("text").ok_or_else(|| i18n::fmt("missing_field", &["text"]))?),
            "ime_delete" => {
                // Sem tecla de apagar caractere conhecida neste
                // canal nas referências abertas. KEY_CLEAR é o
                // código de limpar o campo, enviado uma vez.
                let _ = cmd["count"].as_i64();
                self.send_key("KEY_CLEAR")?;
                Ok(json!({"sent": true}))
            }
            "ime_enter" => {
                self.send_key("KEY_ENTER")?;
                Ok(json!({"sent": true}))
            }
            "learn_network" => {
                let config = self.config.lock().unwrap().clone();
                let device =
                    device_info_port(&config.ip, self.rest_port, Duration::from_millis(1200)).ok();
                let (mac_wifi, mac_wired, _) = macs_da_tv(&device, &config);
                Ok(json!({"macWifi": mac_wifi, "macWired": mac_wired}))
            }
            "foreground_app" => Ok(json!({})),
            "connection_report" => Ok(self.connection_report()),
            _ => Err(i18n::fmt("unknown_operation_samsung", &[op])),
        }
    }
}

/// MACs para Wake-on-LAN a partir da REST local. A TV devolve um MAC
/// só, no campo wifiMac, mesmo ligada por cabo em alguns modelos,
/// então ele entra no lado da interface que a TV declarou usar. O
/// Wake-on-LAN manda para os dois lados guardados de qualquer jeito.
fn macs_da_tv(
    device: &Option<DeviceInfo>,
    config: &TvConfig,
) -> (Option<String>, Option<String>, Option<String>) {
    let mac = device.as_ref().and_then(|d| d.wifi_mac.clone());
    let por_cabo = device
        .as_ref()
        .and_then(|d| d.network_type.as_deref())
        .map(|t| t.eq_ignore_ascii_case("wired"))
        .unwrap_or(false);
    let mac_wifi = if por_cabo {
        config.known_mac_wifi.clone()
    } else {
        mac.clone().or_else(|| config.known_mac_wifi.clone())
    };
    let mac_wired = if por_cabo {
        mac.or_else(|| config.known_mac_wired.clone())
    } else {
        config.known_mac_wired.clone()
    };
    let warning = if mac_wifi.is_none() && mac_wired.is_none() {
        Some(i18n::fmt("mac_read_warning", &["REST 8001"]))
    } else {
        None
    };
    (mac_wifi, mac_wired, warning)
}

/// Botão da lista comum para o código KEY_ da Samsung.
pub fn key_for(nome: &str) -> Option<&'static str> {
    Some(match nome {
        "UP" => "KEY_UP",
        "DOWN" => "KEY_DOWN",
        "LEFT" => "KEY_LEFT",
        "RIGHT" => "KEY_RIGHT",
        "ENTER" => "KEY_ENTER",
        "BACK" => "KEY_RETURN",
        "HOME" => "KEY_HOME",
        "MENU" => "KEY_MENU",
        "VOLUMEUP" => "KEY_VOLUP",
        "VOLUMEDOWN" => "KEY_VOLDOWN",
        "MUTE" => "KEY_MUTE",
        "CHANNELUP" => "KEY_CHUP",
        "CHANNELDOWN" => "KEY_CHDOWN",
        "PLAY" => "KEY_PLAY",
        "PAUSE" => "KEY_PAUSE",
        "STOP" => "KEY_STOP",
        "REWIND" => "KEY_REWIND",
        "FASTFORWARD" => "KEY_FF",
        "RED" => "KEY_RED",
        "GREEN" => "KEY_GREEN",
        "YELLOW" => "KEY_YELLOW",
        "BLUE" => "KEY_BLUE",
        "0" => "KEY_0",
        "1" => "KEY_1",
        "2" => "KEY_2",
        "3" => "KEY_3",
        "4" => "KEY_4",
        "5" => "KEY_5",
        "6" => "KEY_6",
        "7" => "KEY_7",
        "8" => "KEY_8",
        "9" => "KEY_9",
        _ => return None,
    })
}

fn input_key(id: &str) -> Option<&'static str> {
    Some(match id {
        // A lista de códigos conferida só tem KEY_HDMI, sem
        // número da porta. As outras entradas não são chutadas.
        "HDMI_1" | "HDMI1" | "HDMI" => "KEY_HDMI",
        "TV" => "KEY_TV",
        "SOURCE" => "KEY_SOURCE",
        _ => return None,
    })
}

pub fn key_message(codigo: &str) -> Value {
    json!({
        "method": "ms.remote.control",
        "params": {
            "Cmd": "Click",
            "DataOfCmd": codigo,
            "Option": "false",
            "TypeOfRemote": "SendRemoteKey"
        }
    })
}

pub fn text_message(pedaco: &str) -> Value {
    let codificado = base64_encode(pedaco.as_bytes());
    json!({
        "method": "ms.remote.control",
        "params": {
            "Cmd": codificado,
            "DataOfCmd": codificado,
            "Option": "false",
            "TypeOfRemote": "SendInputString"
        }
    })
}

pub fn text_end_message() -> Value {
    let codificado = base64_encode(b"End");
    json!({
        "method": "ms.remote.control",
        "params": {
            "Cmd": codificado,
            "DataOfCmd": codificado,
            "Option": "false",
            "TypeOfRemote": "SendInputEnd"
        }
    })
}

pub fn launch_message(app_id: &str, tipo: i64) -> Value {
    // Tipo 2 é app web e aceita link direto. Os demais abrem pelo
    // caminho nativo, igual ao que a lista da TV declara.
    let action = if tipo == 2 {
        "DEEP_LINK"
    } else {
        "NATIVE_LAUNCH"
    };
    json!({
        "method": "ms.channel.emit",
        "params": {
            "event": "ed.apps.launch",
            "to": "host",
            "data": {
                "appId": app_id,
                "action_type": action,
                "metaTag": ""
            }
        }
    })
}

/// Token do evento de canal aberto, texto ou número conforme o ano.
pub fn token_da_mensagem(msg: &Value) -> Option<String> {
    match &msg["data"]["token"] {
        Value::String(t) if !t.trim().is_empty() => Some(t.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Lista de apps do evento ed.installedApp.get. O tipo do app vai
/// junto do id, separado por barra vertical, porque a abertura
/// direta precisa dele e a interface trata o id como opaco.
pub fn parse_installed_apps(msg: &Value) -> Vec<AppItem> {
    let lista = msg["data"]["data"]
        .as_array()
        .or_else(|| msg["data"].as_array());
    let Some(lista) = lista else {
        return Vec::new();
    };
    lista
        .iter()
        .filter_map(|app| {
            let app_id = app["appId"]
                .as_str()
                .or_else(|| app["id"].as_str())?
                .trim()
                .to_string();
            if app_id.is_empty() {
                return None;
            }
            let title = app["name"]
                .as_str()
                .or_else(|| app["title"].as_str())
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .unwrap_or(&app_id)
                .to_string();
            let tipo = app["app_type"]
                .as_i64()
                .or_else(|| app["appType"].as_i64())
                .or_else(|| app["app_type"].as_str().and_then(|t| t.parse().ok()));
            let id = match tipo {
                Some(tipo) => format!("{app_id}|{tipo}"),
                None => app_id,
            };
            Some(AppItem {
                id,
                title,
                icon: None,
            })
        })
        .collect()
}

fn split_app_id(id: &str) -> (&str, i64) {
    match id.rsplit_once('|') {
        Some((app_id, tipo)) => (app_id, tipo.parse().unwrap_or(2)),
        None => (id, 2),
    }
}

/// Leitura da resposta da API REST local, GET /api/v2/. Os campos
/// moram dentro de device, com nome e versão também na raiz.
pub fn parse_device_info(resposta: &Value) -> DeviceInfo {
    let device = resposta.get("device").unwrap_or(resposta);
    let texto = |valor: &Value| {
        valor
            .as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
    };
    DeviceInfo {
        name: texto(&device["name"]).or_else(|| texto(&resposta["name"])),
        model: texto(&device["modelName"]),
        wifi_mac: texto(&device["wifiMac"]),
        power_state: texto(&device["PowerState"]),
        token_auth: match &device["TokenAuthSupport"] {
            Value::Bool(b) => Some(*b),
            Value::String(t) => match t.to_ascii_lowercase().as_str() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
            _ => None,
        },
        network_type: texto(&device["networkType"]),
        os: match &device["OS"] {
            Value::String(t) => texto(&Value::String(t.clone())),
            Value::Array(lista) => lista.first().and_then(texto),
            _ => None,
        },
        rest_version: texto(&resposta["version"]),
    }
}

pub fn device_info(ip: &str, prazo: Duration) -> Result<DeviceInfo> {
    device_info_port(ip, 8001, prazo)
}

fn device_info_port(ip: &str, porta: u16, prazo: Duration) -> Result<DeviceInfo> {
    let (status, corpo) = http_request(ip, porta, "GET", "/api/v2/", prazo)?;
    if status != 200 {
        return Err(i18n::fmt(
            "tv_no_answer_at",
            &[ip, &porta.to_string(), &format!("HTTP {status}")],
        ));
    }
    let resposta: Value = serde_json::from_str(&corpo)
        .map_err(|e| i18n::fmt("tv_no_answer_at", &[ip, &porta.to_string(), &e.to_string()]))?;
    Ok(parse_device_info(&resposta))
}

/// HTTP simples na rede local, sem biblioteca nova: pedido curto,
/// conexão fechada no fim e corpo lido com prazo. A API REST da TV
/// é só isso, GET de estado e POST de abertura de app.
fn http_request(
    ip: &str,
    porta: u16,
    metodo: &str,
    caminho: &str,
    prazo: Duration,
) -> Result<(u16, String)> {
    let endereco: std::net::SocketAddr = format!("{ip}:{porta}")
        .parse()
        .map_err(|_| i18n::fmt("invalid_address", &[ip, &porta.to_string()]))?;
    let mut tcp = TcpStream::connect_timeout(&endereco, prazo)
        .map_err(|e| i18n::fmt("tv_no_answer_at", &[ip, &porta.to_string(), &e.to_string()]))?;
    let _ = tcp.set_read_timeout(Some(prazo));
    let _ = tcp.set_write_timeout(Some(prazo));
    let pedido = format!(
        "{metodo} {caminho} HTTP/1.1\r\nHost: {ip}:{porta}\r\nConnection: close\r\nContent-Length: 0\r\n\r\n"
    );
    tcp.write_all(pedido.as_bytes())
        .map_err(|e| i18n::fmt("send_failed", &[&e.to_string()]))?;
    let mut bruto = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        match tcp.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                bruto.extend_from_slice(&buf[..n]);
                if bruto.len() > 1024 * 1024 {
                    break;
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                if bruto.is_empty() {
                    return Err(i18n::fmt(
                        "tv_no_answer_at",
                        &[ip, &porta.to_string(), &e.to_string()],
                    ));
                }
                break;
            }
            Err(e) => {
                if bruto.is_empty() {
                    return Err(i18n::fmt(
                        "tv_no_answer_at",
                        &[ip, &porta.to_string(), &e.to_string()],
                    ));
                }
                break;
            }
        }
    }
    let texto = String::from_utf8_lossy(&bruto).into_owned();
    let (cabecalho, corpo) = texto
        .split_once("\r\n\r\n")
        .ok_or_else(|| i18n::fmt("tv_no_answer_at", &[ip, &porta.to_string(), "HTTP"]))?;
    let status = cabecalho
        .lines()
        .next()
        .and_then(|linha| linha.split_whitespace().nth(1))
        .and_then(|codigo| codigo.parse::<u16>().ok())
        .unwrap_or(0);
    let corpo = if cabecalho
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        dechunk(corpo)
    } else {
        corpo.to_string()
    };
    Ok((status, corpo))
}

fn dechunk(corpo: &str) -> String {
    let mut saida = String::new();
    let mut resto = corpo;
    while let Some((linha, depois)) = resto.split_once("\r\n") {
        let Ok(tamanho) = usize::from_str_radix(linha.trim(), 16) else {
            break;
        };
        if tamanho == 0 {
            break;
        }
        let pedaco: String = depois.chars().take(tamanho).collect();
        saida.push_str(&pedaco);
        let consumido = pedaco.len();
        resto = depois.get(consumido..).unwrap_or("");
        resto = resto.strip_prefix("\r\n").unwrap_or(resto);
    }
    if saida.is_empty() {
        corpo.to_string()
    } else {
        saida
    }
}

pub fn base64_encode(dados: &[u8]) -> String {
    const TABELA: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut saida = String::with_capacity(dados.len().div_ceil(3) * 4);
    for pedaco in dados.chunks(3) {
        let b = [
            pedaco[0] as u32,
            *pedaco.get(1).unwrap_or(&0) as u32,
            *pedaco.get(2).unwrap_or(&0) as u32,
        ];
        let n = (b[0] << 16) | (b[1] << 8) | b[2];
        saida.push(TABELA[(n >> 18) as usize & 63] as char);
        saida.push(TABELA[(n >> 12) as usize & 63] as char);
        saida.push(if pedaco.len() > 1 {
            TABELA[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        saida.push(if pedaco.len() > 2 {
            TABELA[n as usize & 63] as char
        } else {
            '='
        });
    }
    saida
}

fn percent_encode(texto: &str) -> String {
    let mut saida = String::new();
    for byte in texto.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            saida.push(byte as char);
        } else {
            saida.push_str(&format!("%{byte:02X}"));
        }
    }
    saida
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn samsung_declara_sem_teste() {
        let adapter = SamsungAdapter::new();
        assert_eq!(adapter.system(), TvSystem::SamsungTizen);
        let caps = adapter.capabilities();
        assert!(caps.buttons && caps.apps && caps.volume);
        assert!(caps.keyboard && caps.wake_on_lan);
        assert!(!caps.inputs);
        assert!(!caps.tested);
        assert!(adapter.command("nada", &json!({})).is_err());
        assert!(adapter.button("QUALQUER").is_err());
        assert!(adapter.button("KEY_qualquer").is_err());
    }

    #[test]
    fn botoes_da_lista_comum() {
        assert_eq!(key_for("ENTER"), Some("KEY_ENTER"));
        assert_eq!(key_for("BACK"), Some("KEY_RETURN"));
        assert_eq!(key_for("VOLUMEUP"), Some("KEY_VOLUP"));
        assert_eq!(key_for("CHANNELDOWN"), Some("KEY_CHDOWN"));
        assert_eq!(key_for("FASTFORWARD"), Some("KEY_FF"));
        assert_eq!(key_for("5"), Some("KEY_5"));
        assert_eq!(key_for("home"), None);
        let msg = key_message("KEY_HOME");
        assert_eq!(msg["method"], "ms.remote.control");
        assert_eq!(msg["params"]["Cmd"], "Click");
        assert_eq!(msg["params"]["DataOfCmd"], "KEY_HOME");
        assert_eq!(msg["params"]["TypeOfRemote"], "SendRemoteKey");
    }

    #[test]
    fn base64_e_texto_caractere_a_caractere() {
        assert_eq!(base64_encode(b"Remo"), "UmVtbw==");
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"a"), "YQ==");
        assert_eq!(base64_encode("ç".as_bytes()), "w6c=");
        let msg = text_message("a");
        assert_eq!(msg["params"]["TypeOfRemote"], "SendInputString");
        assert_eq!(msg["params"]["Cmd"], "YQ==");
        assert_eq!(text_end_message()["params"]["TypeOfRemote"], "SendInputEnd");
    }

    #[test]
    fn token_do_canal_texto_e_numero() {
        let texto = json!({"event": "ms.channel.connect", "data": {"token": "12345678"}});
        assert_eq!(token_da_mensagem(&texto).as_deref(), Some("12345678"));
        let numero = json!({"event": "ms.channel.connect", "data": {"token": 87654321}});
        assert_eq!(token_da_mensagem(&numero).as_deref(), Some("87654321"));
        assert_eq!(token_da_mensagem(&json!({"data": {}})), None);
    }

    #[test]
    fn info_da_rest_local() {
        // Formato da resposta real de GET /api/v2/ conferido nas
        // referências abertas, com valores de exemplo.
        let resposta = json!({
            "id": "uuid-exemplo",
            "name": "[TV] Sala",
            "version": "2.0.25",
            "device": {
                "name": "[TV] Sala",
                "modelName": "QN65Q70CAGXZD",
                "model": "23_PTML_QTV_T09",
                "PowerState": "on",
                "networkType": "wired",
                "wifiMac": "aa:bb:cc:dd:ee:ff",
                "TokenAuthSupport": "true",
                "OS": "Tizen"
            }
        });
        let info = parse_device_info(&resposta);
        assert_eq!(info.name.as_deref(), Some("[TV] Sala"));
        assert_eq!(info.model.as_deref(), Some("QN65Q70CAGXZD"));
        assert_eq!(info.power_state.as_deref(), Some("on"));
        assert_eq!(info.token_auth, Some(true));
        assert_eq!(info.network_type.as_deref(), Some("wired"));
        assert_eq!(info.rest_version.as_deref(), Some("2.0.25"));
        let espera = json!({"device": {"PowerState": "standby", "TokenAuthSupport": false}});
        let info = parse_device_info(&espera);
        assert_eq!(info.power_state.as_deref(), Some("standby"));
        assert_eq!(info.token_auth, Some(false));
        assert_eq!(info.name, None);
    }

    #[test]
    fn apps_instalados_e_abertura() {
        let msg = json!({
            "event": "ed.installedApp.get",
            "data": {"data": [
                {"appId": "111299001912", "name": "YouTube", "app_type": 2},
                {"appId": "3201907018807", "name": "Netflix", "app_type": 4},
                {"name": "sem id"}
            ]}
        });
        let apps = parse_installed_apps(&msg);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].id, "111299001912|2");
        assert_eq!(apps[0].title, "YouTube");
        assert_eq!(apps[0].icon, None);
        assert!(parse_installed_apps(&json!({"data": {}})).is_empty());
        let (app_id, tipo) = split_app_id(&apps[1].id);
        assert_eq!(app_id, "3201907018807");
        assert_eq!(tipo, 4);
        let abertura = launch_message(app_id, tipo);
        assert_eq!(abertura["params"]["event"], "ed.apps.launch");
        assert_eq!(abertura["params"]["data"]["action_type"], "NATIVE_LAUNCH");
        let web = launch_message("111299001912", 2);
        assert_eq!(web["params"]["data"]["action_type"], "DEEP_LINK");
    }

    #[test]
    fn relatorio_sem_dado_pessoal() {
        let adapter = SamsungAdapter::new();
        adapter.configure(TvConfig {
            system: TvSystem::SamsungTizen,
            ip: "192.168.0.50".to_string(),
            client_key: Some("token-secreto".to_string()),
            cert_sha256: Some("abc".to_string()),
            known_tv_model: Some("QN65Q70CAGXZD".to_string()),
            known_mac_wifi: Some("aa:bb:cc:dd:ee:ff".to_string()),
            ..TvConfig::default()
        });
        *adapter.last_device.lock().unwrap() = Some(DeviceInfo {
            name: Some("[TV] Sala".to_string()),
            model: Some("QN65Q70CAGXZD".to_string()),
            wifi_mac: Some("aa:bb:cc:dd:ee:ff".to_string()),
            power_state: Some("on".to_string()),
            token_auth: Some(true),
            network_type: Some("wired".to_string()),
            os: Some("Tizen".to_string()),
            rest_version: Some("2.0.25".to_string()),
        });
        let relatorio = adapter.connection_report()["report"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(relatorio.contains("Samsung Tizen"));
        assert!(relatorio.contains("QN65Q70CAGXZD"));
        assert!(!relatorio.contains("192.168.0.50"));
        assert!(!relatorio.contains("token-secreto"));
        assert!(!relatorio.contains("aa:bb:cc"));
        assert!(!relatorio.contains("[TV] Sala"));
        assert!(!relatorio.contains('\u{2014}'));
    }

    #[test]
    fn mac_entra_no_lado_da_interface_declarada() {
        let device = Some(DeviceInfo {
            wifi_mac: Some("aa:bb:cc:dd:ee:ff".to_string()),
            network_type: Some("wired".to_string()),
            ..DeviceInfo::default()
        });
        let config = TvConfig::default();
        let (wifi, cabo, aviso) = macs_da_tv(&device, &config);
        assert_eq!(wifi, None);
        assert_eq!(cabo.as_deref(), Some("aa:bb:cc:dd:ee:ff"));
        assert_eq!(aviso, None);
        let (wifi, cabo, aviso) = macs_da_tv(&None, &config);
        assert_eq!(wifi, None);
        assert_eq!(cabo, None);
        assert!(aviso.is_some());
    }
    #[test]
    fn tv_simulada_pareia_e_responde() {
        // TV simulada local: REST devolvendo estado e modelo sem
        // suporte a token, canal puro aceitando o pareamento e
        // respondendo a lista de apps. Prova o caminho inteiro sem
        // TV real, que continua sendo o teste que falta.
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let rest = TcpListener::bind("127.0.0.1:0").unwrap();
        let rest_port = rest.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in rest.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let corpo = r#"{"name":"[TV] Sala","version":"2.0.25","device":{"name":"[TV] Sala","modelName":"MODELO-EXEMPLO","PowerState":"on","networkType":"wifi","wifiMac":"aa:bb:cc:dd:ee:ff","TokenAuthSupport":false,"OS":"Tizen"}}"#;
                let resposta = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    corpo.len(),
                    corpo
                );
                let _ = stream.write_all(resposta.as_bytes());
            }
        });

        let canal = TcpListener::bind("127.0.0.1:0").unwrap();
        let plain_port = canal.local_addr().unwrap().port();
        let recebidas = Arc::new(Mutex::new(Vec::<String>::new()));
        let registro = recebidas.clone();
        std::thread::spawn(move || {
            // A primeira conexão é a tentativa segura, que esta TV
            // simulada sem TLS recusa. A segunda é o canal puro.
            let mut ws = loop {
                let (stream, _) = canal.accept().unwrap();
                if let Ok(ws) = tungstenite::accept(stream) {
                    break ws;
                }
            };
            ws.send(Message::Text(
                r#"{"event":"ms.channel.connect","data":{"token":"12345678"}}"#.into(),
            ))
            .unwrap();
            while let Ok(msg) = ws.read() {
                let Message::Text(texto) = msg else { continue };
                let texto = texto.to_string();
                registro.lock().unwrap().push(texto.clone());
                if texto.contains("ed.installedApp.get") {
                    ws.send(Message::Text(
                        r#"{"event":"ed.installedApp.get","data":{"data":[{"appId":"111299001912","name":"YouTube","app_type":2}]}}"#
                            .into(),
                    ))
                    .unwrap();
                }
            }
        });

        let mut adapter = SamsungAdapter::new();
        adapter.ws_port = plain_port;
        adapter.plain_port = plain_port;
        adapter.rest_port = rest_port;
        adapter.configure(TvConfig {
            system: TvSystem::SamsungTizen,
            ip: "127.0.0.1".to_string(),
            ..TvConfig::default()
        });
        // A porta segura simulada não fala TLS, então o conectar cai
        // para o canal puro porque a REST declarou sem token.
        let info = adapter.connect().unwrap();
        assert_eq!(info.system, "samsung-tizen");
        assert_eq!(info.client_key.as_deref(), Some("12345678"));
        assert_eq!(info.tv_name.as_deref(), Some("[TV] Sala"));
        assert_eq!(info.tv_model.as_deref(), Some("MODELO-EXEMPLO"));
        assert_eq!(info.mac_wifi.as_deref(), Some("aa:bb:cc:dd:ee:ff"));
        assert!(!info.secure);

        adapter.button("HOME").unwrap();
        let apps = adapter.command("list_apps", &json!({})).unwrap();
        assert_eq!(apps[0]["title"], "YouTube");
        adapter
            .command("launch_app", &json!({"id": apps[0]["id"]}))
            .unwrap();
        adapter
            .command("ime_insert", &json!({"text": "ab"}))
            .unwrap();
        let ping = adapter.command("ping", &json!({})).unwrap();
        assert_eq!(ping["powerState"], "on");
        assert_eq!(ping["muted"], Value::Null);

        std::thread::sleep(Duration::from_millis(200));
        let recebidas = recebidas.lock().unwrap().join("\n");
        assert!(recebidas.contains("KEY_HOME"), "{recebidas}");
        assert!(recebidas.contains("ed.apps.launch"), "{recebidas}");
        assert_eq!(recebidas.matches("SendInputString").count(), 2);
        assert!(recebidas.contains("SendInputEnd"), "{recebidas}");
        adapter.disconnect();
    }
}
