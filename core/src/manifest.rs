//! Manifesto de registro SSAP.
//!
//! É o manifesto publicado pela LG para apps de controle remoto, o
//! mesmo usado por projetos abertos como connectsdk, bscpylgtv e
//! LG Slim. O bloco assinado e a assinatura vão byte a byte iguais,
//! senão a TV recusa o registro e não libera permissões como
//! CONTROL_INPUT_TEXT e CONTROL_MOUSE_AND_KEYBOARD. Ele não
//! identifica ninguém nem o aparelho de quem usa.

use serde_json::{json, Value};

const ASSINATURA: &str = concat!(
    "eyJhbGdvcml0aG0iOiJSU0EtU0hBMjU2Iiwia2V5SWQiOiJ0ZXN0LXNpZ25pbm",
    "ctY2VydCIsInNpZ25hdHVyZVZlcnNpb24iOjF9.hrVRgjCwXVvE2OOSpDZ58hR",
    "+59aFNwYDyjQgKk3auukd7pcegmE2CzPCa0bJ0ZsRAcKkCTJrWo5iDzNhMBWRy",
    "aMOv5zWSrthlf7G128qvIlpMT0YNY+n/FaOHE73uLrS/g7swl3/qH/BGFG2Hu4",
    "RlL48eb3lLKqTt2xKHdCs6Cd4RMfJPYnzgvI4BNrFUKsjkcu+WD4OO2A27Pq1n",
    "50cMchmcaXadJhGrOqH5YmHdOCj5NSHzJYrsW0HPlpuAx/ECMeIZYDh6RMqaFM",
    "2DXzdKX9NmmyqzJ3o/0lkk/N97gfVRLW5hA29yeAwaCViZNCP8iC9aO0q9fQoj",
    "oa7NQnAtw=="
);

const PERMISSOES: &[&str] = &[
    "LAUNCH",
    "LAUNCH_WEBAPP",
    "APP_TO_APP",
    "CLOSE",
    "TEST_OPEN",
    "TEST_PROTECTED",
    "CONTROL_AUDIO",
    "CONTROL_DISPLAY",
    "CONTROL_INPUT_JOYSTICK",
    "CONTROL_INPUT_MEDIA_RECORDING",
    "CONTROL_INPUT_MEDIA_PLAYBACK",
    "CONTROL_INPUT_TV",
    "CONTROL_POWER",
    "CONTROL_TV_SCREEN",
    "READ_APP_STATUS",
    "READ_CURRENT_CHANNEL",
    "READ_INPUT_DEVICE_LIST",
    "READ_NETWORK_STATE",
    "READ_RUNNING_APPS",
    "READ_TV_CHANNEL_LIST",
    "WRITE_NOTIFICATION_TOAST",
    "READ_POWER_STATE",
    "READ_COUNTRY_INFO",
    "CONTROL_INPUT_TEXT",
    "CONTROL_MOUSE_AND_KEYBOARD",
    "READ_INSTALLED_APPS",
    "READ_SETTINGS",
    "READ_STORAGE_DEVICE_LIST",
];

/// Precisa casar com a assinatura, por isso vai literal.
const PERMISSOES_ASSINADAS: &[&str] = &[
    "TEST_SECURE",
    "CONTROL_INPUT_TEXT",
    "CONTROL_MOUSE_AND_KEYBOARD",
    "READ_INSTALLED_APPS",
    "READ_LGE_SDX",
    "READ_NOTIFICATIONS",
    "SEARCH",
    "WRITE_SETTINGS",
    "WRITE_NOTIFICATION_ALERT",
    "CONTROL_POWER",
    "READ_CURRENT_CHANNEL",
    "READ_RUNNING_APPS",
    "READ_UPDATE_INFO",
    "UPDATE_FROM_REMOTE_APP",
    "READ_LGE_TV_INPUT_EVENTS",
    "READ_TV_CURRENT_TIME",
];

/// Mensagem de registro. Com `client_key`, a TV reconhece o pareamento
/// anterior e não mostra o aviso de novo. Sem chave, mostra o aviso na
/// tela e a resposta vem em duas etapas: response com pairingType
/// PROMPT e depois registered com a client-key.
pub fn mensagem_registro(client_key: Option<&str>) -> Value {
    let mut payload = json!({
        "forcePairing": false,
        "pairingType": "PROMPT",
        "manifest": {
            "appVersion": "1.1",
            "manifestVersion": 1,
            "deviceName": "TVRemoteFree",
            "permissions": PERMISSOES,
            "signatures": [
                {"signature": ASSINATURA, "signatureVersion": 1}
            ],
            "signed": {
                "appId": "com.lge.test",
                "created": "20140509",
                "localizedAppNames": {
                    "": "LG Remote App",
                    "ko-KR": "리모컨 앱",
                    "zxx-XX": "ЛГ Rэмotэ AПП"
                },
                "localizedVendorNames": {"": "LG Electronics"},
                "permissions": PERMISSOES_ASSINADAS,
                "serial": "2f930e2d2cfe083771f68e4fe7bb07",
                "vendorId": "com.lge"
            }
        }
    });
    if let Some(chave) = client_key {
        payload["client-key"] = json!(chave);
    }
    json!({"type": "register", "id": "register", "payload": payload})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registro_sem_chave_pede_aviso_na_tela() {
        let msg = mensagem_registro(None);
        assert_eq!(msg["type"], "register");
        assert_eq!(msg["payload"]["pairingType"], "PROMPT");
        assert_eq!(msg["payload"]["forcePairing"], false);
        assert!(msg["payload"].get("client-key").is_none());
    }

    #[test]
    fn registro_com_chave_reaproveita_pareamento() {
        let msg = mensagem_registro(Some("chave-de-teste"));
        assert_eq!(msg["payload"]["client-key"], "chave-de-teste");
    }

    #[test]
    fn bloco_assinado_vai_literal() {
        let msg = mensagem_registro(None);
        let signed = &msg["payload"]["manifest"]["signed"];
        assert_eq!(signed["appId"], "com.lge.test");
        assert_eq!(signed["vendorId"], "com.lge");
        assert_eq!(signed["created"], "20140509");
        assert_eq!(signed["serial"], "2f930e2d2cfe083771f68e4fe7bb07");
        let permissoes = signed["permissions"].as_array().unwrap();
        assert_eq!(permissoes.len(), 16);
        assert!(permissoes.iter().any(|p| p == "CONTROL_INPUT_TEXT"));
        let assinatura = msg["payload"]["manifest"]["signatures"][0]["signature"]
            .as_str()
            .unwrap();
        assert!(assinatura.starts_with("eyJhbGdvcml0aG0iOiJSU0EtU0hBMjU2"));
        assert!(assinatura.ends_with("oa7NQnAtw=="));
    }
}
