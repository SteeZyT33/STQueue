//! Find what failed in a test report or log. Mask likely secrets before anything is printed.
use std::{fs, path::Path, time::SystemTime};

const REPORT_LIMIT: u64 = 20 * 1024 * 1024;

/// Size and time of a report, compared before and after the run to ignore an old file.
pub(super) fn stamp(report: &Path) -> Option<(u64, SystemTime)> {
    let meta = fs::metadata(report).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}
/// Failed cases in a JUnit report, with the first line of each message.
pub(super) fn junit(report: &Path) -> Result<Vec<(String, String)>, String> {
    let size = fs::metadata(report).map_err(|e| e.to_string())?.len();
    if size > REPORT_LIMIT {
        return Err("it is larger than 20 MB".into());
    }
    let raw = fs::read_to_string(report).map_err(|e| e.to_string())?;
    let xml = roxmltree::Document::parse(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| e.to_string())?;
    Ok(xml
        .descendants()
        .filter(|n| n.has_tag_name("testcase"))
        .filter_map(|case| {
            let problem = case
                .children()
                .find(|n| n.has_tag_name("failure") || n.has_tag_name("error"))?;
            let name = case.attribute("name").unwrap_or("unnamed test");
            let name = match case.attribute("classname") {
                Some(class) if !class.is_empty() => format!("{class}::{name}"),
                _ => name.to_owned(),
            };
            let message = problem
                .attribute("message")
                .or(problem.text())
                .and_then(|m| m.lines().find(|l| !l.trim().is_empty()))
                .unwrap_or("");
            Some((name, message.trim().to_owned()))
        })
        .collect())
}
/// The first error and the end of the log, or only the end when they overlap.
pub(super) fn excerpt(lines: &[String]) -> Vec<String> {
    const HALF: usize = 10;
    let end = lines.len().saturating_sub(HALF);
    let first = lines.iter().position(|l| {
        let lower = l.trim_start().to_ascii_lowercase();
        l.contains(" panicked at ")
            || l.starts_with("E  ")
            || ["error:", "error[", "error ts", "fatal:"]
                .iter()
                .any(|p| lower.starts_with(p))
    });
    let short = |l: &String| redact(l).chars().take(200).collect::<String>();
    match first {
        Some(at) if at + HALF < end => lines[at..at + HALF]
            .iter()
            .map(short)
            .chain(["...".into()])
            .chain(lines[end..].iter().map(short))
            .collect(),
        _ => lines[lines.len().saturating_sub(2 * HALF)..]
            .iter()
            .map(short)
            .collect(),
    }
}
/// Best effort. Covers common token formats, URL logins and values named like a secret.
pub(super) fn redact(line: &str) -> String {
    const HIDDEN: &str = "[hidden]";
    const TOKENS: [&str; 10] = [
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "github_pat_",
        "sk-",
        "xoxb-",
        "xoxp-",
        "AKIA",
        "eyJ",
    ];
    const NAMES: [&str; 8] = [
        "password",
        "passwd",
        "secret",
        "token",
        "api_key",
        "apikey",
        "api-key",
        "authorization",
    ];
    let quotes = ['"', '\'', '`', ','];
    let mut out = String::new();
    let mut next = false;
    for part in line.split_inclusive(char::is_whitespace) {
        let word = part.trim_end();
        let space = &part[word.len()..];
        let bare = word.trim_matches(quotes);
        let token = TOKENS.iter().any(|t| {
            word.match_indices(t).any(|(at, _)| {
                let starts = !word[..at].ends_with(|c: char| c.is_ascii_alphanumeric());
                starts && word.len() - at >= 20
            })
        });
        let login = word.split_once("://").and_then(|(scheme, rest)| {
            let host = rest.split('/').next()?.rsplit_once('@')?.1;
            Some((scheme, &rest[rest.find(host)?..]))
        });
        let named = word.find(['=', ':']).filter(|at| {
            let name = word[..*at].trim_matches(quotes).to_ascii_lowercase();
            NAMES.iter().any(|n| name.ends_with(n))
        });
        let scheme = matches!(bare.to_ascii_lowercase().as_str(), "bearer" | "basic" | "=");
        if bare.is_empty() || next && scheme {
            out.push_str(word);
        } else if next || token {
            out.push_str(HIDDEN);
            next = false;
        } else if let Some((scheme, rest)) = login {
            out.push_str(&format!("{scheme}://{HIDDEN}@{rest}"));
        } else if let Some(at) = named {
            let value = &word[at + 1..];
            out.push_str(&word[..=at]);
            if value.trim_matches(quotes).is_empty() {
                out.push_str(value);
                next = true;
            } else if value.starts_with(':') {
                // A path such as token::parse, not a value.
                out.push_str(value);
            } else {
                out.push_str(HIDDEN);
            }
        } else {
            out.push_str(word);
        }
        out.push_str(space);
    }
    out
}
