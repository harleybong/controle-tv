//! Wake-on-LAN: liga a TV desligada com um pacote mágico em broadcast.
//!
//! Os MACs são aprendidos enquanto a TV está ligada, pela consulta de
//! rede do SSAP, e guardados no aparelho. O pacote vai para os dois
//! MACs, wifi e cabo, porque mandar só para o de cabo nunca acorda TV
//! que está no wifi, e vice versa. O pacote leva o trailer THINQ que
//! o app original usa; pacote mágico puro também funciona nas TVs
//! webOS, o trailer só casa com o comportamento de fábrica.

use std::net::UdpSocket;

use crate::Result;

/// Quantas vezes o pacote de cada MAC é repetido. TV em espera
/// profunda pode perder o primeiro pacote enquanto a interface de
/// rede acorda, então repetir é barato e aumenta a chance.
const REPETICOES: usize = 3;

pub fn parse_mac(texto: &str) -> Result<[u8; 6]> {
    let limpo: String = texto.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if limpo.len() != 12 {
        return Err(format!("MAC inválido: {texto}"));
    }
    let mut mac = [0u8; 6];
    for i in 0..6 {
        mac[i] = u8::from_str_radix(&limpo[i * 2..i * 2 + 2], 16)
            .map_err(|_| format!("MAC inválido: {texto}"))?;
    }
    Ok(mac)
}

pub fn magic_packet(mac: [u8; 6]) -> Vec<u8> {
    let mut pacote = Vec::with_capacity(6 + 16 * 6 + 5);
    pacote.extend_from_slice(&[0xFF; 6]);
    for _ in 0..16 {
        pacote.extend_from_slice(&mac);
    }
    pacote.extend_from_slice(b"THINQ");
    pacote
}

/// Destinos do pacote: broadcast global, broadcast da sub-rede se
/// informado e o IP salvo da TV em unicast, sem repetir destino.
/// Quem chama no Android passa o broadcast do DHCP, que é o caminho
/// confiável na rede local; o unicast cobre roteador que filtra
/// broadcast entre wifi e cabo.
pub fn destinos(broadcast: Option<&str>, ip: Option<&str>) -> Vec<String> {
    let mut lista = vec!["255.255.255.255".to_string()];
    for extra in [broadcast, ip].into_iter().flatten() {
        let extra = extra.trim();
        if !extra.is_empty() && !lista.iter().any(|d| d == extra) {
            lista.push(extra.to_string());
        }
    }
    lista
}

/// MACs válidos e sem repetição, na ordem recebida. MAC inválido ou
/// vazio é ignorado para o outro ainda poder acordar a TV.
pub fn macs_validos(textos: &[&str]) -> Vec<[u8; 6]> {
    let mut lista: Vec<[u8; 6]> = Vec::new();
    for texto in textos {
        if let Ok(mac) = parse_mac(texto) {
            if !lista.contains(&mac) {
                lista.push(mac);
            }
        }
    }
    lista
}

/// Manda o pacote mágico de cada MAC para cada destino, nas portas 9
/// e 7, repetindo algumas vezes. Erro só quando nenhum MAC é válido
/// ou nenhum envio sai.
pub fn wake_multi(macs: &[&str], broadcast: Option<&str>, ip: Option<&str>) -> Result<()> {
    let validos = macs_validos(macs);
    if validos.is_empty() {
        return Err("nenhum endereço de rede da TV guardado".to_string());
    }
    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    socket.set_broadcast(true).map_err(|e| e.to_string())?;
    let destinos = destinos(broadcast, ip);
    let mut enviado = false;
    for _ in 0..REPETICOES {
        for mac in &validos {
            let pacote = magic_packet(*mac);
            for destino in &destinos {
                for porta in [9u16, 7] {
                    if socket
                        .send_to(&pacote, format!("{destino}:{porta}"))
                        .is_ok()
                    {
                        enviado = true;
                    }
                }
            }
        }
    }
    if enviado {
        Ok(())
    } else {
        Err("não consegui enviar o pacote Wake-on-LAN".to_string())
    }
}

/// Um MAC só, caminho antigo mantido para compatibilidade.
pub fn wake(mac_texto: &str, broadcast: Option<&str>) -> Result<()> {
    wake_multi(&[mac_texto], broadcast, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_com_dois_pontos_e_sem_separador() {
        assert_eq!(
            parse_mac("aa:bb:cc:dd:ee:ff").unwrap(),
            [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]
        );
        assert_eq!(
            parse_mac("AABBCCDDEEFF").unwrap(),
            [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff]
        );
        assert!(parse_mac("aa:bb:cc").is_err());
        assert!(parse_mac("").is_err());
    }

    #[test]
    fn pacote_magico_tem_formato_certo() {
        let pacote = magic_packet([1, 2, 3, 4, 5, 6]);
        assert_eq!(pacote.len(), 6 + 16 * 6 + 5);
        assert_eq!(&pacote[0..6], &[0xFF; 6]);
        assert_eq!(&pacote[6..12], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(&pacote[96..102], &[1, 2, 3, 4, 5, 6]);
        assert_eq!(&pacote[102..], b"THINQ");
    }

    #[test]
    fn varios_macs_sem_repetir_e_ignorando_invalido() {
        let macs = macs_validos(&[
            "aa:bb:cc:dd:ee:ff",
            "11:22:33:44:55:66",
            "AABBCCDDEEFF",
            "",
            "invalido",
        ]);
        assert_eq!(
            macs,
            vec![
                [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff],
                [0x11, 0x22, 0x33, 0x44, 0x55, 0x66]
            ]
        );
        assert!(macs_validos(&["", "invalido"]).is_empty());
    }

    #[test]
    fn destinos_com_broadcast_e_unicast_sem_repetir() {
        assert_eq!(destinos(None, None), vec!["255.255.255.255"]);
        assert_eq!(
            destinos(Some("192.168.0.255"), Some("192.168.0.10")),
            vec!["255.255.255.255", "192.168.0.255", "192.168.0.10"]
        );
        assert_eq!(
            destinos(Some("255.255.255.255"), Some("")),
            vec!["255.255.255.255"]
        );
    }

    #[test]
    fn wake_sem_mac_valido_da_erro() {
        assert!(wake_multi(&[], None, None).is_err());
        assert!(wake_multi(&["invalido"], None, Some("192.168.0.10")).is_err());
    }
}
