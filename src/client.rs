use chrono::NaiveDate;
use html_escape::decode_html_entities;
use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;
use url::Url;
use worker::{Fetch, Result};

static PAGE: LazyLock<Url> = LazyLock::new(|| {
    Url::parse("https://www.net-entreprises.fr/declaration/outils-de-controle-dsn-val/")
        .expect("valid DSN page URL")
});

static SECTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<h2\b[^>]*>").expect("heading regex"));
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").expect("tag regex"));
static HREF: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)href\s*=\s*["']([^"']+)["']"#).expect("link regex"));
static VERSION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)Version\s+(\d+(?:\.\d+)*)\s+du\s+(\d{1,2})(?:\s*er?)?\s+(\p{L}+)\s+(\d{4})")
        .expect("version regex")
});

#[derive(Serialize)]
pub struct DsnToolInfo {
    version: String,
    date: NaiveDate,
    urls: Vec<Url>,
}

fn download(raw: &str) -> Option<Url> {
    let url = PAGE.join(&decode_html_entities(raw.trim())).ok()?;
    let (_, extension) = url.path().rsplit_once('.')?;
    let ext = extension.to_ascii_lowercase();
    (matches!(url.scheme(), "http" | "https") && matches!(ext.as_str(), "zip" | "exe" | "msi"))
        .then_some(url)
}

fn parse_section(section: &str) -> Option<DsnToolInfo> {
    let text = TAG.replace_all(section, " ");
    let text = decode_html_entities(&text);
    let (_, [version, day, month, year]) = VERSION.captures(&text)?.extract();
    let month = month.to_lowercase().replace('é', "e").replace('û', "u");
    let months =
        "janvier fevrier mars avril mai juin juillet aout septembre octobre novembre decembre";
    let index = months.split_whitespace().position(|name| name == month)?;
    let date = NaiveDate::from_ymd_opt(year.parse().ok()?, index as u32 + 1, day.parse().ok()?)?;

    let mut urls = Vec::new();
    for url in HREF.captures_iter(section).filter_map(|c| download(&c[1])) {
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    (!urls.is_empty()).then(|| DsnToolInfo {
        version: version.into(),
        date,
        urls,
    })
}

fn parse_page(body: &str) -> Vec<DsnToolInfo> {
    SECTION.split(body).filter_map(parse_section).collect()
}

pub async fn get_info() -> Result<Vec<DsnToolInfo>> {
    let mut response = Fetch::Url(PAGE.clone()).send().await?;
    let status = response.status_code();
    if !(200..=299).contains(&status) {
        return Err(format!("Upstream request failed with status {status}").into());
    }
    let results = parse_page(&response.text().await?);
    if results.is_empty() {
        return Err("No version information found on the page".into());
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn releases_serialize_with_unique_ordered_downloads_per_section() {
        let page = r#"
            <h2>Version 1 du 4 mars 2026</h2>
            <h2>Other</h2><a href="/unrelated.zip">
            <h2>Version 2025.1 du 3 février 2025</h2>
            <a href="/files/tool.zip"><a href="installer/setup.exe"><a href="/files/tool.zip">
            <h2 class="title">DSN</h2>
            <strong>Version 2027.1.0.2 du 1<sup>er</sup> juillet 2026</strong>
            <a href='https://cdn.example.com/tool.MSI?a=1&amp;b=2'>
            <a href='https://cdn.example.com/tool.MSI?a=1&#038;b=2'>
        "#;
        let expected = json!([
            {"version":"2025.1", "date":"2025-02-03", "urls":[
                "https://www.net-entreprises.fr/files/tool.zip",
                "https://www.net-entreprises.fr/declaration/outils-de-controle-dsn-val/installer/setup.exe"
            ]},
            {"version":"2027.1.0.2", "date":"2026-07-01",
             "urls":["https://cdn.example.com/tool.MSI?a=1&b=2"]}
        ]);
        assert_eq!(
            serde_json::to_value(parse_page(page)).expect("JSON"),
            expected
        );
    }

    #[test]
    fn french_dates() {
        for (input, expected) in [
            ("1er juillet 2026", Some("2026-07-01")),
            ("5&nbsp;mars&#160;2026", Some("2026-03-05")),
            ("29 Fevrier 2024", Some("2024-02-29")),
            ("29 f&eacute;vrier 2024", Some("2024-02-29")),
            ("31 août 2026", Some("2026-08-31")),
            ("29 février 2100", None),
            ("31 février 2025", None),
            ("1 unknown 2025", None),
        ] {
            let html = format!("Version 1 du {input} <a href='tool.zip'>");
            let date = parse_section(&html).map(|info| info.date.to_string());
            assert_eq!(date.as_deref(), expected, "{input}");
        }
    }

    #[test]
    fn rejects_non_downloads() {
        for href in [
            "javascript:dsn.zip",
            "ftp://example.com/a.exe",
            "page?q=a.zip",
        ] {
            assert!(
                parse_section(&format!("Version 1 du 28 février 2025 <a href='{href}'>")).is_none()
            );
        }
    }
}
