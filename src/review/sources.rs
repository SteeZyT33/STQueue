//! Version declarations are optional evidence. Never execute or evaluate repository code.
use super::{rows, sha, text};
use crate::registry::{gate::valid_path, public_text};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{fs, thread};
const ROOTS: [&str; 5] = [
    "VERSION",
    "version.txt",
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
];

#[derive(Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Source {
    path: String,
    label: String,
    series: String,
    key: String,
}
fn manifest(path: &str) -> bool {
    ROOTS.contains(&path.rsplit('/').next().unwrap_or_default())
}
impl Source {
    fn valid(&self) -> bool {
        if !valid_path(&self.path)
            || !public_text(&self.series, 100)
            || !public_text(&self.label, 50)
        {
            return false;
        }
        if manifest(&self.path) {
            return self.key.is_empty();
        }
        let stem = self.path.rsplit('/').next().unwrap_or_default();
        let Some(file) = stem.strip_suffix(".py") else {
            return false;
        };
        (file == "version" || file.ends_with("_version"))
            && (self.key == "VERSION" || self.key.ends_with("_VERSION"))
            && self.key.len() < 64
            && self
                .key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b == b'_')
    }
}
pub(super) fn overrides(repo: &str) -> Result<Vec<Source>, ()> {
    let exe = std::env::current_exe().map_err(|_| ())?;
    let path = exe.parent().ok_or(())?.join(".local/release-sources.json");
    if !path.try_exists().map_err(|_| ())? {
        return Ok(Vec::new());
    }
    let meta = fs::symlink_metadata(&path).map_err(|_| ())?;
    if !meta.is_file() || meta.len() > 65536 {
        return Err(());
    }
    let cfg: Value = serde_json::from_slice(&fs::read(path).map_err(|_| ())?).map_err(|_| ())?;
    let Some((_, item)) = cfg
        .as_object()
        .ok_or(())?
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(repo))
    else {
        return Ok(vec![]);
    };
    let sources: Vec<Source> = serde_json::from_value(item.clone()).map_err(|_| ())?;
    if sources.len() > 4 || sources.iter().any(|s| !s.valid()) {
        return Err(());
    }
    Ok(sources)
}
fn version(s: &str) -> Option<String> {
    let raw = s.strip_prefix(['v', 'V']).unwrap_or(s);
    let core = raw.split(['-', '+']).next()?;
    if s.len() > 64
        || !raw
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".+-_".contains(&c))
        || !(2..=4).contains(&core.split('.').count())
        || !core.split('.').all(|part| {
            !part.is_empty() && part.len() <= 10 && part.bytes().all(|b| b.is_ascii_digit())
        })
    {
        return None;
    }
    Some(s.to_owned())
}
fn parse(src: &Source, body: &str) -> Option<String> {
    let file = src.path.rsplit('/').next()?;
    match file {
        "VERSION" | "version.txt" => return version(body.trim()),
        "package.json" => {
            return version(serde_json::from_str::<Value>(body).ok()?["version"].as_str()?)
        }
        _ => (),
    }
    // Only a direct quoted assignment in a recognized section is evidence.
    // Skip docstrings and multiline descriptions, including example assignments.
    let mut block: Option<&str> = None;
    let mut section = "";
    let mut result = None;
    for line in body.lines() {
        let l = line.trim();
        if let Some(quote) = block {
            if l.contains(quote) {
                block = None
            }
            continue;
        }
        if l.starts_with('#') {
            continue;
        }
        if let Some((_, quote)) = ["\"\"\"", "'''"]
            .iter()
            .filter_map(|&q| l.find(q).map(|i| (i, q)))
            .min()
        {
            if l.matches(quote).count() % 2 == 1 {
                block = Some(quote)
            }
            continue;
        }
        if l.starts_with('[') {
            section = l.split('#').next()?.trim();
            continue;
        }
        let key = match file {
            "Cargo.toml" if matches!(section, "[package]" | "[workspace.package]") => "version",
            "pyproject.toml" if matches!(section, "[project]" | "[tool.poetry]") => "version",
            _ if !src.key.is_empty() && !line.starts_with(char::is_whitespace) => &src.key,
            _ => continue,
        };
        let Some((name, value)) = l.split_once('=') else {
            continue;
        };
        if name.trim() != key {
            continue;
        }
        let raw = value.split('#').next()?.trim();
        let quote = raw.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let v = version(raw.strip_prefix(quote)?.strip_suffix(quote)?)?;
        if result.replace(v).is_some() {
            return None;
        }
    }
    result
}
fn declaration(src: &Source, v: Value) -> Option<Value> {
    if !src.valid() || v["encoding"] != "base64" || v["type"] != "file" || v["path"] != src.path {
        return None;
    }
    let data = v["content"].as_str().filter(|data| data.len() <= 190000)?;
    let body = String::from_utf8(STANDARD.decode(data.replace(['\r', '\n'], "")).ok()?).ok()?;
    let version = parse(src, &body)?;
    Some(json!({"version":version,"label":src.label,"series":src.series,"path":src.path}))
}
pub(super) fn read(
    head: &str,
    settings: Result<Vec<Source>, ()>,
    get: &(impl Fn(&str) -> Value + Sync),
) -> (Vec<Value>, bool) {
    if !sha(head) {
        return (vec![], false);
    }
    let invalid = settings.is_err();
    let mut paths = settings.unwrap_or_default();
    let custom = paths.len();
    let listing = get(&format!("contents?ref={head}"));
    for name in ROOTS {
        if !paths.iter().any(|p| p.path == name)
            && rows(&listing).iter().any(|f| {
                text(&f["name"]) == Some(name)
                    && f["type"] == "file"
                    && f["size"].as_u64().is_some_and(|n| n <= 131072)
            })
        {
            paths.push(Source {
                path: name.to_owned(),
                ..Default::default()
            })
        }
    }
    let mut incomplete = invalid;
    let values = thread::scope(|s| {
        let jobs: Vec<_> = paths
            .iter()
            .take(6)
            .map(|src| {
                s.spawn(move || declaration(src, get(&format!("contents/{}?ref={head}", src.path))))
            })
            .collect();
        jobs.into_iter()
            .enumerate()
            .filter_map(|(i, j)| {
                let v = j.join().ok().flatten();
                if i < custom && v.is_none() {
                    incomplete = true
                }
                v
            })
            .collect()
    });
    (values, incomplete)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn manifest_contexts() {
        for (path, body, expected) in [
            (
                "Cargo.toml",
                "[dependencies]\nversion='5.0'\n[package]\nversion = \"1.3.0\" # current",
                Some("1.3.0"),
            ),
            (
                "src/package.json",
                r#"{"version":"2.0.0-rc.1","scripts":{"version":"not executed"}}"#,
                Some("2.0.0-rc.1"),
            ),
            (
                "pyproject.toml",
                "[tool.poetry]\nversion='2026.12.1'",
                Some("2026.12.1"),
            ),
            ("VERSION", "v1.23\n", Some("v1.23")),
            ("VERSION", "version from git", None),
            ("pyproject.toml", "[project]\ndynamic=['version']", None),
            ("Cargo.toml", "[dependencies.foo]\nversion='2.0.0'", None),
        ] {
            let s = Source {
                path: path.into(),
                ..Default::default()
            };
            assert!(s.valid());
            assert_eq!(parse(&s, body).as_deref(), expected)
        }
    }
    #[test]
    fn local_mapping_safety() {
        let mut src = Source {
            path: "service/api_version.py".into(),
            key: "API_VERSION".into(),
            ..Default::default()
        };
        assert!(src.valid());
        assert_eq!(
            parse(&src, "API_VERSION = '1.2.5'").as_deref(),
            Some("1.2.5")
        );
        assert!(parse(&src, "API_VERSION = get_version()").is_none());
        assert_eq!(parse(&src,"\"\"\"Example\nAPI_VERSION = '0.0.0'\n\"\"\"\nAPI_VERSION = \"1.2.3\"\n    '''single line'''").as_deref(),Some("1.2.3"));
        assert!(parse(&src, "'''Example\nAPI_VERSION = '2.0.0'\n'''").is_none());
        for p in [
            "../version.py",
            ".env",
            "secrets.py",
            "version.py?ref=other",
            "lib/.hidden/version.py",
        ] {
            src.path = p.into();
            assert!(!src.valid())
        }
    }
}
