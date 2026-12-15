use regex::Regex;
use std::sync::OnceLock;

fn rules() -> &'static Vec<(Regex, &'static str)> {
    static RULES: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    RULES.get_or_init(|| {
        let raw: &[(&str, &str)] = &[
            (r"\bsk-[A-Za-z0-9_\-]{16,}\b", "[REDACTED_API_KEY]"),
            (r"\bsk-ant-[A-Za-z0-9_\-]{16,}\b", "[REDACTED_API_KEY]"),
            (r"\bgh[pousr]_[A-Za-z0-9]{20,}\b", "[REDACTED_TOKEN]"),
            (r"\bgithub_pat_[A-Za-z0-9_]{20,}\b", "[REDACTED_TOKEN]"),
            (r"\bxox[abprs]-[A-Za-z0-9\-]{10,}\b", "[REDACTED_TOKEN]"),
            (r"\bAIza[0-9A-Za-z\-_]{20,}\b", "[REDACTED_API_KEY]"),
            (
                r"(?i)\bBearer\s+[A-Za-z0-9._\-]{12,}",
                "Bearer [REDACTED_TOKEN]",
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
    fn leaves_ordinary_text_alone() {
        let text = "Open the Downloads folder and find the report.pdf";
        assert_eq!(redact_secrets(text), text);
    }
}
