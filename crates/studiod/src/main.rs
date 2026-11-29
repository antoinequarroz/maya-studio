//! `studiod` : moteur du studio, sans interface, piloté par l'API WebSocket.

use clap::Parser;
use studio_core::{Canvas, SourceKind, Studio, Transform};
use studiod::discovery::{self, MdnsMode};
use studiod::engine::{self, OutputConfig};
use studiod::network::NetworkAccess;
use studiod::outputs::{
    Backend, EncoderChoice, DEFAULT_RECORD_BITRATE_KBPS, DEFAULT_STREAM_BITRATE_KBPS,
};
use studiod::reconnect::ReconnectPolicy;
use studiod::server;

#[derive(Parser)]
#[command(
    name = "studiod",
    version,
    about = "Moteur de Maya Studio, piloté en WebSocket"
)]
struct Args {
    /// Adresse d'écoute de l'API WebSocket.
    #[arg(long, default_value = "127.0.0.1:4460")]
    listen: String,
    /// Jeton exigé à l'identification (aussi via STUDIO_TOKEN).
    #[arg(long, env = "STUDIO_TOKEN")]
    token: Option<String>,
    /// Dossier des enregistrements.
    #[arg(long, default_value = "recordings")]
    recordings: std::path::PathBuf,
    #[arg(long, default_value_t = 1280)]
    width: u32,
    #[arg(long, default_value_t = 720)]
    height: u32,
    #[arg(long, default_value_t = 30)]
    fps: u32,
    /// Backend des sorties : `gstreamer` (in-process, par défaut) ou `ffmpeg`
    /// (processus externe avec libx264, GPL, développement seulement).
    #[arg(long, default_value = "gstreamer")]
    output_backend: Backend,
    /// Encodeur H.264 : `auto` (matériel si présent, sinon openh264enc) ou un nom
    /// d'élément GStreamer (`nvh264enc`, `vtenc_h264_hw`…). `x264enc` (GPL) uniquement ici.
    #[arg(long, default_value = "auto")]
    encoder: EncoderChoice,
    /// Débit vidéo de l'enregistrement, en kbit/s.
    #[arg(long, default_value_t = DEFAULT_RECORD_BITRATE_KBPS)]
    record_bitrate: u32,
    /// Débit vidéo de la diffusion, en kbit/s.
    #[arg(long, default_value_t = DEFAULT_STREAM_BITRATE_KBPS)]
    stream_bitrate: u32,
    /// Durée maximale de reconnexion d'une diffusion coupée, en secondes, avant
    /// d'abandonner (OutputFailed). 0 désactive la reconnexion automatique.
    #[arg(long, default_value_t = 300)]
    stream_reconnect_timeout: u64,
    /// S'arrêter quand l'entrée standard se ferme. À utiliser quand studiod est lancé
    /// par une autre app (sidecar) qui garde le côté écriture du tube : si cette app
    /// meurt, même brutalement, le système ferme le tube et le moteur s'arrête aussi.
    #[arg(long)]
    exit_on_stdin_eof: bool,
    /// Annonce mDNS / Bonjour `_suitemedia._tcp` pour que Nino et les autres apps
    /// trouvent le studio : `auto` (si l'écoute dépasse 127.0.0.1), `on` ou `off`.
    #[arg(long, default_value = "auto")]
    mdns: MdnsMode,
    /// Nom affiché sur le réseau (par défaut « Maya Studio (<nom de la machine>) »).
    #[arg(long)]
    name: Option<String>,
    /// Chercher les apps de la suite sur le réseau pendant N secondes (3 par défaut),
    /// afficher ce qui est trouvé (une ligne JSON par app) et quitter.
    #[arg(long, value_name = "SECONDES", num_args = 0..=1, default_missing_value = "3")]
    discover: Option<u64>,
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();

    if let Some(secs) = args.discover {
        let apps = tokio::task::spawn_blocking(move || {
            discovery::browse(std::time::Duration::from_secs(secs.max(1)), None)
        })
        .await
        .map_err(std::io::Error::other)?
        .map_err(std::io::Error::other)?;
        for app in &apps {
            println!("{}", serde_json::to_string(app).expect("JSON"));
        }
        if apps.is_empty() {
            eprintln!("aucune app de la suite trouvée en {} s", secs.max(1));
        }
        return Ok(());
    }

    let canvas = Canvas {
        width: args.width,
        height: args.height,
        fps: args.fps,
    };
    let mut studio = Studio::new(canvas);
    // Scène de démarrage : une mire, pour voir tout de suite que la sortie vit.
    studio
        .add_source(
            "Scène 1",
            "Mire",
            SourceKind::TestPattern,
            Some(Transform::full(canvas)),
        )
        .expect("scène par défaut");

    let output_config = OutputConfig {
        backend: args.output_backend,
        encoder: args.encoder,
        record_bitrate_kbps: args.record_bitrate,
        stream_bitrate_kbps: args.stream_bitrate,
        reconnect: ReconnectPolicy {
            give_up_after: std::time::Duration::from_secs(args.stream_reconnect_timeout),
            ..ReconnectPolicy::default()
        },
    };
    check_backend(&output_config)?;

