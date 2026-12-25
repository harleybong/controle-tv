//! Descoberta de TVs na rede local, LG webOS e Samsung Tizen.
//!
//! Primeiro SSDP, perguntando pelos dois sistemas na mesma janela.
//! Samsung encontrada é confirmada e nomeada pela API REST local na
//! porta 8001, igual à referência aberta do plano. Se ninguém
//! responder ao SSDP, varredura de portas na sub-rede /24 do
//! aparelho como reserva: 3001 para LG e 8001 com confirmação REST
//! para Samsung, que acha a TV mesmo com SSDP bloqueado pelo
//! roteador. No Android quem chama segura um MulticastLock durante
//! a descoberta, senão o sistema descarta as respostas multicast
//! com a tela apagada ou em economia.

use std::collections::BTreeMap;
use std::net::{TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::adapter::TvSystem;
use crate::adapters::samsung;

const ST_LG: &str = "urn:lge-com:service:webos-second-screen:1";
const ST_SAMSUNG: &str = "urn:samsung.com:device:RemoteControlReceiver:1";

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FoundTv {
    pub ip: String,
    /// Nome real configurado na TV, quando a descoberta devolve.
    /// Vazio quando só achou a TV, sem nome: a interface mostra o
    /// genérico e nunca grava genérico por cima de nome real.
    pub name: Option<String>,
    pub uuid: Option<String>,
    /// Sistema da TV, no mesmo nome gravado na TV salva. A tela usa
    /// para mostrar marca e sistema e parear pelo adaptador certo.
    pub system: String,
}

pub fn discover(local_ip: Option<&str>) -> Vec<FoundTv> {
    let achadas = ssdp(Duration::from_millis(3000));
    if !achadas.is_empty() {
        return achadas.into_iter().map(confirmar_samsung).collect();
    }
    match local_ip {
        Some(ip) => sweep(ip),
        None => Vec::new(),
    }
}

/// Samsung achada por SSDP ganha nome real pela API REST local.
/// Se a REST não responder, a TV continua na lista sem nome, porque
/// o anúncio SSDP já é dela e o pareamento confirma o resto.
fn confirmar_samsung(mut tv: FoundTv) -> FoundTv {
    if tv.system == TvSystem::SamsungTizen.id() && tv.name.is_none() {
        if let Ok(info) = samsung::device_info(&tv.ip, Duration::from_millis(1200)) {
            tv.name = info.name.filter(|nome| Some(nome) != info.model.as_ref());
        }
    }
    tv
}

fn ssdp(janela: Duration) -> Vec<FoundTv> {
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(400)));
    for st in [ST_LG, ST_SAMSUNG] {
        let pedido = format!(
            "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
             MAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {st}\r\n\r\n"
        );
        for _ in 0..2 {
            let _ = socket.send_to(pedido.as_bytes(), "239.255.255.250:1900");
        }
    }
    let mut achadas: BTreeMap<String, FoundTv> = BTreeMap::new();
    let fim = Instant::now() + janela;
    let mut buf = [0u8; 4096];
    while Instant::now() < fim {
        match socket.recv_from(&mut buf) {
            Ok((n, origem)) => {
                let texto = String::from_utf8_lossy(&buf[..n]);
                if let Some(tv) = parse_ssdp(&texto, &origem.ip().to_string()) {
                    achadas.entry(tv.ip.clone()).or_insert(tv);
                }
            }
            Err(_) => continue,
        }
    }
    achadas.into_values().collect()
}

