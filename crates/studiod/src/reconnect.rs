//! Reconnexion automatique de la diffusion (MAYA-115), sans GStreamer : la
//! politique (délais, abandon) et la détection d'une sortie bloquée sont des
//! calculs purs, testés ici ; le moteur ([`crate::engine`]) les applique.
//!
//! Principe : quand une diffusion **établie** tombe (erreur RTMP ou SRT, ou plus
//! aucune image ne passe), le moteur ne l'arrête pas. Il la passe en
//! « reconnexion », reconstruit le pipeline avec la même URL et les mêmes réglages
//! après un délai croissant, et la remet en service sans que le client ait à
//! relancer `StartStream`. Le direct garde son heure de début et ses compteurs.
//! Il n'abandonne (`OutputFailed`) qu'après [`ReconnectPolicy::give_up_after`]
//! sans réussir à se reconnecter.
//!
//! Une diffusion qui échoue dans ses premières secondes (URL fausse, serveur qui
//! refuse la connexion) n'est pas « établie » : elle échoue tout de suite avec
//! `OutputFailed`, comme avant, pour ne pas réessayer en boucle une erreur de saisie.

use std::time::Duration;

/// Réglages de la reconnexion de la diffusion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReconnectPolicy {
    /// Délai avant la première tentative.
    pub initial_delay: Duration,
    /// Délai maximal entre deux tentatives (le délai double à chaque échec).
    pub max_delay: Duration,
    /// Durée de coupure au-delà de laquelle on abandonne (`OutputFailed`).
    /// `Duration::ZERO` désactive la reconnexion.
    pub give_up_after: Duration,
    /// Durée de fonctionnement à partir de laquelle une diffusion est « établie ».
    /// Une diffusion qui tombe avant échoue sans reconnexion. Une diffusion
    /// reconnectée n'est confirmée (`OutputReconnected`) qu'après cette durée :
    /// `srtsink` et `rtmp2sink` démarrent sans attendre le serveur et ne signalent
    /// un refus qu'au bout de leur délai de connexion (3 à 5 s). Si elle retombe
    /// avant, c'est la même coupure qui continue (mêmes délais, même échéance).
    pub stable_after: Duration,
    /// Durée sans aucune image transmise (toutes perdues parce que la sortie ne
    /// suit plus) au-delà de laquelle la diffusion est considérée comme coupée.
    /// Cas typique : réseau perdu sans fermeture TCP, `rtmp2sink` ne signale rien.
    pub stall_after: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            initial_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
            give_up_after: Duration::from_secs(300),
            stable_after: Duration::from_secs(10),
            stall_after: Duration::from_secs(10),
        }
    }
}

impl ReconnectPolicy {
    /// Politique sans reconnexion : toute panne donne `OutputFailed`.
    pub fn disabled() -> Self {
        Self {
            give_up_after: Duration::ZERO,
            ..Self::default()
        }
    }

    pub fn enabled(&self) -> bool {
        !self.give_up_after.is_zero()
    }

    /// Délai avant la tentative `attempt` (1 = première) : 1 s, 2 s, 4 s… plafonné.
    pub fn delay(&self, attempt: u32) -> Duration {
        let shift = attempt.saturating_sub(1).min(16);
        self.initial_delay
            .saturating_mul(1u32 << shift)
            .min(self.max_delay)
            .max(Duration::from_millis(1))
    }

    /// Faut-il abandonner après `outage` de coupure ?
    pub fn should_give_up(&self, outage: Duration) -> bool {
        outage >= self.give_up_after
    }

    /// Une sortie qui fonctionne depuis `uptime` est-elle établie ?
    pub fn is_stable(&self, uptime: Duration) -> bool {
        uptime >= self.stable_after
    }

    /// Nombre d'images consécutives sans transmission à `fps` qui signale un blocage.
    pub fn stall_frames(&self, fps: u32) -> u64 {
        let frames = self.stall_after.as_secs_f64() * f64::from(fps.max(1));
        (frames.ceil() as u64).max(1)
    }
}

