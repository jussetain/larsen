//! Protocole IPC JSON de mpv : une commande ou un message par ligne.
//!
//! - Commande : `{"command":["set_property","pause",true],"request_id":7}\n`.
//! - Réponse : `{"request_id":7,"error":"success","data":…}` ; l'ordre des réponses n'est pas
//!   garanti, d'où la table d'attente indexée par `request_id`.
//! - Évènement : `{"event":"property-change","id":1,"name":"pause","data":true}`.
//!
//! [`Ipc`] tourne sur n'importe quel flux `AsyncRead + AsyncWrite` (tube nommé sous Windows,
//! socket Unix ailleurs, voir transport.rs) : une tâche lit, une tâche écrit, les appelants
//! attendent leur réponse sans bloquer les autres.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};

/// Délai de réponse à une commande.
const REPLY_TIMEOUT: Duration = Duration::from_secs(5);
pub const CLOSED: &str = "mpv est fermé";

/// Ligne d'une commande, terminée par un saut de ligne.
pub fn encode(request_id: u64, args: &[Value]) -> Vec<u8> {
    let mut line = serde_json::to_vec(&json!({ "command": args, "request_id": request_id })).unwrap_or_default();
    line.push(b'\n');
    line
}

/// Message reçu de mpv.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// Réponse à la commande `request_id` : sa donnée, ou l'erreur de mpv.
    Reply { request_id: u64, result: Result<Value, String> },
    /// Évènement : son nom et le message entier (champs `name`, `data`, `reason`…).
    Event { name: String, body: Value },
}

/// Lit une ligne ; `None` si elle n'est ni une réponse ni un évènement.
pub fn decode(line: &str) -> Option<Incoming> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    if let Some(name) = v["event"].as_str() {
        return Some(Incoming::Event { name: name.to_string(), body: v });
    }
    let err = v["error"].as_str()?;
    let request_id = v["request_id"].as_u64().unwrap_or(0);
    let result = if err == "success" { Ok(v["data"].clone()) } else { Err(err.to_string()) };
    Some(Incoming::Reply { request_id, result })
}

type Waiter = oneshot::Sender<Result<Value, String>>;

/// Table d'attente : commandes envoyées dont la réponse n'est pas encore arrivée.
#[derive(Default)]
pub struct Pending {
    next: AtomicU64,
    closed: AtomicBool,
    map: Mutex<HashMap<u64, Waiter>>,
}

impl Pending {
    /// Réserve un `request_id` (à partir de 1) ; `None` une fois la connexion fermée.
    pub fn register(&self) -> Option<(u64, oneshot::Receiver<Result<Value, String>>)> {
        let (tx, rx) = oneshot::channel();
        let mut map = self.map.lock().unwrap();
        if self.closed.load(Ordering::SeqCst) {
            return None;
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        map.insert(id, tx);
        Some((id, rx))
    }
    /// Remet sa réponse à l'appelant ; `false` si personne ne l'attend (plus).
    pub fn resolve(&self, id: u64, result: Result<Value, String>) -> bool {
        match self.map.lock().unwrap().remove(&id) {
            Some(tx) => tx.send(result).is_ok(),
            None => false,
        }
    }
    pub fn forget(&self, id: u64) {
        self.map.lock().unwrap().remove(&id);
    }
    /// Connexion fermée : toutes les attentes échouent, les suivantes sont refusées.
    pub fn close(&self) {
        let waiters: Vec<Waiter> = {
            let mut map = self.map.lock().unwrap();
            self.closed.store(true, Ordering::SeqCst);
            map.drain().map(|(_, tx)| tx).collect()
        };
        for tx in waiters {
            let _ = tx.send(Err(CLOSED.to_string()));
        }
    }
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
    pub fn waiting(&self) -> usize {
        self.map.lock().unwrap().len()
    }
}

/// Connexion IPC à mpv.
pub struct Ipc {
    out: mpsc::UnboundedSender<Vec<u8>>,
    pending: Arc<Pending>,
}

impl Ipc {
    /// Démarre la lecture et l'écriture sur `stream`. Le récepteur rend les évènements
    /// (nom, message) ; il se ferme quand mpv ferme la connexion.
    pub fn start<S>(stream: S) -> (Self, mpsc::UnboundedReceiver<(String, Value)>)
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (rd, mut wr) = tokio::io::split(stream);
        let (out, mut out_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let pending = Arc::new(Pending::default());

        tokio::spawn(async move {
            while let Some(line) = out_rx.recv().await {
                if wr.write_all(&line).await.is_err() || wr.flush().await.is_err() {
                    break;
                }
            }
        });

        let table = pending.clone();
        tokio::spawn(async move {
            let mut rd = BufReader::new(rd);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                match rd.read_until(b'\n', &mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                match decode(&String::from_utf8_lossy(&buf)) {
                    Some(Incoming::Reply { request_id, result }) => {
                        table.resolve(request_id, result);
                    }
                    Some(Incoming::Event { name, body }) => {
                        if ev_tx.send((name, body)).is_err() {
                            break;
                        }
                    }
                    None => {}
                }
            }
            // Fin de flux (mpv quitté ou tué) : plus personne n'attend, le récepteur se ferme.
            table.close();
        });

        (Self { out, pending }, ev_rx)
    }

