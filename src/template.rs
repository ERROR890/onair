//! Small text templates: `{field}` placeholders with a few filters.
//!
//! Presets use these for activity fields. `{{` and `}}` produce literal braces.

use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Template {
    parts: Vec<Part>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    Literal(String),
    Field { name: String, filters: Vec<Filter> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Filter {
    Upper,
    Lower,
    Trim,
    Cut(usize),
}

impl Template {
    /// Parses a template such as `Watching {video|cut:80} on {preset}`.
    pub fn parse(input: &str) -> Result<Template, String> {
        let mut parts = Vec::new();
        let mut literal = String::new();
        let mut chars = input.chars().peekable();

        while let Some(c) = chars.next() {
            match c {
                '{' => {
                    if chars.peek() == Some(&'{') {
                        chars.next();
                        literal.push('{');
                        continue;
                    }
                    if !literal.is_empty() {
                        parts.push(Part::Literal(std::mem::take(&mut literal)));
                    }
                    let mut body = String::new();
                    let mut closed = false;
                    for ch in chars.by_ref() {
                        if ch == '}' {
                            closed = true;
                            break;
                        }
                        if ch == '{' {
                            return Err("unexpected '{' inside a placeholder".into());
                        }
                        body.push(ch);
                    }
                    if !closed {
                        return Err("unclosed '{' in template".into());
                    }
                    parts.push(parse_field(&body)?);
                }
                '}' => {
                    if chars.peek() == Some(&'}') {
                        chars.next();
                        literal.push('}');
                        continue;
                    }
                    return Err("unmatched '}' (use '}}' for a literal brace)".into());
                }
                _ => literal.push(c),
            }
        }
        if !literal.is_empty() {
            parts.push(Part::Literal(literal));
        }
        Ok(Template { parts })
    }

    /// Field names referenced by this template, in order of appearance.
    pub fn fields(&self) -> impl Iterator<Item = &str> {
        self.parts.iter().filter_map(|part| match part {
            Part::Field { name, .. } => Some(name.as_str()),
            Part::Literal(_) => None,
        })
    }

    /// Replaces every placeholder. Unknown fields become an empty string.
    pub fn render(&self, vars: &HashMap<String, String>) -> String {
        let mut out = String::new();
        for part in &self.parts {
            match part {
                Part::Literal(text) => out.push_str(text),
                Part::Field { name, filters } => {
                    let mut value = vars.get(name).cloned().unwrap_or_default();
                    for filter in filters {
                        value = match filter {
                            Filter::Upper => value.to_uppercase(),
                            Filter::Lower => value.to_lowercase(),
                            Filter::Trim => value.trim().to_string(),
                            Filter::Cut(n) => cut_chars(&value, *n),
                        };
                    }
                    out.push_str(&value);
                }
            }
        }
        out
    }
}

fn cut_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_string();
    }
    let keep = max.saturating_sub(3);
    let mut cut: String = value.chars().take(keep).collect();
    cut.push_str("...");
    cut
}

fn parse_field(body: &str) -> Result<Part, String> {
    let mut pieces = body.split('|');
    let name = pieces.next().unwrap_or("").trim();
    let valid_name = !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.as_bytes()[0].is_ascii_digit();
    if !valid_name {
        return Err(format!("invalid placeholder name '{name}'"));
    }

    let mut filters = Vec::new();
    for piece in pieces {
        let filter = piece.trim();
        match filter {
            "upper" => filters.push(Filter::Upper),
            "lower" => filters.push(Filter::Lower),
            "trim" => filters.push(Filter::Trim),
            _ => {
                if let Some(n) = filter.strip_prefix("cut:") {
                    let n: usize = n
                        .parse()
                        .map_err(|_| format!("cut expects a whole number, got '{n}'"))?;
                    if n == 0 || n > 1000 {
                        return Err("cut length must be between 1 and 1000".into());
                    }
                    filters.push(Filter::Cut(n));
                } else {
                    return Err(format!(
                        "unknown filter '{filter}' (use upper, lower, trim or cut:N)"
                    ));
                }
            }
        }
    }
    Ok(Part::Field {
        name: name.to_string(),
        filters,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn renders_literals_and_fields() {
        let t = Template::parse("Watching {video} on {preset}").unwrap();
        let out = t.render(&vars(&[
            ("video", "Rust in 100 seconds"),
            ("preset", "YouTube"),
        ]));
        assert_eq!(out, "Watching Rust in 100 seconds on YouTube");
    }

    #[test]
    fn escapes_braces() {
        let t = Template::parse("{{not a field}} {title} }}").unwrap();
        assert_eq!(t.render(&vars(&[("title", "x")])), "{not a field} x }");
        assert_eq!(t.fields().count(), 1);
    }

    #[test]
    fn filters_apply_in_order() {
        let t = Template::parse("{x|trim|upper|cut:6}").unwrap();
        assert_eq!(t.render(&vars(&[("x", "  hello world  ")])), "HEL...");
    }

    #[test]
    fn cut_keeps_short_values_and_handles_unicode() {
        let short = Template::parse("{x|cut:5}").unwrap();
        assert_eq!(short.render(&vars(&[("x", "hey")])), "hey");
        let long = Template::parse("{x|cut:5}").unwrap();
        assert_eq!(long.render(&vars(&[("x", "abcdefgh")])), "ab...");
        assert_eq!(long.render(&vars(&[("x", "áéíóúñ")])), "áé...");
    }

    #[test]
    fn missing_fields_become_empty() {
        let t = Template::parse("a{nope}b").unwrap();
        assert_eq!(t.render(&HashMap::new()), "ab");
    }

    #[test]
    fn rejects_bad_syntax() {
        for bad in [
            "open {field",
            "double {a{b}}",
            "lonely }",
            "{}",
            "{9lives}",
            "{field|shout}",
            "{field|cut:0}",
            "{field|cut:9999}",
            "{field|cut:many}",
        ] {
            assert!(Template::parse(bad).is_err(), "'{bad}' should not parse");
        }
    }
}
