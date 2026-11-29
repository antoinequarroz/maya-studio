//! Découverte mDNS (MAYA-102) : un vrai `studiod` qui écoute sur le réseau
//! s'annonce, et `studiod --discover` (le même code que celui qu'utiliseront les
//! clients Rust) le trouve avec ses champs TXT ; rien n'est annoncé en `--mdns off`
//! ni sur une écoute de bouclage.

use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde_json::Value;

fn free_port() -> u16 {
    TcpListener::bind("0.0.0.0:0")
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

fn spawn(port: u16, name: &str, extra: &[&str]) -> Studiod {
    let dir = std::env::temp_dir().join(format!("studiod-mdns-{}-{port}", std::process::id()));
    let child = Command::new(env!("CARGO_BIN_EXE_studiod"))
        .args(["--listen", &format!("0.0.0.0:{port}"), "--name", name])
        .args(extra)
        .arg("--recordings")
        .arg(&dir)
        .args(["--width", "64", "--height", "36", "--fps", "5"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("lancement de studiod");
    Studiod(child)
}

/// Apps trouvées par `studiod --discover`.
fn discover(secs: u64) -> Vec<Value> {
    let out = Command::new(env!("CARGO_BIN_EXE_studiod"))
        .args(["--discover", &secs.to_string()])
        .output()
        .expect("studiod --discover");
    assert!(out.status.success(), "--discover a échoué");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).expect("une ligne JSON par app"))
        .collect()
}

fn find<'a>(apps: &'a [Value], name: &str) -> Option<&'a Value> {
    apps.iter().find(|a| a["name"] == name)
}

#[test]
fn studio_is_discovered_with_its_txt_fields() {
    let port = free_port();
    let name = format!("Maya Studio test {port}");
    let studio = spawn(port, &name, &["--token", "secret-de-test"]);
    std::thread::sleep(Duration::from_millis(800));

    let apps = discover(3);
    let me = find(&apps, &name).unwrap_or_else(|| panic!("{name} absent de {apps:?}"));
    assert_eq!(me["app"], "studio");
    assert_eq!(me["protocol"], 1);
    assert_eq!(me["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(me["auth"], true);
    assert_eq!(me["port"], port);
    let url = me["url"].as_str().expect("URL WebSocket");
    assert!(
        url.starts_with("ws://") && url.ends_with(&format!(":{port}")),
        "{url}"
    );
    // Le jeton n'est jamais annoncé.
    assert!(!serde_json::to_string(me)
        .unwrap()
        .contains("secret-de-test"));

    drop(studio);
    let port = free_port();
    let quiet = format!("Maya Studio muet {port}");
    let _off = spawn(port, &quiet, &["--mdns", "off"]);
    std::thread::sleep(Duration::from_millis(800));
    assert!(
        find(&discover(2), &quiet).is_none(),
        "--mdns off ne doit rien annoncer"
    );
}

#[test]
fn loopback_is_not_announced_by_default() {
    let port = free_port();
    let name = format!("Maya Studio local {port}");
    let dir = std::env::temp_dir().join(format!("studiod-mdns-lo-{port}"));
    let _studio = Studiod(
        Command::new(env!("CARGO_BIN_EXE_studiod"))
            .args(["--listen", &format!("127.0.0.1:{port}"), "--name", &name])
            .arg("--recordings")
            .arg(&dir)
            .args(["--width", "64", "--height", "36", "--fps", "5"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("lancement de studiod"),
    );
    std::thread::sleep(Duration::from_millis(800));
    assert!(find(&discover(2), &name).is_none());
}
