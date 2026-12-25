//! Fila de eventos de um adaptador, comum a todos os sistemas.
//!
//! A thread leitora de cada adaptador empurra eventos aqui e a
//! interface recolhe com poll_events. Quem recolhe dorme na Condvar
//! até um evento chegar ou o prazo vencer, sem laço de espera ativa
//! e sem polling rápido em segundo plano.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

pub struct EventQueue {
    fila: Mutex<VecDeque<Value>>,
    aviso: Condvar,
}

impl Default for EventQueue {
    fn default() -> Self {
        Self::new()
    }
}

impl EventQueue {
    pub fn new() -> Self {
        EventQueue {
            fila: Mutex::new(VecDeque::new()),
            aviso: Condvar::new(),
        }
    }

    pub fn push(&self, evento: Value) {
        if let Ok(mut fila) = self.fila.lock() {
            if fila.len() > 200 {
                fila.pop_front();
            }
            fila.push_back(evento);
            self.aviso.notify_all();
        }
    }

    pub fn drain_wait(&self, wait_ms: u64) -> Vec<Value> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn fila_acorda_quem_espera() {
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
    fn fila_respeita_o_prazo() {
        let fila = EventQueue::new();
        let inicio = Instant::now();
        assert!(fila.drain_wait(60).is_empty());
        assert!(inicio.elapsed() >= Duration::from_millis(50));
    }
}