/// Lê uma resposta SSDP. Devolve None se não for uma TV dos sistemas
/// que o Remo controla.
pub fn parse_ssdp(texto: &str, ip: &str) -> Option<FoundTv> {
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for linha in texto.lines().skip(1) {
        if let Some((chave, valor)) = linha.split_once(':') {
            headers.insert(chave.trim().to_ascii_lowercase(), valor.trim().to_string());
        }
    }
    let st = headers.get("st").map(|s| s.to_ascii_lowercase());
    let system = match st.as_deref() {
        Some(st) if st == ST_LG.to_ascii_lowercase() => TvSystem::LgWebOs,
        Some(st)
            if st == ST_SAMSUNG.to_ascii_lowercase() || st.contains("remotecontrolreceiver") =>
        {
            TvSystem::SamsungTizen
        }
        Some(_) => return None,
        // Sem ST, só aceita com USN, comportamento de sempre. Sem
        // sistema declarado não dá para saber o adaptador, então a
        // resposta é ignorada em vez de chutada como LG.
        None => return None,
    };
    let nome = if system == TvSystem::LgWebOs {
        headers
            .get("dlnadevicename.lge.com")
            .map(|n| url_decode(n).trim().to_string())
            .filter(|n| !n.is_empty())
    } else {
        None
    };
    let uuid = headers.get("usn").and_then(|usn| {
        usn.strip_prefix("uuid:")
            .map(|resto| resto.split("::").next().unwrap_or(resto).to_string())
    });
    Some(FoundTv {
        ip: ip.to_string(),
        name: nome,
        uuid,
        system: system.id().to_string(),
    })
}

/// Nome real de uma TV conhecida, por SSDP direcionado ao IP dela.
/// A LG webOS 4.4 não devolve o nome configurado pelo SSAP, só o
/// modelo, mas anuncia o nome na descoberta, igual ao que aparece
/// ao transmitir a tela. Devolve assim que a TV certa responde;
/// no pior caso espera a janela inteira e devolve vazio.
pub fn ssdp_name_for_ip(ip: &str, janela: Duration) -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    let _ = socket.set_read_timeout(Some(Duration::from_millis(200)));
    let pedido = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
         MAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {ST_LG}\r\n\r\n"
    );
    for _ in 0..2 {
        let _ = socket.send_to(pedido.as_bytes(), "239.255.255.250:1900");
    }
    let fim = Instant::now() + janela;
    let mut buf = [0u8; 4096];
    while Instant::now() < fim {
        if let Ok((n, origem)) = socket.recv_from(&mut buf) {
            if origem.ip().to_string() != ip {
                continue;
            }
            let texto = String::from_utf8_lossy(&buf[..n]);
            if let Some(tv) = parse_ssdp(&texto, ip) {
                if tv.name.is_some() {
                    return tv.name;
                }
            }
        }
    }
    None
}

fn url_decode(texto: &str) -> String {
    let bytes = texto.as_bytes();
    let mut saida = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&texto[i + 1..i + 3], 16) {
                saida.push(v);
                i += 3;
                continue;
            }
        }
        saida.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&saida).into_owned()
}

/// Endereços da sub-rede /24 do aparelho, sem ele mesmo.
pub fn subnet_ips(local_ip: &str) -> Vec<String> {
    let partes: Vec<&str> = local_ip.split('.').collect();
    if partes.len() != 4 {
        return Vec::new();
    }
    let base = format!("{}.{}.{}", partes[0], partes[1], partes[2]);
    (1..=254)
        .map(|n| format!("{base}.{n}"))
        .filter(|ip| ip != local_ip)
        .collect()
}

fn porta_aberta(ip: &str, porta: u16) -> bool {
    format!("{ip}:{porta}")
        .parse()
        .ok()
        .and_then(|a| TcpStream::connect_timeout(&a, Duration::from_millis(350)).ok())
        .is_some()
}

