//! Request-level model combo prefix parsing (`combo/<profile>` and `combo/<profile>:<model>`).

/// Parse a `combo/<profile>` or `combo/<profile>:<model>` virtual model identifier.
/// Returns `None` for ordinary model names or malformed empty segments.
pub fn parse_combo_model(raw: &str) -> Option<(&str, Option<&str>)> {
    let rest = raw.trim().strip_prefix("combo/")?;
    if let Some((profile, model)) = rest.split_once(':') {
        let p = profile.trim();
        let m = model.trim();
        if p.is_empty() || m.is_empty() {
            return None;
        }
        Some((p, Some(m)))
    } else {
        let p = rest.trim();
        if p.is_empty() {
            return None;
        }
        Some((p, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_combo_model_handles_plain_and_qualified_names() {
        assert_eq!(parse_combo_model("combo/heavy"), Some(("heavy", None)));
        assert_eq!(
            parse_combo_model("combo/heavy:opus"),
            Some(("heavy", Some("opus")))
        );
        assert_eq!(
            parse_combo_model("combo/heavy:anthropic/claude-opus-4"),
            Some(("heavy", Some("anthropic/claude-opus-4")))
        );
        assert_eq!(parse_combo_model("combo/"), None);
        assert_eq!(parse_combo_model("combo/:opus"), None);
        assert_eq!(parse_combo_model("combo/heavy:"), None);
        assert_eq!(parse_combo_model("claude-sonnet-4"), None);
    }
}
