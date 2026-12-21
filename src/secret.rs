//! Refuses text that carries a credential.

const PREFIXES: [&str; 12] =
    ["ghp_", "gho_", "ghs_", "github_pat_", "glpat-", "sk-", "xoxb-", "xoxp-", "AKIA", "AIza", "eyJ", "ATATT"];
const WORDS: [&str; 7] = ["password", "passwd", "passphrase", "wachtwoord", "secret", "token", "api key"];

/// What in text looks like a credential, without repeating it.
pub fn find(text: &str) -> Option<&'static str> {
    if text.contains("PRIVATE KEY-----") {
        return Some("a private key");
    }
    let mut parts = text.split(|c: char| c.is_whitespace() || "`'\"()<>,;=".contains(c));
    if parts.any(|p| p.len() >= 20 && PREFIXES.iter().any(|prefix| p.starts_with(prefix))) {
        return Some("an access token");
    }
    let lower = text.to_lowercase();
    let written =
        WORDS.iter().any(|word| lower.match_indices(word).any(|(at, _)| value_follows(&lower[at + word.len()..])));
    written.then_some("a written-out password or key")
}

/// True for `: hunter22`, ` is "x"` or ` = x`, but not for a variable or file name.
fn value_follows(rest: &str) -> bool {
    let trimmed = rest.trim_start();
    let Some(after) = trimmed
        .strip_prefix([':', '='])
        .or_else(|| trimmed.strip_prefix("is "))
        .or_else(|| trimmed.strip_prefix('`').map(|_| trimmed))
    else {
        return false;
    };
    let after = after.trim_start();
    let quoted = after.starts_with(['`', '"', '\'']);
    let value: String = after
        .trim_start_matches(['`', '"', '\''])
        .chars()
        .take_while(|c| !c.is_whitespace() && !"`\"'".contains(*c))
        .collect();
    let value = value.trim_end_matches(['.', ',', ';', ')']);
    let name = value.starts_with(['$', '~', '/', '<', '{']) || value.contains('_') || value.contains('/');
    !name && (quoted && value.len() >= 3 || value.len() >= 6 && value.chars().any(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_credentials() {
        for text in [
            "-----BEGIN MADE UP PRIVATE KEY-----",
            "use ghp_this-is-not-a-real-token for it",
            "user admin, password `cat`",
            "Password: hunter22",
            "the token is 9f8a7b6c5d",
            "KEY=eyJ-this-is-not-a-real-token",
        ] {
            assert!(find(text).is_some(), "{text}");
        }
    }

    #[test]
    fn allows_names() {
        for text in [
            "password in ~/.env as SERVER_PASSWORD",
            "log in with password: $SERVER_PASSWORD",
            "token `DEPLOY_TOKEN`",
            "the password is refused",
            "DEPLOY_TOKEN got a 401",
            "Secrets: never print them",
            "design tokens (SCSS)",
        ] {
            assert_eq!(find(text), None, "{text}");
        }
    }
}
