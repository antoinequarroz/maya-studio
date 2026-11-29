//! « Visible sur le réseau » (`studio.network`) : un studio local ouvre une seconde
//! écoute sur le réseau à la demande d'un client local, avec le même jeton, et la
//! referme en coupant les clients distants.

use std::net::{IpAddr, TcpListener};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::Message;

type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

fn free_port(host: &str) -> u16 {
    TcpListener::bind((host, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

struct Studiod(Child);

impl Drop for Studiod {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn(port: u16, token: Option<&str>) -> Studiod {
    let dir = std::env::temp_dir().join(format!("studiod-net-{}-{port}", std::process::id()));
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_studiod"));
    cmd.args([
        "--listen",
        &format!("127.0.0.1:{port}"),
        "--name",
        &format!("Maya net {port}"),
    ])
    .arg("--recordings")
    .arg(&dir)
    .args(["--width", "64", "--height", "36", "--fps", "5"])
    .env_remove("STUDIO_TOKEN")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    if let Some(t) = token {
        cmd.env("STUDIO_TOKEN", t);
    }
    Studiod(cmd.spawn().expect("lancement de studiod"))
}

/// Première adresse IPv4 du poste hors bouclage (celle qu'un autre poste utiliserait).
fn lan_ip() -> Option<IpAddr> {
    studiod::network::local_addresses().into_iter().next()
}

async fn connect(url: &str, token: Option<&str>) -> Result<Ws, String> {
    let mut last = String::new();
    for _ in 0..50 {
        match tokio_tungstenite::connect_async(url).await {
            Ok((mut ws, _)) => {
                let _hello = ws.next().await;
                ws.send(Message::Text(
                    json!({ "op": "identify", "token": token, "name": "test" })
                        .to_string()
                        .into(),
                ))
                .await
                .map_err(|e| e.to_string())?;
                let reply = next_json(&mut ws).await.ok_or("pas de réponse")?;
                if reply["op"] != "identified" {
                    return Err(reply.to_string());
                }
                return Ok(ws);
            }
            Err(e) => last = e.to_string(),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(last)
}

async fn next_json(ws: &mut Ws) -> Option<Value> {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
            Ok(Some(Ok(Message::Text(t)))) => return serde_json::from_str(&t).ok(),
            Ok(Some(Ok(_))) => continue,
            _ => return None,
        }
    }
}

/// Envoie une requête et renvoie la réponse (les événements sont ignorés).
async fn request(ws: &mut Ws, request_type: &str, data: Value) -> Value {
    ws.send(Message::Text(
        json!({ "op": "request", "id": "1", "type": request_type, "data": data })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    loop {
        let msg = next_json(ws).await.expect("réponse attendue");
        if msg["op"] == "response" {
            return msg;
        }
    }
}

#[tokio::test]
async fn network_access_opens_and_closes() {
    let Some(ip) = lan_ip() else {
        panic!("aucune interface réseau hors bouclage pour le test");
    };
    let port = free_port("127.0.0.1");
    let _studio = spawn(port, Some("jeton-de-test"));
    let mut local = connect(&format!("ws://127.0.0.1:{port}"), Some("jeton-de-test"))
        .await
        .unwrap();

    let status = request(&mut local, "GetNetworkAccess", Value::Null).await;
    assert_eq!(status["ok"], true);
    assert_eq!(status["data"]["visible"], false);

    let net_port = free_port("0.0.0.0");
    let on = request(
        &mut local,
        "SetNetworkAccess",
        json!({ "visible": true, "port": net_port }),
    )
    .await;
    assert_eq!(on["ok"], true, "{on}");
    assert_eq!(on["data"]["visible"], true);
    assert_eq!(on["data"]["port"], net_port);
    let url = format!("ws://{ip}:{net_port}");
    assert!(
        on["data"]["urls"]
            .as_array()
            .unwrap()
            .iter()
            .any(|u| u == &json!(url)),
        "{on}"
    );

    // Un poste du réseau entre avec le jeton, pas sans.
    assert!(connect(&url, Some("mauvais")).await.is_err());
    let mut remote = connect(&url, Some("jeton-de-test")).await.unwrap();
    let ping = request(&mut remote, "Ping", Value::Null).await;
    assert_eq!(ping["data"]["pong"], true);
    // Il ne peut pas changer l'accès réseau.
    let denied = request(&mut remote, "SetNetworkAccess", json!({ "visible": false })).await;
    assert_eq!(denied["error"]["code"], "forbidden");

    // Fermeture : le client distant est coupé, plus personne n'entre.
    let off = request(&mut local, "SetNetworkAccess", json!({ "visible": false })).await;
    assert_eq!(off["data"]["visible"], false);
    // Il reçoit au plus l'événement NetworkAccessChanged, puis la connexion se ferme.
    let mut seen = 0;
    while let Some(msg) = next_json(&mut remote).await {
        assert_eq!(msg["op"], "event", "{msg}");
        seen += 1;
        assert!(seen < 5, "client distant toujours connecté");
    }
    assert!(tokio_tungstenite::connect_async(&url).await.is_err());
    // L'interface locale, elle, est toujours là.
    let ping = request(&mut local, "Ping", Value::Null).await;
    assert_eq!(ping["data"]["pong"], true);
}

#[tokio::test]
async fn network_access_requires_a_token() {
    let port = free_port("127.0.0.1");
    let _studio = spawn(port, None);
    let mut local = connect(&format!("ws://127.0.0.1:{port}"), None)
        .await
        .unwrap();
    let r = request(&mut local, "SetNetworkAccess", json!({ "visible": true })).await;
    assert_eq!(r["error"]["code"], "token_required");
}
