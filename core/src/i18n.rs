//! Idiomas do núcleo: português, inglês e espanhol.
//!
//! A interface manda o idioma escolhido no campo `lang` de cada
//! comando JSON e as mensagens de erro que chegam à tela saem
//! nesse idioma. Sem campo, vale o último idioma recebido, e o
//! padrão inicial é português, o comportamento de sempre. Chave
//! desconhecida devolve a própria chave, para o erro aparecer em
//! teste em vez de sumir.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    Pt,
    En,
    Es,
}

impl Lang {
    pub fn from_code(code: &str) -> Option<Lang> {
        let base = code.trim().to_ascii_lowercase();
        let base = base.split(['-', '_']).next().unwrap_or("");
        match base {
            "pt" => Some(Lang::Pt),
            "en" => Some(Lang::En),
            "es" => Some(Lang::Es),
            _ => None,
        }
    }

    pub fn code(&self) -> &'static str {
        match self {
            Lang::Pt => "pt",
            Lang::En => "en",
            Lang::Es => "es",
        }
    }
}

static ATUAL: AtomicU8 = AtomicU8::new(0);

/// Fixa o idioma das próximas mensagens. Código desconhecido é
/// ignorado, mantendo o idioma anterior.
pub fn set_language(code: &str) {
    if let Some(lang) = Lang::from_code(code) {
        ATUAL.store(
            match lang {
                Lang::Pt => 0,
                Lang::En => 1,
                Lang::Es => 2,
            },
            Ordering::SeqCst,
        );
    }
}

pub fn current() -> Lang {
    match ATUAL.load(Ordering::SeqCst) {
        1 => Lang::En,
        2 => Lang::Es,
        _ => Lang::Pt,
    }
}

/// Mensagem no idioma atual.
pub fn msg(chave: &str) -> String {
    msg_in(current(), chave).to_string()
}

/// Mensagem no idioma atual, trocando {0}, {1} e assim por diante
/// pelos argumentos, na ordem.
pub fn fmt(chave: &str, args: &[&str]) -> String {
    let mut texto = msg(chave);
    for (i, arg) in args.iter().enumerate() {
        texto = texto.replace(&format!("{{{i}}}"), arg);
    }
    texto
}

