/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Remove the query and fragment of every URL in a piece of report text. Queries
//! and fragments can carry tokens (`?token=...`, `#access_token=...`), and the
//! report is printed and logged.

/// Characters that end a URL in running text.
fn ends_url(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}')
}

/// Where a URL starts in `token`: after `scheme://`, or a path starting with `/`.
fn url_start(token: &str) -> Option<usize> {
    if let Some(at) = token.find("://") {
        let scheme_start = token[..at]
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
            .map_or(0, |i| i + 1);
        if scheme_start < at {
            return Some(scheme_start);
        }
    }
    token.starts_with('/').then_some(0)
}

/// `text` with the query (`?...`) and fragment (`#...`) of each URL removed.
pub fn without_url_secrets(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let token_end = rest.find(ends_url).unwrap_or(rest.len());
        let (token, after) = rest.split_at(token_end);
        match url_start(token) {
            Some(start) => {
                let cut = token[start..]
                    .find(['?', '#'])
                    .map_or(token.len(), |i| start + i);
                out.push_str(&token[..cut]);
            },
            None => out.push_str(token),
        }
        // Copy the delimiter, if any.
        let mut chars = after.chars();
        if let Some(c) = chars.next() {
            out.push(c);
        }
        rest = chars.as_str();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::without_url_secrets as w;

    #[test]
    fn removes_query_and_fragment() {
        assert_eq!(w("https://a.test/x?t=1#f"), "https://a.test/x");
        assert_eq!(w("failed: https://a.test/x#t=1 (404)"), "failed: https://a.test/x (404)");
        assert_eq!(w("load /api/data?token=1 failed"), "load /api/data failed");
        assert_eq!(w("\"http://a.test/?q\" at line 3"), "\"http://a.test/\" at line 3");
        assert_eq!(w("why? and #1"), "why? and #1");
        assert_eq!(w("Error: x?y"), "Error: x?y");
    }
}
