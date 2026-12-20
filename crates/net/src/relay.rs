//! Krótkie połączenia z przekaźnikami Nostr: zapytanie albo publikacja jednego wpisu.

use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tungstenite::http::Uri;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket, client_tls_with_config};

use crate::event::Event;

const CONNECT: Duration = Duration::from_secs(6);
const READ: Duration = Duration::from_secs(6);
/// Cała rozmowa z jednym przekaźnikiem; wolny nie może wstrzymywać reszty.
const TOTAL: Duration = Duration::from_secs(12);
const MAX_MESSAGE: usize = 512 * 1024;
const MAX_EVENTS: usize = 1000;
const SUBSCRIPTION: &str = "modnet";

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

/// Tylko szyfrowane połączenia; wyjątkiem jest ten sam komputer.
pub fn check_url(url: &str) -> Result<(String, u16), String> {
    let uri: Uri = url.parse().map_err(|_| format!("zły adres {url}"))?;
    let host = uri.host().unwrap_or_default().to_owned();
    let local = matches!(host.as_str(), "127.0.0.1" | "localhost");
    let has_login = uri.authority().is_some_and(|a| a.as_str().contains('@'));
    let default_port = match uri.scheme_str() {
        Some("wss") if !host.is_empty() && !has_login => 443,
        Some("ws") if local => 80,
        _ => return Err(format!("adres {url} powinien zaczynać się od wss://")),
    };
    Ok((host, uri.port_u16().unwrap_or(default_port)))
}

fn connect(url: &str) -> Result<Socket, String> {
    let (host, port) = check_url(url)?;
    let addresses = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| e.to_string())?;
    let mut last = "nie znaleziono adresu".to_owned();
    let mut stream = None;
    for address in addresses.take(4) {
        match TcpStream::connect_timeout(&address, CONNECT) {
            Ok(connected) => {
                stream = Some(connected);
                break;
            }
            Err(e) => last = e.to_string(),
        }
    }
    let stream = stream.ok_or(last)?;
    stream
        .set_read_timeout(Some(READ))
        .and_then(|()| stream.set_write_timeout(Some(READ)))
        .map_err(|e| e.to_string())?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let (socket, _) =
        client_tls_with_config(url, stream, Some(config), None).map_err(|e| e.to_string())?;
    Ok(socket)
}

fn send(socket: &mut Socket, message: &Value) -> Result<(), String> {
    socket
        .send(Message::text(message.to_string()))
        .map_err(|e| e.to_string())
}

/// Następna wiadomość przekaźnika, będąca tablicą JSON.
fn receive(socket: &mut Socket, start: Instant) -> Result<Vec<Value>, String> {
    loop {
        if start.elapsed() > TOTAL {
            return Err("przekaźnik odpowiada zbyt wolno".into());
        }
        let message = socket.read().map_err(|e| e.to_string())?;
        if let Message::Text(text) = message
            && let Ok(Value::Array(parts)) = serde_json::from_str(text.as_str())
        {
            return Ok(parts);
        }
    }
}

/// Pobiera wpisy pasujące do filtrów. Podpisów tu nie sprawdzamy.
pub fn query(url: &str, filters: &[Value]) -> Result<Vec<Event>, String> {
    let start = Instant::now();
    let mut socket = connect(url)?;
    let mut request = vec![json!("REQ"), json!(SUBSCRIPTION)];
    request.extend(filters.iter().cloned());
    send(&mut socket, &Value::Array(request))?;
    let mut events = Vec::new();
    loop {
        let parts = match receive(&mut socket, start) {
            Ok(parts) => parts,
            // Część wyników jest lepsza niż żadne.
            Err(_) if !events.is_empty() => break,
            Err(error) => return Err(error),
        };
        match parts.first().and_then(Value::as_str) {
            Some("EVENT") => {
                let event = parts.into_iter().nth(2);
                if let Some(event) = event.and_then(|e| serde_json::from_value(e).ok()) {
                    events.push(event);
                }
                if events.len() >= MAX_EVENTS {
                    break;
                }
            }
            Some("EOSE") => break,
            Some("CLOSED") => return Err(reason(parts.get(2))),
            _ => {}
        }
    }
    // Połączenie i tak się kończy, więc błąd zamykania nic nie zmienia.
    let _ = socket.close(None);
    Ok(events)
}

/// Wysyła wpis i czeka, aż przekaźnik potwierdzi, że go przyjął.
pub fn publish(url: &str, event: &Event) -> Result<(), String> {
    let start = Instant::now();
    let mut socket = connect(url)?;
    send(&mut socket, &json!(["EVENT", event]))?;
    loop {
        let parts = receive(&mut socket, start)?;
        if parts.first() == Some(&json!("OK")) && parts.get(1) == Some(&json!(event.id)) {
            let _ = socket.close(None);
            return match parts.get(2) {
                Some(Value::Bool(true)) => Ok(()),
                _ => Err(reason(parts.get(3))),
            };
        }
    }
}

fn reason(value: Option<&Value>) -> String {
    let text = value.and_then(Value::as_str).unwrap_or_default();
    let text = modnet_catalog::text::clean(text);
    if text.is_empty() {
        "przekaźnik odmówił bez podania powodu".into()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_encrypted_relays() {
        assert_eq!(check_url("wss://nos.lol"), Ok(("nos.lol".into(), 443)));
        assert_eq!(
            check_url("ws://127.0.0.1:99/a"),
            Ok(("127.0.0.1".into(), 99))
        );
        for bad in [
            "ws://nos.lol",
            "https://nos.lol",
            "nos.lol",
            "",
            "wss://a@b.pl",
            "wss://",
        ] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
    }
}
