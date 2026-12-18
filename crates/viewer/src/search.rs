//! Turn ordinary filter fields into an upstream query.
//!
//! The upstream grammar quotes a phrase with `"` and has no escape character
//! inside those quotes. A GUI value that contains a quote therefore cannot be
//! represented safely: it is rejected instead of being allowed to inject an
//! operator. Everything else is passed through verbatim, so a literal colon,
//! dash or `OR` inside a value stays part of that value.

/// Build one `field:value` term.
///
/// Returns `Ok(None)` for an empty value. A value with whitespace is quoted so
/// the upstream parser reads it as one phrase.
pub fn field_term(field: &str, value: &str) -> Result<Option<String>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.contains('"') {
        return Err(format!(
            "{field} cannot contain a double quote; remove it or use the advanced search field."
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{field} cannot contain control characters."));
    }
    if value.chars().any(char::is_whitespace) {
        Ok(Some(format!("{field}:\"{value}\"")))
    } else {
        Ok(Some(format!("{field}:{value}")))
    }
}

/// Build a date or size filter, whose value must stay one unquoted token.
pub fn filter_term(field: &str, value: &str) -> Result<Option<String>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    if value.contains('"') || value.chars().any(char::is_whitespace) {
        return Err(format!(
            "{field} must be one value without spaces or quotes."
        ));
    }
    if value.chars().any(char::is_control) {
        return Err(format!("{field} cannot contain control characters."));
    }
    Ok(Some(format!("{field}:{value}")))
}

/// Combine filled filter fields into one query, in the given order.
///
/// A caller that also filters on attachments appends `has:attachment`
/// itself, as the filter panel does.
pub fn build_query(fields: &[(&str, &str)]) -> Result<String, String> {
    let mut terms = Vec::new();
    for (field, value) in fields {
        let term = match *field {
            "after" | "before" | "size" => filter_term(field, value)?,
            _ => field_term(field, value)?,
        };
        if let Some(term) = term {
            terms.push(term);
        }
    }
    Ok(terms.join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_with_spaces_becomes_one_phrase() {
        assert_eq!(
            field_term("subject", "January invoice").expect("term"),
            Some("subject:\"January invoice\"".to_string())
        );
    }

    #[test]
    fn a_literal_colon_dash_or_word_is_not_an_operator() {
        assert_eq!(
            field_term("subject", "re: budget").expect("term"),
            Some("subject:\"re: budget\"".to_string())
        );
        assert_eq!(
            field_term("from", "-not-an-operator").expect("term"),
            Some("from:-not-an-operator".to_string())
        );
        assert_eq!(
            field_term("subject", "OR").expect("term"),
            Some("subject:OR".to_string())
        );
    }

    #[test]
    fn a_quote_is_rejected_rather_than_reinterpreted() {
        let error = field_term("from", "alice\" OR subject:invoice").expect_err("rejected");
        assert!(error.contains("double quote"), "got {error:?}");
    }

    #[test]
    fn date_and_size_fields_do_not_accept_spaces() {
        assert!(filter_term("after", "2024 01 01").is_err());
        assert!(filter_term("size", "> 1mb").is_err());
        assert_eq!(
            filter_term("after", "2024-01-01").expect("term"),
            Some("after:2024-01-01".to_string())
        );
    }

    #[test]
    fn filled_fields_combine_with_and_in_order() {
        let query = build_query(&[
            ("from", "Alice"),
            ("subject", ""),
            ("body", "contract signed"),
        ])
        .expect("query");
        let query = format!("{query} has:attachment");
        assert_eq!(query, "from:Alice body:\"contract signed\" has:attachment");
        assert!(mbox_archive::query_problems(&query).is_empty());
    }
}
