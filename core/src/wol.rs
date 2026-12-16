//! Wake-on-LAN: liga a TV desligada com um pacote mágico em broadcast.
//!
//! O MAC é aprendido enquanto a TV está ligada, pela consulta de rede
//! do SSAP, e guardado no aparelho. O pacote leva o trailer THINQ que
//! o app original usa; pacote mágico puro também funciona nas TVs
//! webOS, o trailer só casa com o comportamento de fábrica.

use std::net::UdpSocket;

use crate::Result;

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

/// Manda o pacote para o broadcast global e, se informado, para o
/// broadcast da sub-rede, nas portas 9 e 7. Quem chama no Android
/// passa o broadcast do DHCP, que é o caminho confiável na rede local.
pub fn wake(mac_texto: &str, broadcast: Option<&str>) -> Result<()> {
    let pacote = magic_packet(parse_mac(mac_texto)?);
    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    socket.set_broadcast(true).map_err(|e| e.to_string())?;
    let mut destinos = vec!["255.255.255.255".to_string()];
    if let Some(b) = broadcast {
        if !b.is_empty() && b != "255.255.255.255" {
            destinos.push(b.to_string());
        }
    }
    let mut enviado = false;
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
    if enviado {
        Ok(())
    } else {
        Err("não consegui enviar o pacote Wake-on-LAN".to_string())
    }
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
}
