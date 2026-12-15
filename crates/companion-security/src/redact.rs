use regex::Regex;
use std::sync::OnceLock;

/// Secret environment variables whose values are scrubbed by
/// [`redact_secrets_and_env`] in addition to pattern-based redaction.
const SECRET_ENV_NAMES: &[&str] = &[
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "OPENROUTER_API_KEY",
    "DEEPSEEK_API_KEY",
    "MINIMAX_API_KEY",
    "OPENCODE_API_KEY",
    "OPENCODE_PASSWORD",
    "HF_TOKEN",
    "GITHUB_TOKEN",
];

fn rules() -> &'static Vec<(Regex, &'static str)> {
    static RULES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RULES.get_or_init(|| {
        // Patterns adapted from the redaction rules of Freefall
        // (https://github.com/walidboulanouar/freefall, MIT) plus OpenDive's
        // existing GitHub/Slack/card/URL-credential rules.
        let raw: &[(&str, &str)] = &[
            // Provider auth schemes: keep the scheme word, scrub the token.
            (
                r"(?i)\b(Bearer|Basic)\s+[A-Za-z0-9._~+/=\-]{6,}",
                "$1 [REDACTED_TOKEN]",
            ),
            (
                r#"(?i)(authorization"?\s*[:=]\s*"?)([A-Za-z][A-Za-z0-9_-]{0,24})\s+[^\s"',;&}]{6,}"#,
                "$1$2 [REDACTED_TOKEN]",
            ),
            // Authorization value without a scheme (raw token).
            (
                r#"(?i)(authorization"?\s*[:=]\s*"?)[^\s"',;&}]{6,}"#,
                "$1[REDACTED_TOKEN]",
            ),
            // Secrets in query strings or form bodies.
            (
                r#"(?i)([?&;](?:key|api[_-]?key|apikey|access[_-]?token|token|secret)=)[^&\s"'<>]+"#,
                "$1[REDACTED]",
            ),
            // API key headers and key=value / "api_key": "..." shapes.
            (
                r#"(?i)((?:x-goog-api-key|x-api-key|api[_-]?key|access[_-]?token)"?\s*[:=]\s*"?)[^\s"',;&}]{6,}"#,
                "$1[REDACTED]",
            ),
            (r"\bsk-[A-Za-z0-9_\-]{8,}", "[REDACTED_API_KEY]"),
            (r"\bsk-ant-[A-Za-z0-9_\-]{8,}", "[REDACTED_API_KEY]"),
            (r"\bgh[pousr]_[A-Za-z0-9]{20,}", "[REDACTED_TOKEN]"),
            (r"\bgithub_pat_[A-Za-z0-9_]{20,}", "[REDACTED_TOKEN]"),
            (r"\bxox[abprs]-[A-Za-z0-9\-]{10,}", "[REDACTED_TOKEN]"),
            (r"\bAIza[0-9A-Za-z\-_]{20,}", "[REDACTED_API_KEY]"),
            // JSON Web Tokens (eyJ... header . payload . signature).
            (
                r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{4,}\.[A-Za-z0-9_-]{4,}",
                "[REDACTED_JWT]",
            ),
            (
                r#"(?i)\b(password|passwd|pwd|secret|token|api[_-]?key)\s*[:=]\s*[^\s"']+"#,
                "$1=[REDACTED]",
            ),
            (r"(?i)(https?://)[^/\s:@]+:[^/\s@]+@", "$1[REDACTED]@"),
            (r"\b(?:\d[ -]?){13,19}\b", "[REDACTED_POSSIBLE_CARD]"),
        ];
        raw.iter()
            .map(|(p, r)| (Regex::new(p).expect("valid redaction regex"), *r))
            .collect()
    })
}

/// Best-effort redaction of secrets before text is written to logs, exported
/// or sent to a model. Not a substitute for never collecting secrets.
pub fn redact_secrets(input: &str) -> String {
    let mut out = input.to_string();
    for (regex, replacement) in rules() {
        out = regex.replace_all(&out, *replacement).into_owned();
    }
    out
}

/// Redact `input` plus any exact occurrences of `values` (length >= 8, longest
/// first so a shorter prefix cannot leave the tail of a longer secret visible).
pub fn redact_with_values(input: &str, values: &[&str]) -> String {
    let mut known: Vec<&str> = values
        .iter()
        .copied()
        .filter(|value| value.len() >= 8)
        .collect();
    known.sort_by_key(|value| std::cmp::Reverse(value.len()));
    known.dedup();
    let mut out = input.to_string();
    for value in known {
        if out.contains(value) {
            out = out.replace(value, "[REDACTED]");
        }
    }
    redact_secrets(&out)
}

/// Redact pattern-shaped secrets and the values of well-known provider
/// secret environment variables set in this process (e.g. echoed API keys).
pub fn redact_secrets_and_env(input: &str) -> String {
    let values: Vec<String> = SECRET_ENV_NAMES
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .collect();
    let refs: Vec<&str> = values.iter().map(String::as_str).collect();
    redact_with_values(input, &refs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_common_tokens_and_passwords() {
        let text = "key sk-abcdefghijklmnopqrstuvwx password=hunter2 Authorization: Bearer abcdefghijklmnop user@example.com";
        let redacted = redact_secrets(text);
        assert!(!redacted.contains("sk-abcdefghijklmnopqrstuvwx"));
        assert!(!redacted.contains("hunter2"));
        assert!(!redacted.contains("abcdefghijklmnop"));
        assert!(redacted.contains("[REDACTED_API_KEY]"));
        assert!(redacted.contains("[REDACTED_TOKEN]"));
    }

    #[test]
    fn redacts_url_credentials_and_github_tokens() {
        let redacted = redact_secrets(
            "https://user:supersecret@example.com/path ghp_ABCDEFGHIJKLMNOPQRSTUVWX1234",
        );
        assert!(!redacted.contains("supersecret"));
        assert!(!redacted.contains("ghp_ABCDEFGHIJKLMNOPQRSTUVWX1234"));
    }

    #[test]
    fn redacts_echoed_auth_headers_query_keys_jwts_and_short_sk_keys() {
        let text = concat!(
            "upstream 401: Authorization: Token verysecrettoken123 ",
            "x-api-key: header-secret-999 ",
            "GET https://api.example/v1?key=querysecret42&model=x ",
            "jwt eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c ",
            "key sk-proj-abc123def456"
        );
        let redacted = redact_secrets(text);
        for secret in [
            "verysecrettoken123",
            "header-secret-999",
            "querysecret42",
            "eyJhbGciOiJIUzI1NiJ9",
            "sk-proj-abc123def456",
        ] {
            assert!(
                !redacted.contains(secret),
                "still contains {secret}: {redacted}"
            );
        }
        assert!(redacted.contains("Authorization: Token [REDACTED_TOKEN]"));
        assert!(
            redacted.contains("model=x"),
            "non-secret query params survive"
        );
    }

    #[test]
    fn redacts_exact_configured_secret_values_longest_first() {
        let redacted = redact_with_values(
            "provider echoed sk-short and sk-short-longer in the error",
            &["sk-short", "sk-short-longer"],
        );
        assert!(!redacted.contains("sk-short-longer"));
        assert!(!redacted.contains("sk-short"));
        assert!(redacted.contains("[REDACTED]"));
        // Short values are ignored so ordinary words are not scrubbed.
        assert_eq!(redact_with_values("hello world", &["hello"]), "hello world");
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        let text = "Open the Downloads folder and find the report.pdf";
        assert_eq!(redact_secrets(text), text);
    }
}
