//! Help → Freehold Vector Help…: the one link Freehold's build keeps (the community, website, app page and
//! repository links are gone). The command returns the URL; the frontend opens
//! it.

use serde_json::{Value, json};

use super::{CommandSpec, Result, always, cmd};

/// Freehold's help page.
pub const HELP_URL: &str = "https://mata.network/help";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "help.help", "Freehold Vector Help…", ["Help"], None, "{} → {url} Freehold's help page", always, |_, _| url(HELP_URL.into())),
        cmd!(query "help.links", "Links", [], None, "{} → {help}", always, |_, _| Ok(json!({ "help": HELP_URL }))),
    ]
}

fn url(u: String) -> Result<Value> {
    Ok(json!({ "url": u }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Session;

    #[test]
    fn links() {
        let mut s = Session::new();
        assert_eq!(s.execute("help.help", &json!({})).unwrap()["url"], "https://mata.network/help");
        assert_eq!(s.execute("help.links", &json!({})).unwrap()["help"], "https://mata.network/help");
        for gone in [concat!("help.dis", "cord"), "help.website", "help.appPage", "help.github"] {
            assert!(s.execute(gone, &json!({})).is_err(), "{gone} is gone in Freehold's build");
        }
    }
}
