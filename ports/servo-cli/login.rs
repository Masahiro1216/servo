/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Does a URL look like a sign-in page? Works on the host and path only (the query
//! can hold anything, such as `?next=/login`).

/// Words that name signing in.
const SIGN_IN: &[&str] = &[
    "login", "logon", "signin", "sso", "auth", "oauth", "oauth2", "saml", "saml2", "openid",
    "idp", "authorize", "authenticate", "authentication",
];

/// Words that may stand next to a sign-in word in a path segment, without making it
/// about something else (`login-form`, `LoginPage`, `login.html`, `SSOService.php`).
const ALONGSIDE: &[&str] = &[
    "page", "form", "user", "users", "account", "accounts", "session", "start", "callback",
    "redirect", "service", "connect", "protocol", "index", "html", "htm", "php", "asp", "aspx",
    "jsp", "do", "action", "cgi",
];

/// Split into lower-case words: at anything not a letter or digit, and where the case
/// changes (`LoginPage` → login page, `SSOService` → sso service). `sign in`,
/// `log in` and `log on` become one word.
fn words(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_ascii_alphanumeric() {
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            continue;
        }
        if let Some(&prev) = i.checked_sub(1).and_then(|p| chars.get(p)) {
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_ascii_lowercase());
            let boundary = c.is_ascii_uppercase() &&
                ((prev.is_ascii_lowercase() || prev.is_ascii_digit()) ||
                    (prev.is_ascii_uppercase() && next_lower));
            if boundary && !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
        }
        word.push(c.to_ascii_lowercase());
    }
    if !word.is_empty() {
        words.push(word);
    }
    // Join "sign in", "log in", "log on".
    let mut joined: Vec<String> = Vec::new();
    for word in words {
        match (joined.last().map(String::as_str), word.as_str()) {
            (Some("sign"), "in") => *joined.last_mut().unwrap() = "signin".into(),
            (Some("log"), "in") => *joined.last_mut().unwrap() = "login".into(),
            (Some("log"), "on") => *joined.last_mut().unwrap() = "logon".into(),
            _ => joined.push(word),
        }
    }
    joined
}

fn is_number(word: &str) -> bool {
    let digits = word.strip_prefix('v').unwrap_or(word);
    !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit())
}

/// A path segment about signing in: a sign-in word, and nothing else but words that
/// may stand next to one.
fn sign_in_segment(segment: &str) -> bool {
    let words = words(segment);
    words.iter().any(|word| SIGN_IN.contains(&word.as_str())) &&
        words.iter().all(|word| {
            SIGN_IN.contains(&word.as_str()) || ALONGSIDE.contains(&word.as_str()) || is_number(word)
        })
}

/// Whether `host` + `path` look like a sign-in page: a host name with a sign-in word
/// in it (`login.example.com`, `my-login.example.com`, `accounts.example.com`), or a
/// path segment about signing in (`/login`, `/LoginPage`, `/users/sign_in`). A segment
/// that only mentions one (`/blog/auth-best-practices`) does not count.
pub fn looks_like_login(host: &str, path: &str) -> bool {
    let labels: Vec<&str> = host.split('.').collect();
    // Leave out the top-level domain.
    let host_words = labels[..labels.len().saturating_sub(1)]
        .iter()
        .flat_map(|label| words(label));
    for word in host_words {
        if SIGN_IN.contains(&word.as_str()) || word == "accounts" {
            return true;
        }
    }
    path.split('/').any(sign_in_segment)
}

#[cfg(test)]
mod tests {
    use super::looks_like_login as login;

    #[test]
    fn sign_in_hosts() {
        assert!(login("login.example.com", "/"));
        assert!(login("my-login.example.com", "/"));
        assert!(login("sso.example.com", "/start"));
        assert!(login("auth.example.com", "/"));
        assert!(login("idp.example.com", "/"));
        assert!(login("accounts.example.com", "/"));
    }

    #[test]
    fn sign_in_paths() {
        for path in [
            "/login",
            "/LoginPage",
            "/login.html",
            "/users/sign_in",
            "/signin",
            "/SignIn",
            "/account/log-in",
            "/auth",
            "/oauth2/authorize",
            "/realms/main/protocol/openid-connect/auth",
            "/saml2/idp/SSOService.php",
            "/user/login-form",
            "/login/callback",
        ] {
            assert!(login("www.example.com", path), "{path}");
        }
    }

    #[test]
    fn not_sign_in() {
        for (host, path) in [
            ("www.example.com", "/blog/auth-best-practices"),
            ("www.example.com", "/docs/login-troubleshooting"),
            ("www.example.com", "/authors"),
            ("authors.example.com", "/"),
            ("www.example.com", "/posts/new"),
            ("www.example.com", "/catalog"),
            ("www.example.com", "/blogin"),
            ("www.example.com", "/settings/account"),
            ("www.example.com", "/sign-up"),
            ("www.example.com", "/design/signing-in-flow-ideas"),
        ] {
            assert!(!login(host, path), "{host}{path}");
        }
    }
}
