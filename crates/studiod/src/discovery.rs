//! Découverte des apps de la suite sur le réseau local (MAYA-102).
//!
//! `studiod` s'annonce en mDNS / Bonjour sous [`suite_protocol::MDNS_SERVICE`]
//! (`_suitemedia._tcp.local.`) avec les champs TXT du protocole : `app`,
//! `version`, `protocol`, plus `name` (nom affiché) et `auth` (`1` si un jeton
//! est exigé). Nino, les apps mobiles et la télécommande trouvent ainsi le studio
//! sans qu'on saisisse son adresse. [`browse`] fait le chemin inverse : c'est ce
//! qu'utilise `studiod --discover`, et ce que n'importe quel client Rust peut
//! reprendre.
//!
//! Une adresse d'écoute de bouclage (`127.0.0.1`, réglage par défaut et cas de
//! l'app desktop) n'est joignable que depuis la machine elle-même : en mode
//! `auto`, on ne l'annonce pas sur le réseau.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use serde::Serialize;
use suite_protocol::{MDNS_SERVICE, PROTOCOL_VERSION};

/// Quand annoncer le studio en mDNS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MdnsMode {
    /// Seulement si l'API écoute au-delà du bouclage (`0.0.0.0`, adresse du réseau).
    #[default]
    Auto,
    /// Toujours, même sur une adresse de bouclage (tests, même machine).
    On,
    /// Jamais.
    Off,
}

impl std::str::FromStr for MdnsMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.to_ascii_lowercase().as_str() {
            "auto" => Ok(MdnsMode::Auto),
            "on" | "yes" | "true" => Ok(MdnsMode::On),
            "off" | "no" | "false" => Ok(MdnsMode::Off),
            other => Err(format!(
                "mode mDNS inconnu : {other} (attendu : auto, on ou off)"
            )),
        }
    }
}

/// Ce qu'une app annonce.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    /// Identifiant de l'app (`studio`).
    pub app: String,
    /// Version de l'app.
    pub version: String,
    /// Nom affiché, unique sur le réseau (« Maya Studio (mac-antoine) »).
    pub name: String,
    /// Un jeton est exigé à l'identification.
    pub auth: bool,
}

impl Announcement {
    /// Champs TXT du protocole, dans un ordre stable.
    pub fn txt(&self) -> BTreeMap<String, String> {
        BTreeMap::from([
            ("app".into(), self.app.clone()),
            ("version".into(), self.version.clone()),
            ("protocol".into(), PROTOCOL_VERSION.to_string()),
            ("name".into(), self.name.clone()),
            ("auth".into(), if self.auth { "1" } else { "0" }.into()),
        ])
    }
}

/// Nom affiché par défaut : « Maya Studio (<nom de la machine>) ».
pub fn default_name() -> String {
    let host = gethostname::gethostname().to_string_lossy().into_owned();
    let host = host.trim_end_matches(".local").trim();
    if host.is_empty() {
        "Maya Studio".into()
    } else {
        format!("Maya Studio ({host})")
    }
}

/// Nom d'hôte mDNS (`<nom>.local.`), réduit aux caractères admis.
fn mdns_host_name() -> String {
    let raw = gethostname::gethostname().to_string_lossy().into_owned();
    let label: String = raw
        .trim_end_matches(".local")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let label = label.trim_matches('-');
    format!(
        "{}.local.",
        if label.is_empty() {
            "maya-studio"
        } else {
            label
        }
    )
}

/// Adresses à annoncer pour une adresse d'écoute, ou `None` s'il ne faut rien annoncer.
/// Une liste vide veut dire « toutes les interfaces » (écoute sur `0.0.0.0` / `::`).
pub fn announce_plan(listen: SocketAddr, mode: MdnsMode) -> Option<Vec<IpAddr>> {
    let ip = listen.ip();
    match mode {
        MdnsMode::Off => None,
        MdnsMode::Auto if ip.is_loopback() => None,
        _ if ip.is_unspecified() => Some(Vec::new()),
        _ => Some(vec![ip]),
    }
}

