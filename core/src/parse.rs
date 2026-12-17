//! Leitura das respostas SSAP que a interface usa: apps, entradas,
//! volume, rede e o quadro de texto dos botões.

use serde::Serialize;
use serde_json::{json, Value};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct AppItem {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct InputItem {
    pub id: String,
    pub label: String,
}

pub fn parse_apps(payload: &Value) -> Vec<AppItem> {
    payload
        .get("launchPoints")
        .and_then(Value::as_array)
        .map(|pontos| {
            pontos
                .iter()
                .filter_map(|p| {
                    let id = p.get("id")?.as_str()?.to_string();
                    let title = p
                        .get("title")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    let icon = p
                        .get("icon")
                        .and_then(Value::as_str)
                        .filter(|i| !i.is_empty())
                        .map(str::to_string);
                    Some(AppItem { id, title, icon })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub fn parse_inputs(payload: &Value) -> Vec<InputItem> {
    payload
        .get("devices")
        .and_then(Value::as_array)
        .map(|aparelhos| {
            aparelhos
                .iter()
                .filter_map(|d| {
                    let id = d.get("id")?.as_str()?.to_string();
                    let label = d
                        .get("label")
                        .and_then(Value::as_str)
                        .unwrap_or(&id)
                        .to_string();
                    Some(InputItem { id, label })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Volume da TV. Com alto-falante externo por ARC o nível vem no
/// campo volume com cenário próprio, como a prova na TV real mostrou.
pub fn parse_volume(payload: &Value) -> Value {
    let status = payload.get("volumeStatus").unwrap_or(payload);
    let volume = status.get("volume").and_then(Value::as_i64);
    let muted = status
        .get("muteStatus")
        .and_then(Value::as_bool)
        .or_else(|| payload.get("muted").and_then(Value::as_bool))
        .unwrap_or(false);
    json!({
        "volume": volume,
        "muted": muted,
        "scenario": payload.get("scenario").and_then(Value::as_str),
    })
}

fn texto_limpo(payload: &Value, chaves: &[&str]) -> Option<String> {
    chaves.iter().find_map(|chave| {
        payload
            .get(chave)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(str::to_string)
    })
}

/// Nome real que a TV devolve de si mesma, nunca o modelo. Na LG
/// webOS 4.4 a resposta de system/getSystemInfo conferida na TV
/// real não traz nome amigável, só o modelo; o nome configurado
/// vem da descoberta SSDP. friendlyName e deviceName entram para
/// firmwares que devolvem nome por aqui.
pub fn parse_tv_name(payload: &Value) -> Option<String> {
    texto_limpo(payload, &["friendlyName", "deviceName"])
}

/// Modelo da TV, separado do nome real. Modelo é só reserva de
/// exibição quando não há nome nenhum, nunca nome disfarçado.
pub fn parse_tv_model(payload: &Value) -> Option<String> {
    texto_limpo(payload, &["modelName"])
}

/// MACs da TV para o Wake-on-LAN, aprendidos com ela ligada.
pub fn parse_macs(payload: &Value) -> Value {
    let mac = |chave: &str| {
        payload
            .get(chave)
            .and_then(|info| info.get("macAddress"))
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
            .map(str::to_string)
    };
    json!({
        "macWifi": mac("wifiInfo"),
        "macWired": mac("wiredInfo"),
    })
}

/// Quadro de texto do soquete de botões. O soquete precisa continuar
/// aberto depois do envio: fechar logo em seguida perde o botão, como
/// a prova na TV real mostrou.
pub fn button_frame(nome: &str) -> String {
    format!("type:button\nname:{nome}\n\n")
}

pub fn move_frame(dx: i64, dy: i64) -> String {
    format!("type:move\ndx:{dx}\ndy:{dy}\ndown:0\n\n")
}

pub fn scroll_frame(dx: i64, dy: i64) -> String {
    format!("type:scroll\ndx:{dx}\ndy:{dy}\n\n")
}

pub const CLICK_FRAME: &str = "type:click\n\n";

/// Nomes de botão aceitos. A lista cobre a primeira versão e os
/// botões comuns do controle; qualquer outro nome é recusado aqui em
/// vez de ir para a TV sem sentido.
pub fn button_valido(nome: &str) -> bool {
    matches!(
        nome,
        "UP" | "DOWN"
            | "LEFT"
            | "RIGHT"
            | "ENTER"
            | "BACK"
            | "EXIT"
            | "HOME"
            | "MENU"
            | "VOLUMEUP"
            | "VOLUMEDOWN"
            | "MUTE"
            | "CHANNELUP"
            | "CHANNELDOWN"
            | "PLAY"
            | "PAUSE"
            | "STOP"
            | "REWIND"
            | "FASTFORWARD"
            | "RED"
            | "GREEN"
            | "YELLOW"
            | "BLUE"
            | "0"
            | "1"
            | "2"
            | "3"
            | "4"
            | "5"
            | "6"
            | "7"
            | "8"
            | "9"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_da_resposta_real() {
        let payload = json!({"returnValue": true, "launchPoints": [
            {"id": "netflix", "title": "Netflix", "icon": "http://tv/icon.png"},
            {"id": "youtube", "title": "YouTube"},
            {"title": "sem id"}
        ]});
        let apps = parse_apps(&payload);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].title, "Netflix");
        assert_eq!(apps[1].icon, None);
        assert!(parse_apps(&json!({})).is_empty());
    }

    #[test]
    fn apps_e_entradas_no_formato_da_prova() {
        // Formato conferido na TV real em 2026-12-17: payload de
        // apps com subscribed e muitos campos extras por item, e
        // entradas com subList. O parse só usa id, title, label e
        // icon, e ignora o resto.
        let apps_payload = json!({
            "returnValue": true,
            "subscribed": true,
            "launchPoints": [
                {"id": "com.webos.app.livetv", "title": "Live TV",
                 "icon": "http://tv/icon.png", "launchPointId": "x",
                 "systemApp": true, "removable": false, "params": {}},
                {"id": "netflix", "title": "Netflix", "icon": "",
                 "largeIcon": "http://tv/grande.png"}
            ]
        });
        let apps = parse_apps(&apps_payload);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].id, "com.webos.app.livetv");
        assert_eq!(apps[1].icon, None);
        let entradas_payload = json!({
            "returnValue": true,
            "devices": [
                {"id": "AV_1", "label": "AV", "connected": false,
                 "subCount": 0, "subList": []},
                {"id": "HDMI_1", "label": "PC", "connected": true,
                 "appId": "com.webos.app.hdmi1", "port": 1}
            ]
        });
        let entradas = parse_inputs(&entradas_payload);
        assert_eq!(entradas.len(), 2);
        assert_eq!(entradas[1].label, "PC");
    }

    #[test]
    fn entradas_hdmi() {
        let payload = json!({"devices": [
            {"id": "HDMI_1", "label": "PC"},
            {"id": "HDMI_2", "label": "HDMI 2"}
        ]});
        let entradas = parse_inputs(&payload);
        assert_eq!(entradas[0].id, "HDMI_1");
        assert_eq!(entradas[1].label, "HDMI 2");
    }

    #[test]
    fn volume_externo_arc() {
        let payload = json!({
            "returnValue": true,
            "scenario": "mastervolume_ext_speaker_arc",
            "volume": 2,
            "muted": false
        });
        let volume = parse_volume(&payload);
        assert_eq!(volume["volume"], 2);
        assert_eq!(volume["muted"], false);
        assert_eq!(volume["scenario"], "mastervolume_ext_speaker_arc");
    }

    #[test]
    fn nome_da_tv_com_prioridade() {
        let completo = json!({
            "friendlyName": "Aparelho da varanda",
            "deviceName": "webOS TV",
            "modelName": "65UK6540PSB"
        });
        assert_eq!(
            parse_tv_name(&completo).as_deref(),
            Some("Aparelho da varanda")
        );
        assert_eq!(parse_tv_model(&completo).as_deref(), Some("65UK6540PSB"));
        // Formato real da webOS 4.4: sem nome amigável, só modelo.
        let real = json!({
            "returnValue": true,
            "features": {"3d": false, "dvr": true},
            "receiverType": "atsc",
            "modelName": "65UK6540PSB",
            "programMode": "false"
        });
        // Só modelo não vira nome: nome fica vazio e o modelo vai
        // no campo próprio, como reserva de exibição.
        assert_eq!(parse_tv_name(&real), None);
        assert_eq!(parse_tv_model(&real).as_deref(), Some("65UK6540PSB"));
        assert_eq!(parse_tv_name(&json!({"friendlyName": "  "})), None);
        assert_eq!(parse_tv_name(&json!({})), None);
    }

    #[test]
    fn macs_wifi_e_cabo() {
        let payload = json!({
            "wifiInfo": {"macAddress": "aa:bb:cc:dd:ee:ff"},
            "wiredInfo": {"macAddress": "11:22:33:44:55:66"}
        });
        let macs = parse_macs(&payload);
        assert_eq!(macs["macWifi"], "aa:bb:cc:dd:ee:ff");
        assert_eq!(macs["macWired"], "11:22:33:44:55:66");
        assert_eq!(parse_macs(&json!({}))["macWifi"], Value::Null);
    }

    #[test]
    fn quadros_de_botao() {
        assert_eq!(button_frame("VOLUMEUP"), "type:button\nname:VOLUMEUP\n\n");
        assert_eq!(move_frame(3, -2), "type:move\ndx:3\ndy:-2\ndown:0\n\n");
        assert!(button_valido("HOME"));
        assert!(button_valido("ENTER"));
        assert!(!button_valido("home"));
        assert!(!button_valido("QUALQUER"));
    }
}
