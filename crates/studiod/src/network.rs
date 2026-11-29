//! Accès réseau à la demande (`studio.network`) : « Visible sur le réseau ».
//!
//! L'app desktop lance le moteur sur 127.0.0.1 : rien n'est joignable depuis une
//! autre machine. Quand l'opérateur active « Visible sur le réseau »,
//! `SetNetworkAccess {visible: true}` ouvre une **seconde** écoute sur `0.0.0.0`
//! (port 4460 du protocole, ou un port libre s'il est pris), avec le même jeton, et
//! annonce le studio en mDNS ([`crate::discovery`]). La désactivation ferme cette
//! écoute, coupe les clients distants et retire l'annonce. L'écoute locale ne change
//! pas : l'interface reste connectée et les scènes sont conservées.
//!
//! Garde-fous :
//! - l'accès réseau exige un jeton (`token_required` sinon) : jamais de studio
//!   ouvert sans authentification sur le réseau ;
//! - seul un client connecté en local (adresse de bouclage) peut changer l'accès
//!   (`forbidden` sinon) : un client distant ne peut ni l'ouvrir ni le fermer.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;

use serde_json::{json, Value};
use tokio::net::TcpListener;
use tokio::sync::Mutex;

use crate::discovery::{self, Announcement, Announcer, MdnsMode};
use crate::engine::Engine;

/// Port réseau par défaut du studio (protocole Suite Media).
pub const DEFAULT_NETWORK_PORT: u16 = 4460;

/// Erreur renvoyée au client : (code, message).
pub type NetworkError = (String, String);

struct Exposed {
    port: u16,
    task: tokio::task::JoinHandle<()>,
    announcer: Option<Announcer>,
}

/// État de l'accès réseau, partagé par toutes les connexions du serveur.
pub struct NetworkAccess {
    engine: Arc<Engine>,
    token: Option<String>,
    mdns: MdnsMode,
    announcement: Announcement,
    /// L'écoute principale est déjà ouverte au réseau (`--listen 0.0.0.0:…`) :
    /// l'accès réseau est alors permanent et ne se règle pas.
    fixed_port: Option<u16>,
    state: Mutex<Option<Exposed>>,
}

/// Adresses IP du poste joignables depuis le réseau local (IPv4, hors bouclage).
pub fn local_addresses() -> Vec<IpAddr> {
    let mut ips: Vec<IpAddr> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter(|i| !i.is_loopback())
        .map(|i| i.ip())
        .filter(|ip| ip.is_ipv4())
        .collect();
    ips.sort();
    ips.dedup();
    ips
}

/// Données de `GetNetworkAccess` / `SetNetworkAccess` / `NetworkAccessChanged`.
pub fn status_payload(
    visible: bool,
    port: Option<u16>,
    announced: bool,
    fixed: bool,
    name: &str,
    ips: &[IpAddr],
) -> Value {
    let urls: Vec<String> = match port {
        Some(p) if visible => ips.iter().map(|ip| discovery::ws_url(*ip, p)).collect(),
        _ => Vec::new(),
    };
    let mut v = json!({
        "visible": visible,
        "announced": announced,
        "fixed": fixed,
        "name": name,
        "token_required": true,
        "urls": urls,
    });
    if let (true, Some(p)) = (visible, port) {
        v["port"] = json!(p);
    }
    v
}

impl NetworkAccess {
    pub fn new(
        engine: Arc<Engine>,
        token: Option<String>,
        mdns: MdnsMode,
        announcement: Announcement,
        main_listen: Option<SocketAddr>,
    ) -> Arc<Self> {
        let fixed_port = main_listen
            .filter(|a| !a.ip().is_loopback())
            .map(|a| a.port());
        Arc::new(Self {
            engine,
            token,
            mdns,
            announcement,
            fixed_port,
            state: Mutex::new(None),
        })
    }

    pub async fn status(&self) -> Value {
        let state = self.state.lock().await;
        self.payload(&state)
    }

    fn payload(&self, state: &Option<Exposed>) -> Value {
        let ips = local_addresses();
        if let Some(port) = self.fixed_port {
            return status_payload(
                true,
                Some(port),
                self.mdns != MdnsMode::Off,
                true,
                &self.announcement.name,
                &ips,
            );
        }
        match state {
            Some(e) => status_payload(
                true,
                Some(e.port),
                e.announcer.is_some(),
                false,
                &self.announcement.name,
                &ips,
            ),
            None => status_payload(false, None, false, false, &self.announcement.name, &ips),
        }
    }

