//! What a plugin says about bringing people's music over from another service (`import` in its `plugin.json`): links it
//! reads, and an account people sign in to. `docs/writing-plugins.md` has the agreement.

use serde_json::Value;

/// The word in `does`.
pub const IMPORT: &str = "import";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Import {
    /// Links to these websites are for it, and `scheme:` addresses like `spotify:playlist:…`.
    pub hosts: Vec<String>,
    pub schemes: Vec<String>,
    /// How such a link looks.
    pub example: Option<String>,
    pub account: Option<Account>,
    /// What was left out, and why.
    pub troubles: Vec<String>,
}

/// People sign in on the service's own page and Mint reads what they choose there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account {
    /// The only website Mint sends them to for that.
    pub host: String,
    /// Settings of the server without which nobody can sign in.
    pub needs: Vec<String>,
}

fn host(given: &Value) -> Option<String> {
    let host = given.as_str()?;
    let part = |part: &str| !part.is_empty() && part.len() <= 63 && !part.starts_with('-') && !part.ends_with('-') && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    (host.len() <= 253 && host.contains('.') && host.split('.').all(part) && !host.bytes().all(|b| b.is_ascii_digit() || b == b'.')).then(|| host.to_owned())
}

fn scheme(given: &Value) -> Option<String> {
    let scheme = given.as_str()?;
    (scheme.len() <= 30 && !matches!(scheme, "http" | "https" | "file" | "data") && scheme.starts_with(|c: char| c.is_ascii_lowercase()) && scheme.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')).then(|| scheme.to_owned())
}

impl Import {
    pub fn read(given: &Value) -> Self {
        let mut import = Self::default();
        let mut list = |name: &str, read: fn(&Value) -> Option<String>| {
            let entries = given[name].as_array().map(Vec::as_slice).unwrap_or_default();
            let good: Vec<String> = entries.iter().take(20).filter_map(read).collect();
            if good.len() != entries.len() || !(given[name].is_null() || given[name].is_array()) {
                import.troubles.push(format!("import: {name} has something that Mint can't use"));
            }
            good
        };
        let (hosts, schemes) = (list("hosts", host), list("schemes", scheme));
        (import.hosts, import.schemes) = (hosts, schemes);
        import.example = given["example"].as_str().map(str::trim).filter(|text| !text.is_empty() && crate::shows_well(text, 200)).map(str::to_owned);
        let account = &given["account"];
        if !account.is_null() {
            match host(&account["host"]) {
                Some(host) => {
                    let needs = account["needs"].as_array().into_iter().flatten().filter_map(Value::as_str).take(10).map(str::to_owned).collect();
                    import.account = Some(Account { host, needs });
                }
                None => import.troubles.push("import: account needs the \"host\" where people sign in".into()),
            }
        }
        if import.hosts.is_empty() && import.schemes.is_empty() && import.account.is_none() {
            import.troubles.push("import: it names neither links nor an account".into());
        }
        import
    }

    pub fn reads_links(&self) -> bool {
        !self.hosts.is_empty() || !self.schemes.is_empty()
    }

    /// What people agree to.
    pub fn asks(&self) -> Vec<String> {
        let links = self.hosts.iter().map(|host| format!("links:{host}"));
        links.chain(self.account.iter().map(|account| format!("signs-in:{}", account.host))).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn it_takes_websites_and_an_account_and_nothing_else() {
        let import = Import::read(&json!({"hosts": ["open.example.com"], "schemes": ["example"], "example": " https://open.example.com/list/… ", "account": {"host": "accounts.example.com", "needs": ["client_id"]}}));
        assert_eq!(import.troubles, [""; 0]);
        assert!(import.reads_links() && import.example.as_deref() == Some("https://open.example.com/list/…"));
        assert_eq!(import.account, Some(Account { host: "accounts.example.com".into(), needs: vec!["client_id".into()] }));
        assert_eq!(import.asks(), ["links:open.example.com", "signs-in:accounts.example.com"]);
        for bad in [json!({}), json!({"hosts": ["https://x.com"]}), json!({"hosts": ["localhost"]}), json!({"hosts": ["127.0.0.1"]}), json!({"hosts": ["a.com/b"]}), json!({"schemes": ["file"]}), json!({"hosts": "x.com"}), json!({"hosts": ["x.com"], "account": {}})] {
            assert!(!Import::read(&bad).troubles.is_empty(), "{bad}");
        }
    }
}
