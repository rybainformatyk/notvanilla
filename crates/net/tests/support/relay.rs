//! Udawany przekaźnik Nostr, wspólny dla testów sieci i okna.

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use modnet_net::Event;
use serde_json::{Value, json};
use tungstenite::{Message, accept};

/// Najprostszy przekaźnik Nostr: pamięta wpisy i odpowiada na filtry.
pub struct Relay {
    pub url: String,
    pub events: Arc<Mutex<Vec<Event>>>,
}

impl Relay {
    pub fn start(accepts: bool) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let events: Arc<Mutex<Vec<Event>>> = Arc::default();
        let shared = events.clone();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let events = shared.clone();
                thread::spawn(move || serve(stream, &events, accepts));
            }
        });
        Self { url, events }
    }
}

fn serve(stream: TcpStream, events: &Mutex<Vec<Event>>, accepts: bool) {
    let Ok(mut socket) = accept(stream) else {
        return;
    };
    while let Ok(message) = socket.read() {
        let Message::Text(text) = message else {
            continue;
        };
        let message: Vec<Value> = serde_json::from_str(text.as_str()).unwrap();
        let mut reply = |value: Value| socket.send(Message::text(value.to_string())).unwrap();
        match message[0].as_str().unwrap() {
            "EVENT" => {
                let event: Event = serde_json::from_value(message[1].clone()).unwrap();
                reply(json!(["OK", event.id, accepts, "blocked: odmowa"]));
                if accepts {
                    events.lock().unwrap().push(event);
                }
            }
            "REQ" => {
                for event in events.lock().unwrap().iter() {
                    if message[2..].iter().any(|filter| matches(filter, event)) {
                        reply(json!(["EVENT", message[1], event]));
                    }
                }
                reply(json!(["EOSE", message[1]]));
            }
            _ => {}
        }
    }
}

fn matches(filter: &Value, event: &Event) -> bool {
    let has = |list: &Value, value: &Value| list.as_array().unwrap().contains(value);
    let tagged = |name: &str| {
        filter.get(format!("#{name}")).is_none_or(|wanted| {
            let mut values = event.tags_named(name).map(|tag| json!(tag[0]));
            values.any(|value| has(wanted, &value))
        })
    };
    has(&filter["kinds"], &json!(event.kind)) && tagged("t") && tagged("e")
}
