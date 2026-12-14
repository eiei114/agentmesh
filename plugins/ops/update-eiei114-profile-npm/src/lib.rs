//! Offline Markdown formatting for already collected (and ranked) npm rows.

use std::fmt::Write as _;

use agentmesh_ops_kit::OpsError;
use serde::Deserialize;
use serde_json::Value;
use time::{macros::format_description, Date};

#[derive(Deserialize)]
struct PackageRow {
    name: String,
    description: String,
    downloads: Option<i64>,
    published: bool,
}

#[derive(Deserialize)]
struct Request {
    rows: Vec<PackageRow>,
    as_of: String,
    maintainer: String,
    top_n: i64,
    period: String,
}

/// Render a JSON request to a Markdown string, without collecting or sorting rows.
pub fn handle(request: Value) -> Result<Value, OpsError> {
    // Serde's type errors may quote the rejected input value.
    let request: Request = serde_json::from_value(request)
        .map_err(|_| OpsError::invalid_request("invalid render request"))?;
    let date = Date::parse(&request.as_of, format_description!("[year]-[month]-[day]"));
    if !request.as_of.starts_with(|ch: char| ch.is_ascii_digit())
        || request.as_of.len() != 10
        || !date.is_ok_and(|date| date.year() > 0)
    {
        return Err(OpsError::invalid_request("as_of must be a YYYY-MM-DD date"));
    }
    Ok(Value::String(render_section(&request)))
}

fn period_labels(period: &str) -> (&str, &str, &str, &str) {
    match period {
        "last-month" => ("last-30-day", "last 30 days", "last 30d", "dm"),
        "last-year" => ("last-365-day", "last 365 days", "last 365d", "dy"),
        _ => (period, period, period, "dm"),
    }
}

// urllib.parse.quote(name, safe=""): only RFC 3986 unreserved bytes stay literal.
fn quote_package(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            write!(encoded, "%{byte:02X}").expect("writing to String cannot fail");
        }
    }
    encoded
}

fn npm_link(encoded: &str) -> String {
    format!("https://www.npmjs.com/package/{encoded}")
}

fn badge_url(encoded: &str, badge_kind: &str) -> String {
    format!("https://img.shields.io/npm/{badge_kind}/{encoded}?style=flat-square&label=Downloads")
}

fn format_downloads(value: i128) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut grouped = String::new();
    if value < 0 {
        grouped.push('-');
    }
    for (index, digit) in digits.bytes().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(char::from(digit));
    }
    grouped
}

fn table_row(row: &PackageRow, downloads: i64, badge_kind: &str) -> String {
    let encoded = quote_package(&row.name);
    let link = npm_link(&encoded);
    let badge = badge_url(&encoded, badge_kind);
    let count = format_downloads(downloads.into());
    format!(
        "| [`{}`]({link}) | {} | **{count}** [![npm downloads]({badge})]({link}) |",
        row.name, row.description
    )
}

fn render_section(request: &Request) -> String {
    let Request {
        rows,
        as_of,
        maintainer,
        top_n,
        period,
    } = request;
    let (fig_label, window_label, col_label, badge_kind) = period_labels(period);
    let mut published = Vec::new();
    let mut unavailable = Vec::new();
    let mut total = 0i128;
    for row in rows {
        match row.downloads {
            Some(count) if row.published => {
                total += i128::from(count);
                published.push(table_row(row, count, badge_kind));
            }
            _ => unavailable.push(format!("- `{}` — {}", row.name, row.description)),
        }
    }
    // Match Python's [:top_n], including negative ends and values beyond the list.
    let magnitude = usize::try_from(top_n.unsigned_abs()).unwrap_or(usize::MAX);
    let top_len = if *top_n < 0 {
        published.len().saturating_sub(magnitude)
    } else {
        magnitude.min(published.len())
    };
    let total = format_downloads(total);
    let header = format!("| Package | What it does | Downloads ({col_label}) |");
    let mut lines = vec![
        "## npm packages".into(),
        String::new(),
        format!(
            "Download counts are npm {fig_label} figures as of {as_of}, sorted descending. \
             Badges use npm data via Shields.io. Package list reflects packages currently maintained by \
             [{maintainer} on npm](https://www.npmjs.com/~{maintainer})."
        ),
        String::new(),
        format!(
            "**Portfolio snapshot:** {} published packages · **{total}** total {window_label} downloads.",
            published.len()
        ),
        String::new(),
        format!("### Top {top_n} ({window_label})"),
        String::new(),
        header.clone(),
        "|---|---|---|".into(),
    ];
    lines.extend_from_slice(&published[..top_len]);
    lines.extend([
        String::new(),
        "<details>".into(),
        "<summary>All published packages</summary>".into(),
        String::new(),
        header,
        "|---|---|---|".into(),
    ]);
    lines.extend(published);
    if !unavailable.is_empty() {
        lines.extend([
            String::new(),
            "Unpublished or download-unavailable packages:".into(),
            String::new(),
        ]);
        lines.extend(unavailable);
    }
    lines.extend([String::new(), "</details>".into(), String::new()]);
    lines.join("\n")
}
