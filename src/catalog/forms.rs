//! Encode successful HTML form controls in document order, including hidden defaults.
use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result, bail, ensure};
use ego_tree::NodeId;
use reqwest::Method;
use scraper::ElementRef;
use url::Url;

use super::Page;
use crate::{agent::Action, config::Args};

pub struct Submission {
    pub method: Method,
    pub url: Url,
    pub fields: Vec<(String, String)>,
}

fn kind(node: ElementRef<'_>) -> String {
    node.attr("type")
        .unwrap_or(if node.value().name() == "button" {
            "submit"
        } else {
            "text"
        })
        .to_ascii_lowercase()
}

fn owner<'a>(page: &'a Page, node: ElementRef<'a>) -> Option<ElementRef<'a>> {
    if let Some(id) = node.attr("form") {
        page.document
            .root_element()
            .descendent_elements()
            .find(|e| e.value().name() == "form" && e.attr("id") == Some(id))
    } else {
        node.ancestors()
            .filter_map(ElementRef::wrap)
            .find(|e| e.value().name() == "form")
    }
}

fn disabled(node: ElementRef<'_>) -> bool {
    if node.attr("disabled").is_some() {
        return true;
    }
    node.ancestors()
        .filter_map(ElementRef::wrap)
        .filter(|e| e.value().name() == "fieldset" && e.attr("disabled").is_some())
        .any(|fieldset| {
            let legend = fieldset
                .child_elements()
                .find(|e| e.value().name() == "legend");
            !legend.is_some_and(|l| node.ancestors().any(|a| a.id() == l.id()))
        })
}

pub fn submission(page: &Page, action: &Action, args: &Args) -> Result<Submission> {
    let mut overrides = HashMap::new();
    let button = match action {
        Action::OpenJson { .. } | Action::ReadSource { .. } | Action::GetData { .. } => {
            bail!("expected a form action")
        }
        Action::Search { fields, submit } => {
            for field in fields {
                let node = page.element(field.id)?;
                ensure!(
                    matches!(node.value().name(), "select" | "textarea")
                        || (node.value().name() == "input"
                            && matches!(
                                kind(node).as_str(),
                                "text"
                                    | "search"
                                    | "email"
                                    | "url"
                                    | "date"
                                    | "month"
                                    | "datetime-local"
                                    | "number"
                                    | "radio"
                                    | "checkbox"
                            )),
                    "expected a search control at #{}",
                    field.id
                );
                overrides.insert(node.id(), field.value.as_str());
            }
            *submit
        }
        Action::Login {
            username,
            password,
            submit,
        } => {
            let user = page.element(*username)?;
            let pass = page.element(*password)?;
            ensure!(
                user.value().name() == "input"
                    && matches!(kind(user).as_str(), "text" | "email" | "tel")
                    && pass.value().name() == "input"
                    && kind(pass) == "password",
                "invalid login controls"
            );
            overrides.insert(
                user.id(),
                args.username
                    .as_deref()
                    .context("catalog requires a username")?,
            );
            overrides.insert(
                pass.id(),
                args.password
                    .as_deref()
                    .context("catalog requires a password")?,
            );
            Some(*submit)
        }
    };
    let button = button.map(|id| page.element(id)).transpose()?;
    if let Some(node) = button {
        ensure!(
            matches!(node.value().name(), "button" | "input")
                && kind(node) == "submit"
                && !disabled(node),
            "catalog search incomplete: the selected control has no HTTP submit action"
        );
    }
    let anchor = match action {
        Action::Search { fields, .. } if button.is_none() => {
            fields.first().and_then(|f| page.element(f.id).ok())
        }
        _ => button,
    }
    .context("a search action requires a field or submit button")?;
    let form =
        owner(page, anchor).context("catalog search incomplete: control has no HTTP form")?;
    let mut selected_radios = HashSet::new();
    for (id, value) in &overrides {
        let node = page
            .document
            .tree
            .get(*id)
            .and_then(ElementRef::wrap)
            .context("missing form control")?;
        ensure!(
            owner(page, node) == Some(form)
                && !disabled(node)
                && node.attr("name").is_some_and(|s| !s.is_empty()),
            "field must be an enabled named control in the same form"
        );
        if kind(node) == "radio" && *value == "true" {
            ensure!(
                selected_radios.insert(node.attr("name").context("radio requires a name")?),
                "a radio group accepts only one selection"
            );
        }
    }
    let attr = |submit_attr, form_attr| {
        button
            .and_then(|b| b.attr(submit_attr))
            .or_else(|| form.attr(form_attr))
    };
    let method = match attr("formmethod", "method")
        .unwrap_or("get")
        .to_ascii_lowercase()
        .as_str()
    {
        "get" => Method::GET,
        "post" => Method::POST,
        _ => bail!("unsupported form method"),
    };
    ensure!(
        !matches!(action, Action::Login { .. }) || method == Method::POST,
        "login requires a POST form"
    );
    if method == Method::POST {
        ensure!(
            attr("formenctype", "enctype")
                .unwrap_or("application/x-www-form-urlencoded")
                .eq_ignore_ascii_case("application/x-www-form-urlencoded"),
            "unsupported POST form encoding"
        );
    }
    let mut url = match attr("formaction", "action").map(str::trim) {
        None | Some("") => page.url.clone(),
        Some(target) => page.base.join(target)?,
    };
    url.set_fragment(None);
    if method == Method::GET {
        url.set_query(None);
    }
    let fields = successful_controls(page, form, button, &overrides, &selected_radios)?;
    Ok(Submission {
        method,
        url,
        fields,
    })
}