pub fn msg_in(lang: Lang, chave: &str) -> &'static str {
    let (pt, en, es) = match chave {
        "invalid_mac" => (
            "MAC inválido: {0}",
            "Invalid MAC: {0}",
            "MAC no válido: {0}",
        ),
        "no_network_address" => (
            "nenhum endereço de rede da TV guardado",
            "no TV network address saved",
            "ninguna dirección de red de la TV guardada",
        ),
        "wol_send_failed" => (
            "não consegui enviar o pacote Wake-on-LAN",
            "could not send the Wake-on-LAN packet",
            "no pude enviar el paquete Wake-on-LAN",
        ),
        "cert_changed" => (
            "o certificado da TV mudou desde o pareamento, conexão recusada",
            "the TV certificate changed since pairing, connection refused",
            "el certificado de la TV cambió desde el emparejamiento, conexión rechazada",
        ),
        "cert_mismatch" => (
            "certificado diferente do fixado no pareamento",
            "certificate differs from the one pinned at pairing",
            "certificado distinto del fijado en el emparejamiento",
        ),
        "invalid_address" => (
            "endereço inválido {0}: {1}",
            "invalid address {0}: {1}",
            "dirección no válida {0}: {1}",
        ),
        "address_no_host" => (
            "endereço sem host: {0}",
            "address without a host: {0}",
            "dirección sin host: {0}",
        ),
        "resolve_failed" => (
            "não resolveu {0}",
            "could not resolve {0}",
            "no se pudo resolver {0}",
        ),
        "tv_no_answer_at" => (
            "TV não respondeu em {0}:{1}: {2}",
            "TV did not respond at {0}:{1}: {2}",
            "la TV no respondió en {0}:{1}: {2}",
        ),
        "websocket_failed" => (
            "falha no WebSocket com a TV: {0}",
            "WebSocket failure with the TV: {0}",
            "error en el WebSocket con la TV: {0}",
        ),
        "unknown_tv_system" => (
            "sistema de TV desconhecido: {0}",
            "unknown TV system: {0}",
            "sistema de TV desconocido: {0}",
        ),
        "no_tv_configured" => (
            "nenhuma TV configurada",
            "no TV configured",
            "ninguna TV configurada",
        ),
        "pinned_cert_no_plain" => (
            "{0}. Com certificado fixado não caio para a porta pura.",
            "{0}. With a pinned certificate I will not fall back to the plain port.",
            "{0}. Con el certificado fijado no paso al puerto sin cifrar.",
        ),
        "mac_read_warning" => (
            "conectou, mas não deu para ler os endereços de rede da TV: {0}. Ligar por Wake-on-LAN pode não funcionar.",
            "connected, but the TV network addresses could not be read: {0}. Turning it on with Wake-on-LAN may not work.",
            "se conectó, pero no se pudieron leer las direcciones de red de la TV: {0}. Encenderla con Wake-on-LAN puede no funcionar.",
        ),
        "register_send_failed" => (
            "falha ao enviar o registro: {0}",
            "failed to send the registration: {0}",
            "error al enviar el registro: {0}",
        ),
        "pairing_refused" => (
            "pareamento recusado pela TV: {0}",
            "pairing refused by the TV: {0}",
            "emparejamiento rechazado por la TV: {0}",
        ),
        "no_detail" => ("sem detalhe", "no detail", "sin detalle"),
        "pairing_closed" => (
            "a TV fechou a conexão durante o pareamento",
            "the TV closed the connection during pairing",
            "la TV cerró la conexión durante el emparejamiento",
        ),
        "pairing_timeout" => (
            "tempo esgotado esperando o aceite do pareamento na TV",
            "timed out waiting for pairing to be accepted on the TV",
            "tiempo agotado esperando que se acepte el emparejamiento en la TV",
        ),
        "connection_dropped" => (
            "a conexão com a TV caiu",
            "the connection to the TV dropped",
            "la conexión con la TV se cayó",
        ),
        "no_connection" => (
            "sem conexão com a TV",
            "no connection to the TV",
            "sin conexión con la TV",
        ),
        "send_failed" => (
            "falha ao enviar para a TV: {0}",
            "failed to send to the TV: {0}",
            "error al enviar a la TV: {0}",
        ),
        "tv_no_response" => (
            "a TV não respondeu a {0}",
            "the TV did not respond to {0}",
            "la TV no respondió a {0}",
        ),
        "tv_error_no_detail" => (
            "erro sem detalhe da TV",
            "error from the TV with no detail",
            "error de la TV sin detalle",
        ),
        "tv_refused" => (
            "a TV recusou {0}",
            "the TV refused {0}",
            "la TV rechazó {0}",
        ),
        "no_pointer_socket" => (
            "a TV não devolveu o soquete de botões",
            "the TV did not return the button socket",
            "la TV no devolvió el socket de botones",
        ),
        "button_send_failed" => (
            "falha ao enviar o botão: {0}",
            "failed to send the button: {0}",
            "error al enviar el botón: {0}",
        ),
        "unknown_button" => (
            "botão desconhecido: {0}",
            "unknown button: {0}",
            "botón desconocido: {0}",
        ),
        "missing_field" => ("{0} ausente", "missing {0}", "falta {0}"),
        "unknown_operation_lg" => (
            "operação desconhecida para LG webOS: {0}",
            "unknown operation for LG webOS: {0}",
            "operación desconocida para LG webOS: {0}",
        ),
        "invalid_command" => (
            "comando inválido: {0}",
            "invalid command: {0}",
            "comando no válido: {0}",
        ),
        "jni_invalid_command" => (
            "comando inválido vindo do Kotlin",
            "invalid command coming from Kotlin",
            "comando no válido venido de Kotlin",
        ),
        "jni_session_not_found" => (
            "sessão do núcleo não encontrada",
            "core session not found",
            "sesión del núcleo no encontrada",
        ),
        "jni_internal_failure" => (
            "falha interna do núcleo, sessão preservada",
            "internal core failure, session preserved",
            "error interno del núcleo, sesión preservada",
        ),
        "unknown_operation_samsung" => (
            "operação desconhecida para Samsung Tizen: {0}",
            "unknown operation for Samsung Tizen: {0}",
            "operación desconocida para Samsung Tizen: {0}",
        ),
        "samsung_standby" => (
            "a TV Samsung está em espera e o canal de controle está fechado. Ligue a TV e tente de novo.",
            "the Samsung TV is in standby and the control channel is closed. Turn the TV on and try again.",
            "la TV Samsung está en espera y el canal de control está cerrado. Enciende la TV e inténtalo de nuevo.",
        ),
        "samsung_apps_no_answer" => (
            "a TV Samsung não respondeu a lista de apps. Alguns anos de modelo não devolvem essa lista.",
            "the Samsung TV did not answer the app list. Some model years do not return that list.",
            "la TV Samsung no respondió la lista de aplicaciones. Algunos años de modelo no devuelven esa lista.",
        ),
        "report_untested" => (
            "implementado sem teste em TV real",
            "implemented without a real TV test",
            "implementado sin prueba en una TV real",
        ),
        "report_yes" => ("sim", "yes", "sí"),
        "report_no" => ("não", "no", "no"),
        "report_unknown" => ("não informado", "not reported", "no informado"),
        _ => return chave_static(chave),
    };
    match lang {
        Lang::Pt => pt,
        Lang::En => en,
        Lang::Es => es,
    }
}

