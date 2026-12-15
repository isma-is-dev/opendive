//! Wake-word detection on ASR transcripts.
//!
//! Matching runs on the emergency-normalised form (accents stripped,
//! lowercased, punctuation removed) provided by `companion-security`, and a
//! phrase only matches at the very start of the utterance as a whole word.
//! The default phrases cover English and Spanish.

use companion_security::emergency::normalize_utterance;

/// Default wake phrases, longest first by convention.
pub const DEFAULT_WAKE_PHRASES: &[&str] = &[
    "hey opendive",
    "oye opendive",
    "opendive",
    "hey companion",
    "oye companion",
    "companion",
];

/// Result of checking one transcript for a wake phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WakeWordResult {
    /// The utterance started with a wake phrase. `remainder` is whatever
    /// followed it (normalised), or empty when the user said only the wake
    /// word.
    Detected {
        remainder: String,
    },
    NotDetected,
}

/// Matches wake phrases against normalised transcript prefixes.
#[derive(Debug, Clone)]
pub struct WakeWordMatcher {
    phrases: Vec<String>,
}

impl Default for WakeWordMatcher {
    fn default() -> Self {
        Self::new(None)
    }
}

impl WakeWordMatcher {
    /// Build a matcher. `None` (or an empty list) selects the defaults:
    /// "hey companion", "oye companion", "companion". Phrases are
    /// normalised the same way transcripts are, and longer phrases are
    /// tried first so "oye companion" wins over "companion".
    pub fn new(phrases: Option<Vec<String>>) -> Self {
        let mut list: Vec<String> = phrases
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| DEFAULT_WAKE_PHRASES.iter().map(|s| s.to_string()).collect())
            .iter()
            .map(|p| normalize_utterance(p))
            .filter(|p| !p.is_empty())
            .collect();
        if list.is_empty() {
            list = DEFAULT_WAKE_PHRASES.iter().map(|s| s.to_string()).collect();
        }
        list.sort_by_key(|p| std::cmp::Reverse(p.len()));
        list.dedup();
        Self { phrases: list }
    }

    pub fn phrases(&self) -> &[String] {
        &self.phrases
    }

    /// Detect a wake phrase at the start of `transcript`.
    pub fn detect(&self, transcript: &str) -> WakeWordResult {
        let normalized = normalize_utterance(transcript);
        if normalized.is_empty() {
            return WakeWordResult::NotDetected;
        }
        for phrase in &self.phrases {
            if normalized == *phrase {
                return WakeWordResult::Detected {
                    remainder: String::new(),
                };
            }
            if let Some(rest) = normalized.strip_prefix(phrase.as_str()) {
                if let Some(rest) = rest.strip_prefix(' ') {
                    return WakeWordResult::Detected {
                        remainder: rest.trim().to_string(),
                    };
                }
            }
        }
        WakeWordResult::NotDetected
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_spanish_wake_word_with_accents_and_punctuation() {
        let matcher = WakeWordMatcher::new(None);
        assert_eq!(
            matcher.detect("¡Oye, Companion!"),
            WakeWordResult::Detected {
                remainder: String::new()
            }
        );
        assert_eq!(
            matcher.detect("Oye companion, abre notas"),
            WakeWordResult::Detected {
                remainder: "abre notas".to_string()
            }
        );
    }

    #[test]
    fn detects_english_and_bare_phrases() {
        let matcher = WakeWordMatcher::new(None);
        assert_eq!(
            matcher.detect("Hey companion open the notes"),
            WakeWordResult::Detected {
                remainder: "open the notes".to_string()
            }
        );
        assert_eq!(
            matcher.detect("companion"),
            WakeWordResult::Detected {
                remainder: String::new()
            }
        );
        assert_eq!(
            matcher.detect("Companion, what time is it?"),
            WakeWordResult::Detected {
                remainder: "what time is it".to_string()
            }
        );
    }

    #[test]
    fn does_not_match_mid_sentence_or_partial_words() {
        let matcher = WakeWordMatcher::new(None);
        assert_eq!(
            matcher.detect("hola companion abre notas"),
            WakeWordResult::NotDetected
        );
        assert_eq!(
            matcher.detect("companionship is nice"),
            WakeWordResult::NotDetected
        );
        assert_eq!(matcher.detect(""), WakeWordResult::NotDetected);
        assert_eq!(
            matcher.detect("abre las notas"),
            WakeWordResult::NotDetected
        );
    }

    #[test]
    fn custom_phrases_replace_defaults() {
        let matcher = WakeWordMatcher::new(Some(vec!["Hola Kitty".to_string()]));
        assert_eq!(
            matcher.detect("¡Hola Kitty! abre notas"),
            WakeWordResult::Detected {
                remainder: "abre notas".to_string()
            }
        );
        assert_eq!(
            matcher.detect("oye companion abre notas"),
            WakeWordResult::NotDetected
        );
    }

    #[test]
    fn longer_phrase_wins_over_shorter() {
        let matcher = WakeWordMatcher::new(None);
        // "oye companion" must be consumed whole, not leave "oye ..." behind.
        assert_eq!(
            matcher.detect("oye companion abre"),
            WakeWordResult::Detected {
                remainder: "abre".to_string()
            }
        );
    }
}