/// Annonce en cours ; retirée du réseau à la destruction (`Drop`).
pub struct Announcer {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Announcer {
    /// Nom complet mDNS de l'instance (`Maya Studio (mac)._suitemedia._tcp.local.`).
    pub fn fullname(&self) -> &str {
        &self.fullname
    }
}

impl Drop for Announcer {
    fn drop(&mut self) {
        // Retrait explicite (paquet « goodbye ») pour que les clients oublient le studio
        // tout de suite, puis arrêt du démon. Attente courte : on ne bloque pas l'arrêt.
        if let Ok(rx) = self.daemon.unregister(&self.fullname) {
            let _ = rx.recv_timeout(Duration::from_millis(500));
        }
        if let Ok(rx) = self.daemon.shutdown() {
            let _ = rx.recv_timeout(Duration::from_millis(500));
        }
    }
}

/// Annonce l'app sur le réseau local. `Ok(None)` si le mode et l'adresse d'écoute
/// disent de ne rien annoncer.
pub fn announce(
    listen: SocketAddr,
    mode: MdnsMode,
    what: &Announcement,
) -> Result<Option<Announcer>, String> {
    let Some(addrs) = announce_plan(listen, mode) else {
        return Ok(None);
    };
    let daemon = ServiceDaemon::new().map_err(|e| format!("démon mDNS : {e}"))?;
    let host = mdns_host_name();
    let txt: Vec<(String, String)> = what.txt().into_iter().collect();
    let info = if addrs.is_empty() {
        ServiceInfo::new(
            MDNS_SERVICE,
            &what.name,
            &host,
            "",
            listen.port(),
            txt.as_slice(),
        )
        .map(|i| i.enable_addr_auto())
    } else {
        ServiceInfo::new(
            MDNS_SERVICE,
            &what.name,
            &host,
            addrs.as_slice(),
            listen.port(),
            txt.as_slice(),
        )
    }
    .map_err(|e| format!("annonce mDNS : {e}"))?;
    let fullname = info.get_fullname().to_string();
    daemon
        .register(info)
        .map_err(|e| format!("annonce mDNS : {e}"))?;
    Ok(Some(Announcer { daemon, fullname }))
}

/// Une app de la suite trouvée sur le réseau.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct DiscoveredApp {
    /// Nom affiché.
    pub name: String,
    pub app: String,
    pub version: String,
    pub protocol: u32,
    pub auth: bool,
    pub host: String,
    pub port: u16,
    /// Adresses IP, IPv4 d'abord.
    pub addresses: Vec<IpAddr>,
    /// URL WebSocket prête à l'emploi (première adresse IPv4, sinon IPv6).
    pub url: Option<String>,
}

/// URL WebSocket d'une adresse et d'un port.
pub fn ws_url(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("ws://{v4}:{port}"),
        IpAddr::V6(v6) => format!("ws://[{v6}]:{port}"),
    }
}