/// Que faire d'une diffusion qui vient de tomber.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnFailure {
    /// Arrêter et prévenir (`OutputFailed`).
    Fail,
    /// Nouvelle coupure : reconnecter, échéance d'abandon à partir de maintenant.
    Reconnect,
    /// Retombée juste après une reconnexion : on poursuit la coupure en cours.
    ContinueOutage,
}

/// Décide du sort d'une diffusion en panne.
///
/// - `uptime` : durée de fonctionnement depuis le dernier démarrage ou la dernière
///   reconnexion ;
/// - `in_outage` : la sortie a été reconnectée mais la reconnexion n'est pas encore
///   confirmée (elle n'a pas tenu [`ReconnectPolicy::stable_after`]).
pub fn on_failure(policy: &ReconnectPolicy, uptime: Duration, in_outage: bool) -> OnFailure {
    if !policy.enabled() {
        OnFailure::Fail
    } else if in_outage {
        OnFailure::ContinueOutage
    } else if policy.is_stable(uptime) {
        OnFailure::Reconnect
    } else {
        // Jamais établie : erreur de configuration plutôt que coupure réseau.
        OnFailure::Fail
    }
}

/// Compte les images consécutives perdues par une sortie, d'après son compteur
/// `dropped_frames` relevé après chaque image poussée.
#[derive(Debug, Clone, Copy, Default)]
pub struct StallDetector {
    last_dropped: u64,
    consecutive: u64,
}

impl StallDetector {
    /// Relève le compteur après une image ; renvoie le nombre d'images perdues
    /// d'affilée (0 si cette image est passée).
    pub fn observe(&mut self, dropped_total: u64) -> u64 {
        if dropped_total > self.last_dropped {
            self.consecutive += dropped_total - self.last_dropped;
        } else {
            self.consecutive = 0;
        }
        self.last_dropped = dropped_total;
        self.consecutive
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    #[test]
    fn delays_double_up_to_max() {
        let p = ReconnectPolicy::default();
        let got: Vec<u64> = (1..=8).map(|a| p.delay(a).as_secs()).collect();
        assert_eq!(got, vec![1, 2, 4, 8, 16, 30, 30, 30]);
        // Pas de débordement pour un très grand nombre de tentatives.
        assert_eq!(p.delay(u32::MAX), s(30));
        assert_eq!(p.delay(0), s(1));
    }

    #[test]
    fn give_up_and_disable() {
        let p = ReconnectPolicy::default();
        assert!(p.enabled());
        assert!(!p.should_give_up(s(299)));
        assert!(p.should_give_up(s(300)));
        let off = ReconnectPolicy::disabled();
        assert!(!off.enabled());
        assert_eq!(on_failure(&off, s(3600), false), OnFailure::Fail);
    }

    #[test]
    fn failure_decision() {
        let p = ReconnectPolicy::default();
        // Refus dès le démarrage : pas de boucle sur une URL fausse.
        assert_eq!(on_failure(&p, s(2), false), OnFailure::Fail);
        // Diffusion établie qui tombe : reconnexion.
        assert_eq!(on_failure(&p, s(60), false), OnFailure::Reconnect);
        // Reconnectée mais retombée tout de suite : même coupure.
        assert_eq!(on_failure(&p, s(1), true), OnFailure::ContinueOutage);
        // Reconnexion pas encore confirmée : toujours la même coupure.
        assert_eq!(on_failure(&p, s(60), true), OnFailure::ContinueOutage);
    }

    #[test]
    fn stall_frames_from_fps() {
        let p = ReconnectPolicy::default();
        assert_eq!(p.stall_frames(30), 300);
        assert_eq!(p.stall_frames(0), 10);
        let quick = ReconnectPolicy {
            stall_after: Duration::from_millis(10),
            ..p
        };
        assert_eq!(quick.stall_frames(30), 1);
    }

    #[test]
    fn stall_detector_counts_consecutive_drops() {
        let mut d = StallDetector::default();
        assert_eq!(d.observe(0), 0);
        assert_eq!(d.observe(1), 1);
        assert_eq!(d.observe(2), 2);
        assert_eq!(d.observe(2), 0, "une image est passée");
        assert_eq!(d.observe(5), 3);
    }
}
