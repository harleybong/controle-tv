//! Descoberta de TVs webOS na rede local.
//!
//! Primeiro SSDP, que devolve nome e UUID. Se ninguém responder,
//! varredura da porta 3001 na sub-rede /24 do aparelho, que acha a TV
//! mesmo com SSDP bloqueado pelo roteador. No Android quem chama
//! segura um MulticastLock durante a descoberta, senão o sistema
//! descarta as respostas multicast com a tela apagada ou em economia.

use std::collections::BTreeMap;
use std::net::{TcpStream, UdpSocket};
use std::time::{Duration, Instant};

use serde::Serialize;

const ST: &str = "urn:lge-com:service:webos-second-screen:1";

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
        return achadas;
    }
    match local_ip {
        Some(ip) => sweep(ip),
        None => Vec::new(),
    }
}

fn ssdp(janela: Duration) -> Vec<FoundTv> {
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(_) => return Vec::new(),
    };
    let _ = socket.set_read_timeout(Some(Duration::from_millis(400)));
    let pedido = format!(
        "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\n\
         MAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {ST}\r\n\r\n"
    );
    for _ in 0..2 {
        let _ = socket.send_to(pedido.as_bytes(), "239.255.255.250:1900");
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

/// Lê uma resposta SSDP. Devolve None se não for uma TV webOS.
pub fn parse_ssdp(texto: &str, ip: &str) -> Option<FoundTv> {
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for linha in texto.lines().skip(1) {
        if let Some((chave, valor)) = linha.split_once(':') {
            headers.insert(chave.trim().to_ascii_lowercase(), valor.trim().to_string());
        }
    }
    if let Some(st) = headers.get("st") {
        if !st.eq_ignore_ascii_case(ST) {
            return None;
        }
    } else if !headers.contains_key("usn") {
        return None;
    }
    let nome = headers
        .get("dlnadevicename.lge.com")
        .map(|n| url_decode(n).trim().to_string())
        .filter(|n| !n.is_empty());
    let uuid = headers.get("usn").and_then(|usn| {
        usn.strip_prefix("uuid:")
            .map(|resto| resto.split("::").next().unwrap_or(resto).to_string())
    });
    Some(FoundTv {
        ip: ip.to_string(),
        name: nome,
        uuid,
        system: crate::adapter::TvSystem::LgWebOs.id().to_string(),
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
         MAN: \"ssdp:discover\"\r\nMX: 1\r\nST: {ST}\r\n\r\n"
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

fn sweep(local_ip: &str) -> Vec<FoundTv> {
    let alvos = subnet_ips(local_ip);
    let mut handles = Vec::new();
    for lote in alvos.chunks(48) {
        let lote: Vec<String> = lote.to_vec();
        handles.push(std::thread::spawn(move || {
            lote.into_iter()
                .filter(|ip| {
                    let addr = format!("{ip}:3001");
                    addr.parse()
                        .ok()
                        .and_then(|a| {
                            TcpStream::connect_timeout(&a, Duration::from_millis(350)).ok()
                        })
                        .is_some()
                })
                .collect::<Vec<String>>()
        }));
    }
    let mut achadas = Vec::new();
    for handle in handles {
        if let Ok(ips) = handle.join() {
            for ip in ips {
                achadas.push(FoundTv {
                    ip,
                    name: None,
                    uuid: None,
                    system: crate::adapter::TvSystem::LgWebOs.id().to_string(),
                });
            }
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
