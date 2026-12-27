//! SGMY GitHub release update checker validation logic.
//!
//! Faithful port of `src/update_checker.h`.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{Error, Result};

/// Prefix required on all official Aegisub SGMY Fork release tags.
pub const SGMY_TAG_PREFIX: &str = "Aegisub-SGMY-";

/// Parsed metadata for a validated SGMY GitHub release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Release {
    pub tag: String,
    pub url: String,
    pub name: String,
    pub description: String,
}

/// Returns `true` if `commit` is a 40-character lowercase hexadecimal Git SHA-1 hash.
pub fn is_build_commit(commit: &str) -> bool {
    commit.len() == 40
        && commit
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn optional_string(object: &Map<String, Value>, key: &str) -> Result<String> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(Error::UpdateCheck(format!(
            "Expected string or null for field '{key}'"
        ))),
    }
}

/// Validate and parse a GitHub Releases API JSON object into an optional [`Release`].
///
/// Returns `Ok(None)` for drafts, prereleases, or non-SGMY tags.
/// Returns `Err` for malformed JSON types, invalid SGMY tags, or unexpected `html_url`s.
pub fn parse_release(value: &Value) -> Result<Option<Release>> {
    let object = value
        .as_object()
        .ok_or_else(|| Error::UpdateCheck("Release JSON must be an object".into()))?;

    let draft = object
        .get("draft")
        .and_then(Value::as_bool)
        .ok_or_else(|| Error::UpdateCheck("Missing or invalid 'draft' boolean".into()))?;
    let prerelease = object
        .get("prerelease")
        .and_then(Value::as_bool)
        .ok_or_else(|| Error::UpdateCheck("Missing or invalid 'prerelease' boolean".into()))?;
    if draft || prerelease {
        return Ok(None);
    }

    let tag = object
        .get("tag_name")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::UpdateCheck("Missing or invalid 'tag_name' string".into()))?;

    if !tag.starts_with(SGMY_TAG_PREFIX) {
        return Ok(None);
    }
    if tag.len() == SGMY_TAG_PREFIX.len()
        || !tag
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
    {
        return Err(Error::UpdateCheck("Invalid SGMY release tag".into()));
    }

    let expected_url = format!("https://github.com/samgum/Aegisub/releases/tag/{tag}");
    let html_url = object
        .get("html_url")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::UpdateCheck("Missing or invalid 'html_url' string".into()))?;
    if html_url != expected_url {
        return Err(Error::UpdateCheck("Unexpected SGMY release URL".into()));
    }

    let mut name = optional_string(object, "name")?;
    if name.is_empty() {
        name = tag.to_string();
    }
    let description = optional_string(object, "body")?;

    Ok(Some(Release {
        tag: tag.to_string(),
        url: expected_url,
        name,
        description,
    }))
}

/// Evaluate a GitHub Compare API JSON response (`base...head`) to determine whether the
/// remote release is strictly newer than the running build.
pub fn is_newer_release(comparison: &Value) -> Result<bool> {
    let object = comparison
        .as_object()
        .ok_or_else(|| Error::UpdateCheck("Comparison JSON must be an object".into()))?;
    let status = object
        .get("status")
        .and_then(Value::as_str)
        .ok_or_else(|| Error::UpdateCheck("Missing or invalid 'status' string".into()))?;

    match status {
        "ahead" => {
            let ahead_by = object
                .get("ahead_by")
                .and_then(Value::as_i64)
                .ok_or_else(|| {
                    Error::UpdateCheck("Missing or invalid 'ahead_by' integer".into())
                })?;
            Ok(ahead_by > 0)
        }
        "behind" | "identical" | "diverged" => Ok(false),
        _ => Err(Error::UpdateCheck(
            "Invalid GitHub comparison status".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn build_commit_validation() {
        assert!(is_build_commit("0123456789abcdef0123456789abcdef01234567"));
        assert!(!is_build_commit("0123456789ABCDEF0123456789abcdef01234567")); // uppercase invalid
        assert!(!is_build_commit("0123456789abcdef")); // too short
        assert!(!is_build_commit("g123456789abcdef0123456789abcdef01234567")); // non-hex
    }

    #[test]
    fn release_parsing_and_security_checks() {
        let valid = json!({
            "draft": false,
            "prerelease": false,
            "tag_name": "Aegisub-SGMY-3.5.1",
            "html_url": "https://github.com/samgum/Aegisub/releases/tag/Aegisub-SGMY-3.5.1",
            "name": null,
            "body": "Release notes"
        });
        let rel = parse_release(&valid).unwrap().unwrap();
        assert_eq!(rel.tag, "Aegisub-SGMY-3.5.1");
        assert_eq!(rel.name, "Aegisub-SGMY-3.5.1");
        assert_eq!(rel.description, "Release notes");

        // Draft/prerelease/other tag skipped
        let draft = json!({"draft": true, "prerelease": false, "tag_name": "Aegisub-SGMY-3.5.1", "html_url": ""});
        assert!(parse_release(&draft).unwrap().is_none());

        let other = json!({"draft": false, "prerelease": false, "tag_name": "v3.5.1", "html_url": ""});
        assert!(parse_release(&other).unwrap().is_none());

        // Invalid tag / spoofed URL rejected with Err
        let bad_tag = json!({"draft": false, "prerelease": false, "tag_name": "Aegisub-SGMY-../evil", "html_url": ""});
        assert!(parse_release(&bad_tag).is_err());

        let bad_url = json!({
            "draft": false,
            "prerelease": false,
            "tag_name": "Aegisub-SGMY-3.5.1",
            "html_url": "https://evil.example/release"
        });
        assert!(parse_release(&bad_url).is_err());
    }

    #[test]
    fn newer_release_comparison() {
        assert!(is_newer_release(&json!({"status": "ahead", "ahead_by": 3})).unwrap());
        assert!(!is_newer_release(&json!({"status": "ahead", "ahead_by": 0})).unwrap());
        assert!(!is_newer_release(&json!({"status": "behind", "ahead_by": 0})).unwrap());
        assert!(!is_newer_release(&json!({"status": "identical", "ahead_by": 0})).unwrap());
        assert!(!is_newer_release(&json!({"status": "diverged", "ahead_by": 5})).unwrap());
        assert!(is_newer_release(&json!({"status": "unknown"})).is_err());
    }
}
