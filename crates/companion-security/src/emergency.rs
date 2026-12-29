use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

/// Phrases that trigger emergency cancellation directly from a local
/// transcript, without consulting any language model.
///
/// Matching is performed on the whole normalised utterance so that ordinary
/// sentences containing a word like "para" do not cancel a task by accident.
pub const DEFAULT_EMERGENCY_PHRASES: &[&str] = &[
    // Spanish
    "para",
    "para ya",
    "para todo",
    "cancela",
    "cancela todo",
    "cancela eso",
    "cancelalo",
    "detente",
    "detente ya",
    "no hagas eso",
    "devuelveme el control",
    "dejame el control",
    "deja de escuchar",
    "deja de hablar",
    // English
    "stop",
    "stop now",
    "stop everything",
    "cancel",
    "cancel that",
    "cancel it",
    "abort",
    "abort task",
    "no dont do that",
    "give me back control",
    "stop listening",
    "stop talking",
];

/// Remove accents, lowercase, strip punctuation and collapse whitespace.
pub fn normalize_utterance(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.to_lowercase().chars() {
        let mapped = match ch {
            'á' | 'à' | 'ä' | 'â' => Some('a'),
            'é' | 'è' | 'ë' | 'ê' => Some('e'),
            'í' | 'ì' | 'ï' | 'î' => Some('i'),
            'ó' | 'ò' | 'ö' | 'ô' => Some('o'),
            'ú' | 'ù' | 'ü' | 'û' => Some('u'),
            'ñ' => Some('n'),
            'ç' => Some('c'),
            c if c.is_alphanumeric() => Some(c),
            c if c.is_whitespace() => Some(' '),
            '\'' | '’' | '`' => None, // "don't" -> "dont"
            c if c.is_ascii_punctuation() || c == '¿' || c == '¡' => Some(' '),
            _ => Some(ch),
        };
        if let Some(c) = mapped {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

// A hurried "stop, stop!" is still a whole emergency utterance. Do not
// treat ordinary sentences beginning with a stop word as an emergency.
fn stop_phrase_matches(text: &str, phrase: &str) -> bool {
    text == phrase
        || (!phrase.contains(' ')
            && !text.is_empty()
            && text.split_whitespace().all(|word| word == phrase))
}

/// Match a transcript against the emergency phrases. Returns the matched
/// canonical phrase when the whole utterance is an emergency command.
pub fn match_emergency(raw_text: &str) -> Option<&'static str> {
    let normalized = normalize_utterance(raw_text);
    if normalized.is_empty() {
        return None;
    }
    DEFAULT_EMERGENCY_PHRASES
        .iter()
        .find(|phrase| stop_phrase_matches(&normalized, phrase))
        .copied()
}

/// Configurable matcher for emergency commands.
#[derive(Debug, Clone)]
pub struct EmergencyMatcher {
    phrases: Vec<String>,
}

impl Default for EmergencyMatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl EmergencyMatcher {
    pub fn new() -> Self {
        Self {
            phrases: DEFAULT_EMERGENCY_PHRASES
                .iter()
                .map(|p| p.to_string())
                .collect(),
        }
    }

    pub fn with_extra_phrases<I, S>(mut self, extra: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for phrase in extra {
            let normalized = normalize_utterance(phrase.as_ref());
            if !normalized.is_empty() && !self.phrases.contains(&normalized) {
                self.phrases.push(normalized);
            }
        }
        self
    }

    pub fn phrases(&self) -> &[String] {
        &self.phrases
    }

    pub fn matches(&self, raw_text: &str) -> Option<String> {
        let normalized = normalize_utterance(raw_text);
        if normalized.is_empty() {
            return None;
        }
        self.phrases
            .iter()
            .find(|phrase| stop_phrase_matches(&normalized, phrase))
            .cloned()
    }
}

#[derive(Debug)]
struct EmergencyInner {
    active: AtomicBool,
    activation: AtomicU64,
    reason: Mutex<String>,
    tx: watch::Sender<bool>,
}

/// Process-wide emergency cancellation latch.
///
/// Triggering it is synchronous, lock-free with respect to the LLM, and visible
/// to every subsystem through a watch channel. Tasks check it before planning,
/// synthesising speech or executing any action.
#[derive(Clone)]
pub struct EmergencyStop {
    inner: Arc<EmergencyInner>,
}

impl Default for EmergencyStop {
    fn default() -> Self {
        Self::new()
    }
}

impl EmergencyStop {
    pub fn new() -> Self {
        let (tx, _) = watch::channel(false);
        Self {
            inner: Arc::new(EmergencyInner {
                active: AtomicBool::new(false),
                activation: AtomicU64::new(0),
                reason: Mutex::new(String::new()),
                tx,
            }),
        }
    }

    /// Trigger the emergency latch. Returns true on the transition from idle.
    pub fn trigger(&self, reason: impl Into<String>) -> bool {
        let reason = reason.into();
        {
            let mut guard = self.inner.reason.lock().unwrap_or_else(|e| e.into_inner());
            *guard = reason;
        }
        let was = self.inner.active.swap(true, Ordering::SeqCst);
        if !was {
            self.inner.activation.fetch_add(1, Ordering::SeqCst);
        }
        let _ = self.inner.tx.send(true);
        !was
    }

    /// Clear the latch explicitly after the user resumes control.
    pub fn clear(&self) {
        self.inner.active.store(false, Ordering::SeqCst);
        {
            let mut guard = self.inner.reason.lock().unwrap_or_else(|e| e.into_inner());
            guard.clear();
        }
        let _ = self.inner.tx.send(false);
    }

    /// The watch channel retains only the latest value. Compare this counter
    /// across notifications to detect a stop immediately followed by a clear.
    pub fn activation(&self) -> u64 {
        self.inner.activation.load(Ordering::SeqCst)
    }

    pub fn is_triggered(&self) -> bool {
        self.inner.active.load(Ordering::SeqCst)
    }

    pub fn reason(&self) -> Option<String> {
        if !self.is_triggered() {
            return None;
        }
        let guard = self.inner.reason.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_empty() {
            None
        } else {
            Some(guard.clone())
        }
    }

    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.inner.tx.subscribe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_spanish_emergency_commands_with_accents_and_punctuation() {
        assert_eq!(match_emergency("¡Para!"), Some("para"));
        assert_eq!(match_emergency("Detente ya."), Some("detente ya"));
        assert_eq!(
            match_emergency("Devuélveme el control"),
            Some("devuelveme el control")
        );
        assert_eq!(match_emergency("No hagas eso"), Some("no hagas eso"));
        assert_eq!(
            match_emergency("deja de escuchar"),
            Some("deja de escuchar")
        );
    }

    #[test]
    fn matches_english_emergency_commands() {
        assert_eq!(match_emergency("Stop!"), Some("stop"));
        assert_eq!(match_emergency("cancel that"), Some("cancel that"));
        assert_eq!(match_emergency("Stop listening"), Some("stop listening"));
    }

    #[test]
    fn does_not_match_regular_sentences_containing_keywords() {
        assert_eq!(match_emergency("para abrir firefox pulsa el icono"), None);
        assert_eq!(
            match_emergency("cancela la suscripción del correo cuando puedas"),
            None
        );
        assert_eq!(match_emergency("stop the music and open notes"), None);
        assert_eq!(match_emergency(""), None);
        assert_eq!(match_emergency("   ...   "), None);
    }

    #[test]
    fn matcher_supports_extra_phrases() {
        let matcher = EmergencyMatcher::new().with_extra_phrases(["corta todo", "Freeze!"]);
        assert_eq!(
            matcher.matches("¡Corta todo!").as_deref(),
            Some("corta todo")
        );
        assert_eq!(matcher.matches("freeze").as_deref(), Some("freeze"));
        assert!(matcher.matches("open freeze app").is_none());
    }

    #[test]
    fn emergency_stop_latch_is_shared_between_clones() {
        let a = EmergencyStop::new();
        let b = a.clone();
        let mut rx = a.subscribe();
        assert!(!a.is_triggered());
        assert!(b.trigger("voice command"));
        assert!(a.is_triggered());
        assert_eq!(a.reason().as_deref(), Some("voice command"));
        assert!(*rx.borrow_and_update());
        assert!(!b.trigger("again"));
        b.clear();
        assert!(!a.is_triggered());
        assert_eq!(a.reason(), None);
        assert_eq!(a.activation(), 1);
        assert!(b.trigger("second stop"));
        assert_eq!(a.activation(), 2);
    }
}