    /// Envoie une commande et attend sa réponse (donnée de mpv, ou son erreur).
    pub async fn command(&self, args: Vec<Value>) -> Result<Value, String> {
        let (id, rx) = self.pending.register().ok_or(CLOSED)?;
        if self.out.send(encode(id, &args)).is_err() {
            self.pending.forget(id);
            return Err(CLOSED.into());
        }
        match tokio::time::timeout(REPLY_TIMEOUT, rx).await {
            Ok(Ok(res)) => res,
            Ok(Err(_)) => Err(CLOSED.into()),
            Err(_) => {
                self.pending.forget(id);
                Err("mpv ne répond pas".into())
            }
        }
    }

    pub fn is_closed(&self) -> bool {
        self.pending.is_closed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_one_line_per_command() {
        let line = encode(7, &[json!("set_property"), json!("pause"), json!(true)]);
        assert_eq!(line.last(), Some(&b'\n'));
        assert_eq!(line.iter().filter(|b| **b == b'\n').count(), 1);
        let v: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(v, json!({ "command": ["set_property", "pause", true], "request_id": 7 }));
        // Un saut de ligne dans un argument reste échappé : toujours une seule ligne.
        let line = encode(1, &[json!("loadfile"), json!("a\nb")]);
        assert_eq!(line.iter().filter(|b| **b == b'\n').count(), 1);
    }

    #[test]
    fn decodes_replies_and_events() {
        assert_eq!(decode(r#"{"request_id":3,"error":"success","data":12.5}"#), Some(Incoming::Reply { request_id: 3, result: Ok(json!(12.5)) }));
        assert_eq!(decode(r#"{"request_id":4,"error":"success"}"#), Some(Incoming::Reply { request_id: 4, result: Ok(Value::Null) }));
        assert_eq!(decode(r#"{"request_id":5,"error":"property unavailable"}"#), Some(Incoming::Reply { request_id: 5, result: Err("property unavailable".into()) }));
        match decode("{\"event\":\"property-change\",\"id\":1,\"name\":\"pause\",\"data\":true}\r\n") {
            Some(Incoming::Event { name, body }) => {
                assert_eq!(name, "property-change");
                assert_eq!((body["name"].as_str(), body["data"].as_bool()), (Some("pause"), Some(true)));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(decode(r#"{"event":"end-file","reason":"eof"}"#).map(|i| matches!(i, Incoming::Event { .. })), Some(true));
        assert_eq!(decode("pas du json"), None);
        assert_eq!(decode("{}"), None);
        assert_eq!(decode(""), None);
    }

    #[test]
    fn pending_table() {
        let p = Pending::default();
        let (a, mut ra) = p.register().unwrap();
        let (b, mut rb) = p.register().unwrap();
        assert_eq!((a, b), (1, 2));
        assert_eq!(p.waiting(), 2);
        // Réponses dans le désordre : chacune va à son appelant.
        assert!(p.resolve(b, Ok(json!("deux"))));
        assert_eq!(rb.try_recv().unwrap(), Ok(json!("deux")));
        assert!(ra.try_recv().is_err());
        assert!(!p.resolve(99, Ok(Value::Null)));
        assert!(!p.resolve(b, Ok(Value::Null)));
        // Fermeture : l'attente restante échoue, plus aucune inscription.
        p.close();
        assert_eq!(ra.try_recv().unwrap(), Err(CLOSED.to_string()));
        assert!(p.register().is_none());
        assert_eq!(p.waiting(), 0);
    }
}
