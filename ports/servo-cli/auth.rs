/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Signed-in state handed to servo-cli by the user: a cookie file and a
//! `localStorage` file, both exported from the user's own browser after they
//! signed in themselves. Values from these files are never printed: errors name a
//! line or an entry number, not its contents.

use std::time::{SystemTime, UNIX_EPOCH};

/// One cookie from a Netscape-format cookie file (the format `curl -b` reads).
pub struct CookieLine {
    /// Host the cookie belongs to, without a leading dot.
    pub host: String,
    /// The cookie was set with a `Domain` attribute (sent to subdomains too).
    pub include_subdomains: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub name: String,
    pub value: String,
}

/// Parse a Netscape-format cookie file. Each line is
/// `domain <TAB> include-subdomains <TAB> path <TAB> secure <TAB> expiry <TAB> name <TAB> value`.
/// Lines starting with `#` are comments, except `#HttpOnly_<domain>`, which marks
/// an HttpOnly cookie. Expired cookies are skipped.
pub fn parse_cookie_file(text: &str) -> Result<Vec<CookieLine>, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let mut cookies = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line_number = index + 1;
        let line = line.trim_end_matches('\r');
        let (line, http_only) = match line.strip_prefix("#HttpOnly_") {
            Some(rest) => (rest, true),
            None => (line, false),
        };
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let fields: Vec<&str> = line.split('\t').collect();
        if fields.len() != 7 {
            return Err(format!(
                "cookie file line {line_number}: expected 7 tab-separated fields, found {}",
                fields.len()
            ));
        }
        let flag = |field: &str, what: &str| match field.to_ascii_uppercase().as_str() {
            "TRUE" => Ok(true),
            "FALSE" => Ok(false),
            _ => Err(format!(
                "cookie file line {line_number}: {what} must be TRUE or FALSE"
            )),
        };
        let expiry: i64 = fields[4]
            .parse()
            .map_err(|_| format!("cookie file line {line_number}: expiry must be a number"))?;
        if expiry != 0 && expiry < now {
            continue;
        }
        let domain = fields[0];
        cookies.push(CookieLine {
            host: domain.trim_start_matches('.').to_ascii_lowercase(),
            include_subdomains: flag(fields[1], "include-subdomains")? || domain.starts_with('.'),
            path: if fields[2].is_empty() {
                "/".to_owned()
            } else {
                fields[2].to_owned()
            },
            secure: flag(fields[3], "secure")?,
            http_only,
            name: fields[5].to_owned(),
            value: fields[6].to_owned(),
        });
    }
    Ok(cookies)
}

/// One `localStorage` item.
pub struct StorageItem {
    pub origin: String,
    pub key: String,
    pub value: String,
}

/// Parse a `localStorage` file: a JSON object mapping each origin to an object of
/// string items, e.g. `{"https://example.com": {"token": "..."}}`. In the browser's
/// developer console, `copy(JSON.stringify({[location.origin]: {...localStorage}}))`
/// copies one in this shape.
pub fn parse_storage_file(text: &str) -> Result<Vec<StorageItem>, String> {
    let mut parser = Json {
        chars: text.chars().collect(),
        at: 0,
    };
    let mut items = Vec::new();
    parser.expect('{')?;
    if !parser.eat('}') {
        loop {
            let origin = parser.string()?;
            parser.expect(':')?;
            parser.expect('{')?;
            if !parser.eat('}') {
                loop {
                    let key = parser.string()?;
                    parser.expect(':')?;
                    let value = parser.string().map_err(|_| {
                        format!(
                            "localStorage file: item {} of an origin is not a string \
                             (localStorage only holds strings)",
                            items.len() + 1
                        )
                    })?;
                    items.push(StorageItem {
                        origin: origin.clone(),
                        key,
                        value,
                    });
                    if parser.eat('}') {
                        break;
                    }
                    parser.expect(',')?;
                }
            }
            if parser.eat('}') {
                break;
            }
            parser.expect(',')?;
        }
    }
    parser.skip_space();
    if parser.at != parser.chars.len() {
        return Err("localStorage file: unexpected text after the end".into());
    }
    Ok(items)
}

