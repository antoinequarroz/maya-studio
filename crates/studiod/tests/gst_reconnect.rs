//! Reconnexion automatique de la diffusion (MAYA-115), avec un vrai récepteur SRT
//! (`gst-launch-1.0 srtsrc mode=listener`) qu'on coupe puis relance.
#![cfg(feature = "gstreamer")]

use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use studio_core::{Canvas, SourceKind, Studio, Transform};
use studiod::engine::{Engine, OutputConfig};
use studiod::outputs::EncoderChoice;
use studiod::reconnect::ReconnectPolicy;
use suite_protocol::ServerMessage;
use tokio::sync::broadcast::Receiver;

fn gst_launch() -> &'static str {
    if cfg!(windows) {
        "gst-launch-1.0.exe"
    } else {
        "gst-launch-1.0"
    }
}

/// Récepteur SRT qui jette ce qu'il reçoit. Tué à la fin du test.
struct Listener(Child);

impl Listener {
    fn start(port: u16) -> Self {
        let child = Command::new(gst_launch())
            .args([
                "-q",
                "srtsrc",
                &format!("uri=srt://127.0.0.1:{port}?mode=listener"),
                "!",
                "fakesink",
                "sync=false",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("gst-launch-1.0 introuvable");
        // Laisse le temps au récepteur d'ouvrir son port.
        std::thread::sleep(Duration::from_millis(500));
        Listener(child)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_udp_port() -> u16 {
    std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn engine(policy: ReconnectPolicy) -> Arc<Engine> {
    let canvas = Canvas {
        width: 320,
        height: 240,
        fps: 30,
    };
    let mut studio = Studio::new(canvas);
    studio
        .add_source(
            "Scène 1",
            "Mire",
            SourceKind::TestPattern,
            Some(Transform::full(canvas)),
        )
        .unwrap();
    let config = OutputConfig {
        encoder: EncoderChoice::Named(studiod::encoders::test_encoder().into()),
        reconnect: policy,
        ..OutputConfig::default()
    };
    let engine = Engine::new(studio, std::env::temp_dir(), config);
    engine.spawn_render_loop();
    engine
}

fn quick_policy() -> ReconnectPolicy {
    ReconnectPolicy {
        initial_delay: Duration::from_millis(200),
        max_delay: Duration::from_millis(800),
        give_up_after: Duration::from_secs(60),
        // Au-delà du délai de connexion de srtsink (3 s), comme en production.
        stable_after: Duration::from_secs(4),
        stall_after: Duration::from_secs(10),
    }
}

/// Attend un événement de sortie `wanted` ; échoue sur `OutputFailed` imprévu.
fn wait_event(events: &mut Receiver<ServerMessage>, wanted: &str, timeout: Duration) -> Value {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(ServerMessage::Event {
                event_type, data, ..
            }) => {
                if event_type == wanted {
                    return data;
                }
                if event_type == "OutputFailed" && wanted != "OutputFailed" {
                    panic!("OutputFailed inattendu : {data}");
                }
            }
            Ok(_) => {}
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    panic!("{wanted} non reçu en {} s", timeout.as_secs());
}

fn status(engine: &Engine) -> Value {
    studiod::api::handle(engine, "GetOutputStatus", Value::Null).unwrap()["stream"].clone()
}

#[test]
fn stream_reconnects_after_receiver_restart() {
    let port = free_udp_port();
    let mut listener = Some(Listener::start(port));
    let engine = engine(quick_policy());
    let mut events = engine.subscribe();
    let url = format!("srt://127.0.0.1:{port}");
    studiod::api::handle(&engine, "StartStream", json!({ "url": url })).unwrap();

    // Diffusion établie (au-delà de stable_after), puis coupure du récepteur.
    std::thread::sleep(Duration::from_secs(5));
    assert_eq!(status(&engine)["reconnecting"], false);
    drop(listener.take());

    let rec = wait_event(&mut events, "OutputReconnecting", Duration::from_secs(30));
    assert_eq!(rec["output"], "stream");
    assert_eq!(rec["attempt"], 1);
    assert!(rec["retry_in_ms"].as_u64().unwrap() > 0);
    let s = status(&engine);
    assert_eq!(
        s["active"], true,
        "le direct continue pendant la reconnexion"
    );
    assert_eq!(s["reconnecting"], true);
    // Pas de second démarrage possible pendant la reconnexion.
    let again = studiod::api::handle(&engine, "StartStream", json!({ "url": url }));
    assert!(again.is_err());

    // Le récepteur revient : la diffusion repart toute seule.
    let _listener = Listener::start(port);
    let back = wait_event(&mut events, "OutputReconnected", Duration::from_secs(30));
    assert_eq!(back["output"], "stream");
    assert_eq!(back["reconnects"], 1);
    assert!(back["attempt"].as_u64().unwrap() >= 1);

    // Les images repartent et le direct garde son heure de début.
    let before = status(&engine)["frames"].as_u64().unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let s = status(&engine);
    assert_eq!(s["active"], true);
    assert_eq!(s["reconnecting"], false);
    assert_eq!(s["reconnects"], 1);
    assert!(s["frames"].as_u64().unwrap() > before);
    assert!(s["duration_s"].as_f64().unwrap() > 9.0);

    let stopped = studiod::api::handle(&engine, "StopStream", Value::Null).unwrap();
    assert_eq!(stopped["reconnects"], 1);
}

#[test]
fn stop_during_reconnection_and_give_up() {
    // Abandon rapide : le récepteur ne revient jamais.
    let policy = ReconnectPolicy {
        give_up_after: Duration::from_secs(3),
        ..quick_policy()
    };
    let port = free_udp_port();
    let listener = Listener::start(port);
    let engine = engine(policy);
    let mut events = engine.subscribe();
    let url = format!("srt://127.0.0.1:{port}");
    studiod::api::handle(&engine, "StartStream", json!({ "url": url })).unwrap();
    std::thread::sleep(Duration::from_secs(5));
    drop(listener);

    wait_event(&mut events, "OutputReconnecting", Duration::from_secs(30));
    let failed = wait_event(&mut events, "OutputFailed", Duration::from_secs(30));
    assert_eq!(failed["output"], "stream");
    assert!(failed["attempts"].as_u64().unwrap() >= 1);
    assert_eq!(status(&engine)["active"], false);

    // Arrêt demandé par le client pendant une reconnexion.
    let listener = Listener::start(port);
    studiod::api::handle(&engine, "StartStream", json!({ "url": url })).unwrap();
    std::thread::sleep(Duration::from_secs(5));
    drop(listener);
    wait_event(&mut events, "OutputReconnecting", Duration::from_secs(30));
    let stopped = studiod::api::handle(&engine, "StopStream", Value::Null).unwrap();
    assert_eq!(stopped["reconnecting"], true);
    assert_eq!(status(&engine)["active"], false);
    // Plus aucune tentative ensuite.
    std::thread::sleep(Duration::from_secs(2));
    while let Ok(msg) = events.try_recv() {
        if let ServerMessage::Event { event_type, .. } = msg {
            assert_ne!(event_type, "OutputReconnected");
        }
    }
}

#[test]
fn reconnect_can_be_disabled_per_stream() {
    let port = free_udp_port();
    let listener = Listener::start(port);
    let engine = engine(quick_policy());
    let mut events = engine.subscribe();
    let url = format!("srt://127.0.0.1:{port}");
    studiod::api::handle(
        &engine,
        "StartStream",
        json!({ "url": url, "reconnect": false }),
    )
    .unwrap();
    std::thread::sleep(Duration::from_secs(5));
    drop(listener);
    let failed = wait_event(&mut events, "OutputFailed", Duration::from_secs(30));
    assert_eq!(failed["output"], "stream");
}