// Chave desconhecida não tem texto estático próprio. Devolve um
// marcador fixo em vez de vazar a chave crua para a tela, e o
// teste de chaves pega o esquecimento antes do push.
fn chave_static(_chave: &str) -> &'static str {
    "erro sem detalhe"
}

/// Todas as chaves conhecidas, para o teste conferir os três
/// idiomas sem faltar nem sobrar.
pub const KEYS: &[&str] = &[
    "invalid_mac",
    "no_network_address",
    "wol_send_failed",
    "cert_changed",
    "cert_mismatch",
    "invalid_address",
    "address_no_host",
    "resolve_failed",
    "tv_no_answer_at",
    "websocket_failed",
    "unknown_tv_system",
    "no_tv_configured",
    "pinned_cert_no_plain",
    "mac_read_warning",
    "register_send_failed",
    "pairing_refused",
    "no_detail",
    "pairing_closed",
    "pairing_timeout",
    "connection_dropped",
    "no_connection",
    "send_failed",
    "tv_no_response",
    "tv_error_no_detail",
    "tv_refused",
    "no_pointer_socket",
    "button_send_failed",
    "unknown_button",
    "missing_field",
    "unknown_operation_lg",
    "invalid_command",
    "jni_invalid_command",
    "jni_session_not_found",
    "jni_internal_failure",
    "unknown_operation_samsung",
    "samsung_standby",
    "samsung_apps_no_answer",
    "report_untested",
    "report_yes",
    "report_no",
    "report_unknown",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toda_chave_tem_os_tres_idiomas() {
        for chave in KEYS {
            for lang in [Lang::Pt, Lang::En, Lang::Es] {
                let texto = msg_in(lang, chave);
                assert!(!texto.is_empty(), "{chave} vazio em {lang:?}");
                assert_ne!(texto, "erro sem detalhe", "{chave} sem texto em {lang:?}");
                assert!(!texto.contains('\u{2014}'), "{chave} com travessão");
            }
        }
    }

    #[test]
    fn codigo_de_idioma_com_regiao() {
        assert_eq!(Lang::from_code("pt-BR"), Some(Lang::Pt));
        assert_eq!(Lang::from_code("en_US"), Some(Lang::En));
        assert_eq!(Lang::from_code("es"), Some(Lang::Es));
        assert_eq!(Lang::from_code("fr"), None);
        assert_eq!(Lang::from_code(""), None);
    }

    #[test]
    fn argumentos_entram_no_lugar() {
        set_language("en");
        assert_eq!(fmt("unknown_button", &["HOME"]), "unknown button: HOME");
        set_language("es");
        assert_eq!(fmt("missing_field", &["uri"]), "falta uri");
        set_language("pt");
        assert_eq!(fmt("missing_field", &["uri"]), "uri ausente");
    }
}