fn successful_controls(
    page: &Page,
    form: ElementRef<'_>,
    button: Option<ElementRef<'_>>,
    overrides: &HashMap<NodeId, &str>,
    selected_radios: &HashSet<&str>,
) -> Result<Vec<(String, String)>> {
    let mut fields = Vec::new();
    for node in page.document.root_element().descendent_elements() {
        let Some(name) = node.attr("name").filter(|s| !s.is_empty()) else {
            continue;
        };
        if !matches!(
            node.value().name(),
            "input" | "select" | "textarea" | "button"
        ) || disabled(node)
            || owner(page, node) != Some(form)
        {
            continue;
        }
        let value = overrides.get(&node.id()).copied();
        let default = node.attr("value").unwrap_or("");
        let values = match node.value().name() {
            "select" => selected(node, value)?,
            "textarea" => vec![
                value
                    .map(str::to_owned)
                    .unwrap_or_else(|| node.text().collect()),
            ],
            "button" | "input" => match kind(node).as_str() {
                "button" | "reset" | "image" | "file" => continue,
                "submit" if Some(node) != button => continue,
                "checkbox" | "radio" => {
                    let checked = match value {
                        Some("true") => true,
                        Some("false") => false,
                        Some(_) => bail!("checkbox and radio fields require true or false"),
                        None => {
                            node.attr("checked").is_some()
                                && !(kind(node) == "radio" && selected_radios.contains(name))
                        }
                    };
                    if !checked {
                        continue;
                    }
                    vec![node.attr("value").unwrap_or("on").to_owned()]
                }
                _ => vec![value.unwrap_or(default).to_owned()],
            },
            _ => continue,
        };
        fields.extend(values.into_iter().map(|v| (name.to_owned(), v)));
    }
    Ok(fields)
}

fn selected(node: ElementRef<'_>, value: Option<&str>) -> Result<Vec<String>> {
    let options: Vec<_> = node
        .descendent_elements()
        .filter(|e| {
            e.value().name() == "option"
                && !disabled(*e)
                && !e
                    .ancestors()
                    .filter_map(ElementRef::wrap)
                    .any(|p| p.value().name() == "optgroup" && p.attr("disabled").is_some())
        })
        .map(|e| {
            (
                e.attr("value")
                    .map(str::to_owned)
                    .unwrap_or_else(|| e.text().collect::<String>().trim().to_owned()),
                e.attr("selected").is_some(),
            )
        })
        .collect();
    if let Some(value) = value {
        ensure!(
            options.iter().any(|(v, _)| v == value),
            "selected option is unavailable"
        );
        return Ok(vec![value.to_owned()]);
    }
    let mut selected: Vec<_> = options
        .iter()
        .filter(|(_, active)| *active)
        .map(|(v, _)| v.clone())
        .collect();
    if node.attr("multiple").is_none() {
        return Ok(selected
            .pop()
            .or_else(|| options.first().map(|o| o.0.clone()))
            .into_iter()
            .collect());
    }
    Ok(selected)
}