    let engine = engine::Engine::new(studio, args.recordings, output_config);
    engine.spawn_render_loop();
    // Avec --exit-on-stdin-eof, la fermeture de l'entrée standard (app parente partie)
    // suit le même chemin d'arrêt propre qu'un signal.
    let parent_gone = async {
        if args.exit_on_stdin_eof {
            watch_parent().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    let listener = tokio::net::TcpListener::bind(&args.listen).await?;
    let what = discovery::Announcement {
        app: "studio".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        name: args.name.clone().unwrap_or_else(discovery::default_name),
        auth: args.token.is_some(),
    };
    let main_addr = listener.local_addr().ok();
    // Annonce sur le réseau une fois le port pris ; retirée à l'arrêt (drop).
    let _announcer = match main_addr.map(|addr| discovery::announce(addr, args.mdns, &what)) {
        Some(Ok(Some(a))) => {
            tracing::info!(name = %what.name, service = %a.fullname(), "studio annoncé en mDNS");
            Some(a)
        }
        Some(Ok(None)) => {
            tracing::info!(
                "pas d'annonce mDNS (écoute locale seulement ; SetNetworkAccess ou --listen 0.0.0.0:4460 pour le réseau)"
            );
            None
        }
        Some(Err(e)) => {
            // Pas bloquant : on se connecte toujours en saisissant l'adresse.
            tracing::warn!(error = %e, "annonce mDNS impossible");
            None
        }
        None => None,
    };
    // « Visible sur le réseau » à la demande (studio.network), même jeton.
    let network = NetworkAccess::new(
        std::sync::Arc::clone(&engine),
        args.token.clone(),
        args.mdns,
        what,
        main_addr,
    );
    let result = tokio::select! {
        r = server::serve_listener(std::sync::Arc::clone(&engine), listener, args.token, std::sync::Arc::clone(&network)) => r,
        signal = shutdown_signal() => {
            tracing::info!(%signal, "arrêt demandé, finalisation des sorties");
            Ok(())
        }
        _ = parent_gone => {
            tracing::info!("entrée standard fermée (app parente fermée ou partie) : arrêt du moteur");
            Ok(())
        }
    };
    // Plus de clients distants ni d'annonce pendant l'arrêt.
    network.close().await;
    // Sans cela, un MP4 non fragmenté en cours resterait illisible (atome moov absent).
    let stopped = tokio::task::spawn_blocking(move || {
        let stopped = engine.shutdown_outputs();
        engine.shutdown_captures();
        stopped
    })
    .await
    .unwrap_or_default();
    for data in &stopped {
        tracing::info!(
            output = %data["output"],
            finalized = %data["finalized"],
            "sortie arrêtée à la fermeture"
        );
    }
    result
}

/// Attend SIGINT (Ctrl-C) ou, sous Unix, SIGTERM ; renvoie le nom du signal reçu.
async fn shutdown_signal() -> &'static str {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::error!(error = %e, "écoute de Ctrl-C impossible");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => tokio::select! {
                _ = ctrl_c => "SIGINT",
                _ = term.recv() => "SIGTERM",
            },
            Err(e) => {
                tracing::error!(error = %e, "écoute de SIGTERM impossible");
                ctrl_c.await;
                "SIGINT"
            }
        }
    }
    #[cfg(not(unix))]
    {
        ctrl_c.await;
        "Ctrl-C"
    }
}

/// Vérifie dès le lancement que le backend et l'encodeur demandés sont utilisables.
fn check_backend(cfg: &OutputConfig) -> std::io::Result<()> {
    match cfg.backend {
        Backend::Ffmpeg => {
            tracing::warn!(
                "backend de sortie ffmpeg (provisoire, libx264 sous GPL) : développement seulement"
            );
            Ok(())
        }
        #[cfg(feature = "gstreamer")]
        Backend::Gstreamer => {
            gstreamer::init().map_err(|e| {
                std::io::Error::other(format!("initialisation de GStreamer impossible : {e}"))
            })?;
            match studiod::encoders::select(&cfg.encoder) {
                Ok(name) => tracing::info!(
                    encoder = %name,
                    hardware = studiod::encoders::is_hardware(&name),
                    "backend de sortie GStreamer"
                ),
                // Pas fatal : l'erreur sera renvoyée au démarrage d'une sortie.
                Err(e) => tracing::error!(error = %e, "aucun encodeur H.264 utilisable"),
            }
            Ok(())
        }
        #[cfg(not(feature = "gstreamer"))]
        Backend::Gstreamer => Err(std::io::Error::other(
            "studiod a été compilé sans la fonctionnalité « gstreamer » : utilise --output-backend ffmpeg",
        )),
    }
}

/// Attend la fin de l'entrée standard, lue dans un thread dédié (la lecture de stdin
/// est bloquante). Le chemin d'arrêt propre (sorties finalisées, captures arrêtées) est
/// ensuite celui de `main`, comme pour SIGINT / SIGTERM.
async fn watch_parent() {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name("parent-watch".into())
        .spawn(move || {
            // On lit et on jette : seul compte le moment où le tube se ferme.
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            let _ = tx.send(());
        });
    match spawned {
        Ok(_) => {
            let _ = rx.await;
        }
        Err(e) => {
            tracing::error!(error = %e, "surveillance de l'app parente impossible");
            std::future::pending::<()>().await;
        }
    }
}