    /// Ouvre ou ferme l'accès réseau. `from_local` : la demande vient d'un client
    /// connecté en local. `port` : port souhaité (4460 par défaut).
    ///
    /// Future en boîte : le serveur qui traite cette requête est lui-même lancé par
    /// `open` (récursion asynchrone), le type doit donc être nommé.
    pub fn set(
        self: &Arc<Self>,
        visible: bool,
        port: Option<u16>,
        from_local: bool,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, NetworkError>> + Send + '_>>
    {
        Box::pin(self.set_inner(visible, port, from_local))
    }

    async fn set_inner(
        self: &Arc<Self>,
        visible: bool,
        port: Option<u16>,
        from_local: bool,
    ) -> Result<Value, NetworkError> {
        if !from_local {
            return Err((
                "forbidden".into(),
                "seul un client local peut changer l'accès réseau du studio".into(),
            ));
        }
        if self.fixed_port.is_some() {
            return Err((
                "network_fixed".into(),
                "le studio écoute déjà sur le réseau (--listen) : accès permanent".into(),
            ));
        }
        let mut state = self.state.lock().await;
        let changed = match (visible, state.is_some()) {
            (true, false) => {
                if self.token.is_none() {
                    return Err((
                        "token_required".into(),
                        "un jeton est exigé pour ouvrir le studio au réseau".into(),
                    ));
                }
                *state = Some(self.open(port).await?);
                true
            }
            (false, true) => {
                if let Some(e) = state.take() {
                    // Arrêter la tâche d'écoute coupe aussi les clients distants (JoinSet).
                    e.task.abort();
                    drop(e.announcer);
                }
                tracing::info!("accès réseau fermé");
                true
            }
            _ => false,
        };
        let payload = self.payload(&state);
        drop(state);
        if changed {
            self.engine.emit("NetworkAccessChanged", payload.clone());
        }
        Ok(payload)
    }

    async fn open(self: &Arc<Self>, port: Option<u16>) -> Result<Exposed, NetworkError> {
        let wanted = port.unwrap_or(DEFAULT_NETWORK_PORT);
        let bind =
            |p: u16| TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), p));
        let listener = match bind(wanted).await {
            Ok(l) => l,
            // Port par défaut pris (autre studio, Nino…) : un port libre fait l'affaire,
            // les clients le trouvent par mDNS.
            Err(_) if port.is_none() => bind(0).await.map_err(io_err)?,
            Err(e) => return Err(io_err(e)),
        };
        let addr = listener.local_addr().map_err(io_err)?;
        let announcer = if self.mdns == MdnsMode::Off {
            None
        } else {
            match discovery::announce(addr, MdnsMode::On, &self.announcement) {
                Ok(a) => a,
                Err(e) => {
                    tracing::warn!(error = %e, "annonce mDNS impossible");
                    None
                }
            }
        };
        let engine = Arc::clone(&self.engine);
        let token = self.token.clone();
        let network = Arc::clone(self);
        let task = tokio::spawn(async move {
            if let Err(e) = crate::server::serve_listener(engine, listener, token, network).await {
                tracing::warn!(error = %e, "écoute réseau arrêtée");
            }
        });
        tracing::info!(port = addr.port(), "accès réseau ouvert");
        Ok(Exposed {
            port: addr.port(),
            task,
            announcer,
        })
    }

    /// Ferme l'accès réseau (arrêt du moteur).
    pub async fn close(&self) {
        if let Some(e) = self.state.lock().await.take() {
            e.task.abort();
            drop(e.announcer);
        }
    }
}

fn io_err(e: std::io::Error) -> NetworkError {
    (
        "network_error".into(),
        format!("ouverture de l'accès réseau impossible : {e}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_lists_urls_only_when_visible() {
        let ips: Vec<IpAddr> = vec!["192.168.1.20".parse().unwrap()];
        let off = status_payload(false, None, false, false, "Maya", &ips);
        assert_eq!(off["visible"], false);
        assert_eq!(off["urls"], json!([]));
        assert!(off.get("port").is_none());
        let on = status_payload(true, Some(4460), true, false, "Maya", &ips);
        assert_eq!(on["urls"], json!(["ws://192.168.1.20:4460"]));
        assert_eq!(on["port"], 4460);
        assert_eq!(on["token_required"], true);
    }

    #[test]
    fn local_addresses_skip_loopback() {
        assert!(local_addresses().iter().all(|ip| !ip.is_loopback()));
    }
}
