//! WebSocket com a TV, seguro na porta 3001 e puro na 3000.
//!
//! A TV apresenta certificado autoassinado. No primeiro pareamento o
//! sha256 dele é guardado; nas conexões seguintes o certificado é
//! conferido contra esse valor e qualquer troca recusa a conexão.
//! Com certificado fixado, nunca cair para a porta pura: seria tirar
//! a proteção justamente de quem já pareou.

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use sha2::{Digest, Sha256};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{client_tls_with_config, Connector, Message, WebSocket};

use crate::i18n;

pub type Ws = WebSocket<MaybeTlsStream<TcpStream>>;

#[derive(Debug)]
pub enum WsError {
    /// O certificado apresentado não é o fixado no pareamento.
    CertificadoTrocado,
    Outra(String),
}

impl std::fmt::Display for WsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WsError::CertificadoTrocado => write!(f, "{}", i18n::msg("cert_changed")),
            WsError::Outra(msg) => write!(f, "{msg}"),
        }
    }
}

pub fn sha256_hex(dados: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(dados);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// O provedor ring foi escolhido pelo tamanho no Android e porque a
// TV fala TLS 1.2 na rede local. O aviso de depreciação é sobre
// algoritmos pós-quânticos, que não fazem falta aqui.
#[allow(deprecated)]
fn provedor() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

struct Verificador {
    fixado: Option<String>,
    observado: Arc<Mutex<Option<String>>>,
}

impl std::fmt::Debug for Verificador {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Verificador").finish_non_exhaustive()
    }
}

impl ServerCertVerifier for Verificador {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        let hash = sha256_hex(end_entity.as_ref());
        if let Ok(mut observado) = self.observado.lock() {
            *observado = Some(hash.clone());
        }
        if let Some(fixado) = &self.fixado {
            if !fixado.eq_ignore_ascii_case(&hash) {
                return Err(rustls::Error::General(i18n::msg("cert_mismatch")));
            }
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &provedor().signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &provedor().signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        provedor()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

fn config_tls(fixado: Option<&str>, observado: Arc<Mutex<Option<String>>>) -> rustls::ClientConfig {
    let provedor = Arc::new(provedor());
    rustls::ClientConfig::builder_with_provider(provedor)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .expect("versões TLS 1.2 e 1.3 com ring")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Verificador {
            fixado: fixado.map(str::to_string),
            observado,
        }))
        .with_no_client_auth()
}

/// Abre o WebSocket em `url` (`wss://ip:3001/...` ou `ws://ip:3000/...`).
/// Devolve também o sha256 do certificado apresentado, quando seguro.
pub fn conectar(url: &str, fixado: Option<&str>) -> Result<(Ws, Option<String>), WsError> {
    let uri: tungstenite::http::Uri =
        url.parse()
            .map_err(|e: tungstenite::http::uri::InvalidUri| {
                WsError::Outra(i18n::fmt("invalid_address", &[url, &e.to_string()]))
            })?;
    let host = uri
        .host()
        .ok_or_else(|| WsError::Outra(i18n::fmt("address_no_host", &[url])))?;
    let seguro = uri.scheme_str() == Some("wss");
    let porta = uri.port_u16().unwrap_or(if seguro { 3001 } else { 3000 });
    let endereco = format!("{host}:{porta}")
        .to_socket_addrs()
        .map_err(|e| WsError::Outra(e.to_string()))?
        .next()
        .ok_or_else(|| WsError::Outra(i18n::fmt("resolve_failed", &[host])))?;
    let tcp = TcpStream::connect_timeout(&endereco, Duration::from_secs(3)).map_err(|e| {
        WsError::Outra(i18n::fmt(
            "tv_no_answer_at",
            &[host, &porta.to_string(), &e.to_string()],
        ))
    })?;
    let _ = tcp.set_nodelay(true);
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = tcp.set_write_timeout(Some(Duration::from_secs(10)));

    let observado = Arc::new(Mutex::new(None));
    let connector = if seguro {
        Some(Connector::Rustls(Arc::new(config_tls(
            fixado,
            observado.clone(),
        ))))
    } else {
        None
    };
    let (ws, _resposta) = client_tls_with_config(url, tcp, None, connector).map_err(|e| {
        let visto = observado.lock().ok().and_then(|o| o.clone());
        match (fixado, visto) {
            (Some(f), Some(v)) if !f.eq_ignore_ascii_case(&v) => WsError::CertificadoTrocado,
            _ => WsError::Outra(i18n::fmt("websocket_failed", &[&e.to_string()])),
        }
    })?;
    let hash = observado.lock().ok().and_then(|o| o.clone());
    Ok((ws, hash))
}

/// Timeout curto de leitura, para a thread leitora não segurar o
/// soquete e os botões saírem sem esperar.
pub fn timeout_leitura(ws: &Ws, duracao: Duration) {
    let tcp = match ws.get_ref() {
        MaybeTlsStream::Plain(s) => Some(s),
        MaybeTlsStream::Rustls(s) => Some(s.get_ref()),
        _ => None,
    };
    if let Some(tcp) = tcp {
        let _ = tcp.set_read_timeout(Some(duracao));
    }
}

/// Uma leitura do WebSocket, já traduzida para o que os adaptadores
/// precisam: texto, espera curta ou conexão fechada. Ping da TV é
/// respondido aqui com pong, como o protocolo pede.
pub enum Leitura {
    Texto(String),
    Timeout,
    Fechou,
}

pub fn ler_mensagem(ws: &mut Ws) -> Leitura {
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
    fn sha256_conhecido() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(sha256_hex(b"").len(), 64);
    }
}
