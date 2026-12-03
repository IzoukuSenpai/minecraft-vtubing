//! Cadence et machine a etats du flux (logique pure, sans COM ni horloge
//! globale : l'instant courant est toujours passe en argument).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Nombre maximal de demandes d'image en attente. Un consommateur qui en
/// envoie davantage voit le surplus ignore (jamais de croissance non bornee).
pub(crate) const MAX_PENDING: usize = 8;
/// Periode d'une image a 30 fps.
pub(crate) const FRAME_PERIOD: Duration = Duration::from_micros(33_333);
/// Retard a partir duquel la cadence est recalee sur l'instant courant au lieu
/// de rattraper les images manquees (thread suspendu, machine en veille).
const RESYNC_AFTER: Duration = Duration::from_millis(200);

/// File bornee de jetons `RequestSample` et prochain instant de service.
pub(crate) struct Pacer<T> {
    pending: VecDeque<T>,
    period: Duration,
    next: Option<Instant>,
}

impl<T> Pacer<T> {
    pub(crate) fn new(period: Duration) -> Self {
        Self {
            pending: VecDeque::with_capacity(MAX_PENDING),
            period,
            next: None,
        }
    }

    /// Ajoute une demande. `false` si la file est pleine (demande ignoree).
    pub(crate) fn push(&mut self, token: T) -> bool {
        if self.pending.len() >= MAX_PENDING {
            return false;
        }
        self.pending.push_back(token);
        true
    }

    /// A chaque periode ecoulee, rend au plus une demande (la plus ancienne).
    /// `None` si la periode n'est pas ecoulee ou si aucune demande n'attend.
    pub(crate) fn due(&mut self, now: Instant) -> Option<T> {
        let next = *self.next.get_or_insert(now);
        if now < next {
            return None;
        }
        let late = now.saturating_duration_since(next);
        self.next = Some(if late > RESYNC_AFTER {
            now + self.period
        } else {
            next + self.period
        });
        self.pending.pop_front()
    }

    /// Duree a attendre avant le prochain appel utile de `due` (jamais plus
    /// d'une periode : l'arret du thread reste rapide).
    pub(crate) fn wait(&self, now: Instant) -> Duration {
        match self.next {
            Some(next) => next.saturating_duration_since(now).min(self.period),
            None => Duration::ZERO,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.pending.clear();
        self.next = None;
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.pending.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamState {
    Stopped,
    Started,
    Shutdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Transition {
    /// L'etat a change : l'appelant fait le travail associe.
    Changed,
    /// Deja dans l'etat demande : rien a faire (appel idempotent).
    Unchanged,
}

/// Transition refusee (tout appel apres `Shutdown`, sauf `Shutdown`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AfterShutdown;

impl StreamState {
    pub(crate) fn start(&mut self) -> Result<Transition, AfterShutdown> {
        self.go(StreamState::Started)
    }

    pub(crate) fn stop(&mut self) -> Result<Transition, AfterShutdown> {
        self.go(StreamState::Stopped)
    }

    /// Toujours accepte ; `Unchanged` si deja arrete definitivement.
    pub(crate) fn shutdown(&mut self) -> Transition {
        if *self == StreamState::Shutdown {
            return Transition::Unchanged;
        }
        *self = StreamState::Shutdown;
        Transition::Changed
    }

    fn go(&mut self, target: StreamState) -> Result<Transition, AfterShutdown> {
        if *self == StreamState::Shutdown {
            return Err(AfterShutdown);
        }
        if *self == target {
            return Ok(Transition::Unchanged);
        }
        *self = target;
        Ok(Transition::Changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pacer_emits_one_sample_per_token_at_30fps() {
        let t0 = Instant::now();
        let mut p = Pacer::new(FRAME_PERIOD);
        for i in 0..4u32 {
            assert!(p.push(i));
        }
        let mut served = Vec::new();
        // Une seconde simulee, sondee toutes les millisecondes.
        for ms in 0..1000u64 {
            let now = t0 + Duration::from_millis(ms);
            if let Some(tok) = p.due(now) {
                served.push((ms, tok));
            }
            // Le consommateur redemande une image des qu'il en recoit une.
            if p.len() < 2 {
                let _ = p.push(99);
            }
        }
        assert!((29..=31).contains(&served.len()), "{}", served.len());
        // Jamais deux images a moins d'une periode (a 1 ms pres).
        for pair in served.windows(2) {
            assert!(pair[1].0 - pair[0].0 >= 32, "{pair:?}");
        }
        // Ordre d'arrivee respecte.
        assert_eq!(
            served.iter().take(4).map(|s| s.1).collect::<Vec<_>>(),
            [0, 1, 2, 3]
        );
    }

    #[test]
    fn pacer_never_exceeds_queue_bound() {
        let mut p = Pacer::new(FRAME_PERIOD);
        let accepted = (0..10_000u32).filter(|i| p.push(*i)).count();
        assert_eq!(accepted, MAX_PENDING);
        assert_eq!(p.len(), MAX_PENDING);
        p.clear();
        assert_eq!(p.len(), 0);
    }

    #[test]
    fn pacer_without_token_ticks_but_serves_nothing() {
        let t0 = Instant::now();
        let mut p: Pacer<u8> = Pacer::new(FRAME_PERIOD);
        assert_eq!(p.due(t0), None);
        assert!(p.wait(t0) <= FRAME_PERIOD);
        assert!(p.wait(t0) > Duration::ZERO);
        assert_eq!(p.due(t0 + Duration::from_millis(1)), None);
    }

    #[test]
    fn pacer_resyncs_after_a_long_stall_instead_of_bursting() {
        let t0 = Instant::now();
        let mut p = Pacer::new(FRAME_PERIOD);
        for i in 0..MAX_PENDING as u32 {
            assert!(p.push(i));
        }
        assert_eq!(p.due(t0), Some(0));
        // Dix secondes de blocage : une seule image, pas une rafale.
        let later = t0 + Duration::from_secs(10);
        assert_eq!(p.due(later), Some(1));
        assert_eq!(p.due(later), None);
        assert_eq!(p.due(later + Duration::from_millis(1)), None);
        assert_eq!(p.due(later + FRAME_PERIOD), Some(2));
    }

    #[test]
    fn stream_state_machine_rejects_invalid_transitions() {
        let mut s = StreamState::Stopped;
        // Stop sans Start : sans effet.
        assert_eq!(s.stop(), Ok(Transition::Unchanged));
        assert_eq!(s.start(), Ok(Transition::Changed));
        // Double Start : un seul demarrage reel.
        assert_eq!(s.start(), Ok(Transition::Unchanged));
        assert_eq!(s.stop(), Ok(Transition::Changed));
        assert_eq!(s.start(), Ok(Transition::Changed));
        assert_eq!(s.shutdown(), Transition::Changed);
        assert_eq!(s.shutdown(), Transition::Unchanged);
        // Plus rien apres Shutdown.
        assert_eq!(s.start(), Err(AfterShutdown));
        assert_eq!(s.stop(), Err(AfterShutdown));
        assert_eq!(s, StreamState::Shutdown);
    }
}