/// Varredura de reserva. Porta 8001 aberta só vira Samsung com a
/// API REST confirmando uma TV Tizen, para outro aparelho com a
/// porta aberta não entrar na lista como TV. Porta 3001 é a LG.
fn classificar(ip: &str) -> Option<FoundTv> {
    if porta_aberta(ip, 8001) {
        if let Ok(info) = samsung::device_info(ip, Duration::from_millis(900)) {
            let tizen = info
                .os
                .as_deref()
                .map(|os| os.eq_ignore_ascii_case("Tizen"))
                .unwrap_or(false);
            if tizen || info.model.is_some() {
                return Some(FoundTv {
                    ip: ip.to_string(),
                    name: info.name.filter(|nome| Some(nome) != info.model.as_ref()),
                    uuid: None,
                    system: TvSystem::SamsungTizen.id().to_string(),
                });
            }
        }
    }
    if porta_aberta(ip, 3001) {
        return Some(FoundTv {
            ip: ip.to_string(),
            name: None,
            uuid: None,
            system: TvSystem::LgWebOs.id().to_string(),
        });
    }
    None
}

fn sweep(local_ip: &str) -> Vec<FoundTv> {
    let alvos = subnet_ips(local_ip);
    let mut handles = Vec::new();
    for lote in alvos.chunks(48) {
        let lote: Vec<String> = lote.to_vec();
        handles.push(std::thread::spawn(move || {
            lote.iter()
                .filter_map(|ip| classificar(ip))
                .collect::<Vec<_>>()
        }));
    }
    let mut achadas = Vec::new();
    for handle in handles {
        if let Ok(tvs) = handle.join() {
            achadas.extend(tvs);
        }
    }
    achadas.sort_by(|a, b| a.ip.cmp(&b.ip));
    achadas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resposta_ssdp_da_tv() {
        let texto = "HTTP/1.1 200 OK\r\n\
            ST: urn:lge-com:service:webos-second-screen:1\r\n\
            USN: uuid:abc-123::urn:lge-com:service:webos-second-screen:1\r\n\
            DLNADeviceName.lge.com: Aparelho%20da%20Varanda\r\n\r\n";
        let tv = parse_ssdp(texto, "192.168.0.10").unwrap();
        assert_eq!(tv.ip, "192.168.0.10");
        assert_eq!(tv.name.as_deref(), Some("Aparelho da Varanda"));
        assert_eq!(tv.uuid.as_deref(), Some("abc-123"));
        assert_eq!(tv.system, "lg-webos");
    }

    #[test]
    fn resposta_ssdp_da_samsung() {
        let texto = "HTTP/1.1 200 OK\r\n\
            ST: urn:samsung.com:device:RemoteControlReceiver:1\r\n\
            USN: uuid:def-456::urn:samsung.com:device:RemoteControlReceiver:1\r\n\r\n";
        let tv = parse_ssdp(texto, "192.168.0.20").unwrap();
        assert_eq!(tv.system, "samsung-tizen");
        assert_eq!(tv.uuid.as_deref(), Some("def-456"));
        // Nome da Samsung vem da REST local, não do SSDP.
        assert_eq!(tv.name, None);
    }

    #[test]
    fn resposta_sem_nome_nao_inventa_generico() {
        let texto = "HTTP/1.1 200 OK\r\n\
            ST: urn:lge-com:service:webos-second-screen:1\r\n\
            USN: uuid:abc-123::urn:lge-com:service:webos-second-screen:1\r\n\r\n";
        let tv = parse_ssdp(texto, "192.168.0.10").unwrap();
        assert_eq!(tv.name, None);
    }

    #[test]
    fn resposta_de_outro_aparelho_e_ignorada() {
        let texto = "HTTP/1.1 200 OK\r\nST: urn:schemas-upnp-org:device:MediaRenderer:1\r\n\r\n";
        assert!(parse_ssdp(texto, "192.168.0.11").is_none());
        assert!(parse_ssdp("lixo", "192.168.0.11").is_none());
    }

    #[test]
    fn subrede_exclui_o_proprio_aparelho() {
        let ips = subnet_ips("192.168.0.5");
        assert_eq!(ips.len(), 253);
        assert!(!ips.iter().any(|ip| ip == "192.168.0.5"));
        assert!(ips.iter().any(|ip| ip == "192.168.0.1"));
        assert!(subnet_ips("nao-e-ip").is_empty());
    }
}