/// Cherche les apps de la suite pendant `timeout` et renvoie celles trouvées,
/// triées par nom. `app` restreint à un identifiant (`studio`, `nino`…).
pub fn browse(timeout: Duration, app: Option<&str>) -> Result<Vec<DiscoveredApp>, String> {
    let daemon = ServiceDaemon::new().map_err(|e| format!("démon mDNS : {e}"))?;
    let rx = daemon
        .browse(MDNS_SERVICE)
        .map_err(|e| format!("recherche mDNS : {e}"))?;
    let deadline = Instant::now() + timeout;
    let mut found: BTreeMap<String, DiscoveredApp> = BTreeMap::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        let Ok(event) = rx.recv_timeout(left) else {
            break;
        };
        match event {
            ServiceEvent::ServiceResolved(s) => {
                let prop = |k: &str| s.get_property_val_str(k).unwrap_or_default().to_string();
                let mut addresses: Vec<IpAddr> =
                    s.get_addresses().iter().map(|a| a.to_ip_addr()).collect();
                addresses.sort_by_key(|a| (a.is_ipv6(), *a));
                addresses.dedup();
                let instance = s
                    .fullname
                    .strip_suffix(&format!(".{MDNS_SERVICE}"))
                    .unwrap_or(&s.fullname);
                let name = match prop("name") {
                    n if n.is_empty() => mdns_sd::instance_name_unescaped(instance).to_string(),
                    n => n,
                };
                let entry = DiscoveredApp {
                    name,
                    app: prop("app"),
                    version: prop("version"),
                    protocol: prop("protocol").parse().unwrap_or(0),
                    auth: prop("auth") == "1",
                    host: s.host.clone(),
                    port: s.port,
                    url: addresses.first().map(|ip| ws_url(*ip, s.port)),
                    addresses,
                };
                if app.is_none_or(|a| a == entry.app) {
                    found.insert(s.fullname.clone(), entry);
                }
            }
            ServiceEvent::ServiceRemoved(_, fullname) => {
                found.remove(&fullname);
            }
            _ => {}
        }
    }
    let _ = daemon.stop_browse(MDNS_SERVICE);
    if let Ok(rx) = daemon.shutdown() {
        let _ = rx.recv_timeout(Duration::from_millis(500));
    }
    let mut apps: Vec<DiscoveredApp> = found.into_values().collect();
    apps.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(apps)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn addr(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    #[test]
    fn plan_follows_listen_address() {
        // Bouclage : rien en mode auto (l'app desktop), annonce forcée possible.
        assert_eq!(announce_plan(addr("127.0.0.1:4460"), MdnsMode::Auto), None);
        assert_eq!(
            announce_plan(addr("127.0.0.1:4460"), MdnsMode::On),
            Some(vec!["127.0.0.1".parse().unwrap()])
        );
        // Toutes les interfaces.
        assert_eq!(
            announce_plan(addr("0.0.0.0:4460"), MdnsMode::Auto),
            Some(vec![])
        );
        assert_eq!(
            announce_plan(addr("[::]:4460"), MdnsMode::Auto),
            Some(vec![])
        );
        // Adresse précise du réseau.
        assert_eq!(
            announce_plan(addr("192.168.1.20:4460"), MdnsMode::Auto),
            Some(vec!["192.168.1.20".parse().unwrap()])
        );
        assert_eq!(announce_plan(addr("0.0.0.0:4460"), MdnsMode::Off), None);
    }

    #[test]
    fn txt_records_follow_protocol() {
        let a = Announcement {
            app: "studio".into(),
            version: "0.1.0".into(),
            name: "Maya Studio (mac)".into(),
            auth: true,
        };
        let txt = a.txt();
        assert_eq!(txt["app"], "studio");
        assert_eq!(txt["version"], "0.1.0");
        assert_eq!(txt["protocol"], PROTOCOL_VERSION.to_string());
        assert_eq!(txt["name"], "Maya Studio (mac)");
        assert_eq!(txt["auth"], "1");
    }

    #[test]
    fn modes_and_urls() {
        assert_eq!("auto".parse::<MdnsMode>().unwrap(), MdnsMode::Auto);
        assert_eq!("OFF".parse::<MdnsMode>().unwrap(), MdnsMode::Off);
        assert!("peut-être".parse::<MdnsMode>().is_err());
        assert_eq!(
            ws_url("10.0.0.2".parse().unwrap(), 4460),
            "ws://10.0.0.2:4460"
        );
        assert_eq!(
            ws_url("fe80::1".parse().unwrap(), 4460),
            "ws://[fe80::1]:4460"
        );
        assert!(mdns_host_name().ends_with(".local."));
        assert!(default_name().starts_with("Maya Studio"));
    }
}
