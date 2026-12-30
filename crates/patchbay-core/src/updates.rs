//! Finding out whether there is a newer version. Nothing is downloaded or installed: the user is
//! told, and can open the release page. GitHub is asked only when the user wants that.

use serde::Serialize;
use serde_json::Value;

use crate::error::{AppError, Code, Result};

/// Where releases are listed. Constant, so nothing about the user or their servers is sent.
pub const LATEST: &str = "https://api.github.com/repos/ips610/patchbay/releases/latest";
const PAGES: &str = "https://github.com/ips610/patchbay/releases/";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Release {
    pub version: String,
    pub url: String,
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut n = version.trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let all = [n.next()??, n.next()??, n.next()??];
    n.next().is_none().then_some(all)
}

/// Reads GitHub's answer. None means there is nothing newer than `current`.
pub fn newer(answer: &str, current: &str) -> Result<Option<Release>> {
    let odd = || AppError::new(Code::Internal, "GitHub did not say which version is the newest.").hint("Try again later.");
    let v: Value = serde_json::from_str(answer).map_err(|_| odd())?;
    let Some(tag) = v["tag_name"].as_str() else {
        // No release has been published.
        return if v["message"] == "Not Found" { Ok(None) } else { Err(odd()) };
    };
    let there = numbers(tag).ok_or_else(odd)?;
    let url = v["html_url"].as_str().filter(|u| u.starts_with(PAGES)).ok_or_else(odd)?;
    let version = tag.trim_start_matches('v').to_string();
    Ok((Some(there) > numbers(current)).then(|| Release { version, url: url.into() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(tag: &str, url: &str) -> String {
        serde_json::json!({ "tag_name": tag, "html_url": url }).to_string()
    }

    #[test]
    fn only_newer_versions_count() {
        let url = format!("{PAGES}tag/v0.10.0");
        let found = newer(&answer("v0.10.0", &url), "0.9.3").unwrap().unwrap();
        assert_eq!((found.version.as_str(), found.url), ("0.10.0", url.clone()));
        assert_eq!(newer(&answer("v0.10.0", &url), "0.10.0").unwrap(), None);
        assert_eq!(newer(&answer("v0.10.0", &url), "1.0.0").unwrap(), None);
        assert_eq!(newer(r#"{"message":"Not Found"}"#, "0.1.0").unwrap(), None);
    }

    #[test]
    fn odd_answers_are_not_taken_for_up_to_date() {
        for bad in ["", "<html>", "{}", r#"{"message":"API rate limit exceeded"}"#, &answer("nightly", PAGES), &answer("v9.0.0", "https://example.com/x")] {
            assert!(newer(bad, "0.1.0").is_err(), "{bad}");
        }
    }
}
