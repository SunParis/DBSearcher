//! Expose JSON records and data-provided navigation using the same references as HTML.
use serde_json::Value;

use super::page::escape;

pub fn html(data: &Value) -> String {
    let mut html = String::new();
    render(data, "", &mut html);
    html
}

fn render(data: &Value, key: &str, html: &mut String) {
    match data {
        Value::Object(map) => {
            html.push_str("<article><dl>");
            for (name, value) in map {
                html.push_str("<dt>");
                html.push_str(&escape(name));
                html.push_str("</dt><dd>");
                render(value, name, html);
                html.push_str("</dd>");
            }
            html.push_str("</dl></article>");
        }
        Value::Array(values) => {
            html.push_str("<ol>");
            for value in values {
                html.push_str("<li>");
                render(value, key, html);
                html.push_str("</li>");
            }
            html.push_str("</ol>");
        }
        Value::String(value) => {
            let text = escape(value);
            if matches!(
                key.to_ascii_lowercase().as_str(),
                "url" | "href" | "next" | "next_url" | "nextpage" | "next_page"
            ) && !value.trim().is_empty()
            {
                html.push_str(&format!("<a href=\"{text}\">{text}</a>"));
            } else {
                html.push_str(&text);
            }
        }
        primitive => html.push_str(&primitive.to_string()),
    }
}