/// Just enough JSON for objects of strings.
struct Json {
    chars: Vec<char>,
    at: usize,
}

impl Json {
    fn skip_space(&mut self) {
        while self.chars.get(self.at).is_some_and(|c| c.is_whitespace()) {
            self.at += 1;
        }
    }

    fn eat(&mut self, c: char) -> bool {
        self.skip_space();
        if self.chars.get(self.at) == Some(&c) {
            self.at += 1;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        if self.eat(c) {
            Ok(())
        } else {
            Err(format!(
                "localStorage file: expected '{c}' at character {}",
                self.at + 1
            ))
        }
    }

    fn string(&mut self) -> Result<String, String> {
        let start = self.at + 1;
        if !self.eat('"') {
            return Err(format!(
                "localStorage file: expected a string at character {start}"
            ));
        }
        let mut out = String::new();
        loop {
            let Some(&c) = self.chars.get(self.at) else {
                return Err("localStorage file: unterminated string".into());
            };
            self.at += 1;
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let Some(&escaped) = self.chars.get(self.at) else {
                        return Err("localStorage file: unterminated string".into());
                    };
                    self.at += 1;
                    match escaped {
                        '"' | '\\' | '/' => out.push(escaped),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let unit = self.hex4()?;
                            if (0xD800..0xDC00).contains(&unit) {
                                // A surrogate pair: a high escape followed by a low one.
                                if self.chars.get(self.at) == Some(&'\\')
                                    && self.chars.get(self.at + 1) == Some(&'u')
                                {
                                    self.at += 2;
                                    let low = self.hex4()?;
                                    let code = 0x10000
                                        + ((unit - 0xD800) << 10)
                                        + (low.wrapping_sub(0xDC00) & 0x3FF);
                                    out.push(char::from_u32(code).unwrap_or('\u{FFFD}'));
                                } else {
                                    out.push('\u{FFFD}');
                                }
                            } else {
                                out.push(char::from_u32(unit).unwrap_or('\u{FFFD}'));
                            }
                        },
                        _ => return Err("localStorage file: bad escape in a string".into()),
                    }
                },
                c => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits: String = self.chars.iter().skip(self.at).take(4).collect();
        self.at += 4;
        u32::from_str_radix(&digits, 16)
            .map_err(|_| "localStorage file: bad \\u escape in a string".to_owned())
    }
}

/// Words in a URL that mean "this is a sign-in page".
const LOGIN_WORDS: &[&str] = &[
    "login", "log-in", "signin", "sign-in", "sign_in", "sso", "auth",
];

fn looks_like_login(url: &url::Url) -> bool {
    let text = format!("{}{}", url.host_str().unwrap_or_default(), url.path()).to_ascii_lowercase();
    text.split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
        .any(|part| {
            LOGIN_WORDS
                .iter()
                .any(|word| part == *word || part.starts_with(&format!("{word}-")))
        })
}

/// Whether the page ended on a sign-in page instead of the page asked for: its final
/// URL contains one of `patterns`, or looks like a sign-in page (by host or path)
/// while the requested URL did not.
pub fn login_required(requested: &url::Url, last: &url::Url, patterns: &[String]) -> bool {
    let last_text = last.as_str();
    if patterns
        .iter()
        .any(|pattern| last_text.contains(pattern.as_str()))
    {
        return true;
    }
    looks_like_login(last) && !looks_like_login(requested)
}

/// A URL without its query and fragment, which can carry tokens.
pub fn without_query(url: &url::Url) -> String {
    let port = url
        .port()
        .map(|port| format!(":{port}"))
        .unwrap_or_default();
    format!(
        "{}://{}{port}{}",
        url.scheme(),
        url.host_str().unwrap_or_default(),
        url.path()
    )
}
