//! Selling memberships with Stripe. Off unless `billing.enabled` is on. Taking real money can't go together with
//! imports: those can bring any recording, and nobody may sell other people's. With Stripe's test key
//! nothing is sold, so both can be on to try it. What is sold, for how much and under which terms is decided in Mint's
//! admin portal; only the switch and the keys are here.

use anyhow::{bail, Context, Result};
use serde_json::Value;

use crate::{
    assistant::{ask_secret, call},
    config::{self, Secrets, Settings},
    paths::Home,
};

pub const KEY: &str = "MINT_STRIPE_KEY";
pub const WEBHOOK: &str = "MINT_STRIPE_WEBHOOK";
const API: &str = "https://api.stripe.com/v1";
/// The version Mint reads Stripe's answers in.
const VERSION: &str = "2024-06-20";
const EVENTS: [&str; 6] = [
    "checkout.session.completed", "customer.subscription.created", "customer.subscription.updated", "customer.subscription.deleted",
    "invoice.paid", "invoice.payment_failed",
];
pub const CONFLICT: &str = "billing.enabled and features.imports can't both be on with a live Stripe key. Imports can bring songs you have no rights to, and selling those is copyright infringement. \
Use a test key (sk_test_...) to try billing, or turn imports off and only sell music you have the rights to";

/// A key that isn't surely a test key takes real money.
fn live(key: &str) -> bool {
    !key.is_empty() && !["sk_test_", "rk_test_"].iter().any(|start| key.starts_with(start))
}

pub fn check(settings: &Settings, key: &str) -> Result<()> {
    if settings.billing.enabled && settings.features.imports && live(key) {
        bail!("{CONFLICT}");
    }
    Ok(())
}

fn said(answer: &Value) -> &str {
    answer["error"]["message"].as_str().unwrap_or("no reason given")
}

pub fn login(home: &Home) -> Result<()> {
    let settings = Settings::load_or_default(home)?;
    let origin = settings.public_origin();
    if !origin.starts_with("https://") {
        bail!("people can only pay on a Mint with a public https address. Set server.domain, or a tunnel, first");
    }
    println!("Mint uses your own Stripe account. Open https://dashboard.stripe.com/apikeys and copy the secret key.");
    println!("Begin with the test key (sk_test_...): everything works, and no real money moves.\n");
    let key = ask_secret("Secret key (it isn't shown):")?;
    if !["sk_test_", "sk_live_", "rk_test_", "rk_live_"].iter().any(|start| key.starts_with(start)) {
        bail!("a secret key starts with sk_test_ or sk_live_");
    }
    let selling = config::set_value(&settings, "billing.enabled", "on")?;
    check(&selling, &key)?;
    let (status, account) = call(&format!("{API}/account"), &key, None)?;
    if status != 200 {
        bail!("Stripe refused the key: {}", said(&account));
    }
    let mut secrets = Secrets::load_or_create(home)?;
    // Mint listens at one address, so an older connection of the same account to it is replaced.
    let address = format!("{origin}/api/billing/webhook");
    let (_, list) = call(&format!("{API}/webhook_endpoints?limit=100"), &key, None)?;
    for old in list["data"].as_array().into_iter().flatten().filter(|old| old["url"] == address.as_str()) {
        if let Some(id) = old["id"].as_str().filter(|id| id.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')) {
            crate::assistant::send(&format!("{API}/webhook_endpoints/{id}"), &key, "DELETE", &[])?;
        }
    }
    let mut form = vec![("url", address.as_str()), ("api_version", VERSION), ("description", "Mint memberships")];
    form.extend(EVENTS.iter().map(|event| ("enabled_events[]", *event)));
    let (status, made) = crate::assistant::send(&format!("{API}/webhook_endpoints"), &key, "POST", &form)?;
    if status != 200 {
        bail!("Stripe couldn't connect to {address}: {}", said(&made));
    }
    let secret = made["secret"].as_str().context("Stripe sent no secret")?;
    secrets.keep(home, KEY, &key)?;
    secrets.keep(home, WEBHOOK, secret)?;
    selling.save(home)?;
    let name = account["settings"]["dashboard"]["display_name"].as_str().or_else(|| account["business_profile"]["name"].as_str()).unwrap_or("your account");
    println!("\nConnected to {name}{}.", if live(&key) { "" } else { " in test mode" });
    println!("Run `mint restart`, then open Admin portal > Plans. Nothing is sold until you press Open there.");
    Ok(())
}

pub fn logout(home: &Home) -> Result<()> {
    let settings = Settings::load_or_default(home)?;
    let mut secrets = Secrets::load_or_create(home)?;
    secrets.keep(home, KEY, "")?;
    secrets.keep(home, WEBHOOK, "")?;
    config::set_value(&settings, "billing.enabled", "off")?.save(home)?;
    println!("Mint sells nothing any more, and its Stripe keys are deleted. Run `mint restart`.");
    println!("Memberships that are running go on charging until you cancel them at https://dashboard.stripe.com/subscriptions.");
    Ok(())
}

pub fn status(home: &Home) -> Result<()> {
    let settings = Settings::load_or_default(home)?;
    let secrets = Secrets::load_or_create(home)?;
    let key = secrets.get(KEY);
    if !settings.billing.enabled || key.is_empty() {
        println!("Mint sells nothing. To sell memberships, run `mint billing login`.");
        if settings.features.imports {
            println!("A test key works as it is. A live key needs features.imports to be off: nobody may sell what it brings in.");
        }
        return Ok(());
    }
    let (status, account) = call(&format!("{API}/account"), key, None)?;
    if status != 200 {
        bail!("Stripe refuses the key: {}. Run `mint billing login` again", said(&account));
    }
    println!("Stripe is connected{}.", if live(key) { "" } else { " in test mode, so no real money moves" });
    if account["charges_enabled"] != true {
        println!("Stripe doesn't let this account take payments yet. Its dashboard says what is missing.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mint_sells_nothing_until_asked_and_never_what_it_imported() {
        let home = Home { root: std::env::temp_dir().join(format!("mint-billing-{}", std::process::id())) };
        home.ensure_layout().unwrap();
        let settings = Settings::default();
        assert!(!settings.billing.enabled && settings.features.imports);
        let both = config::set_value(&settings, "billing.enabled", "on").unwrap();
        both.save(&home).unwrap();
        let mut secrets = Secrets::load_or_create(&home).unwrap();
        for key in ["sk_test_x", "rk_test_x"] {
            secrets.keep(&home, KEY, key).unwrap();
            both.save(&home).unwrap();
        }
        for key in ["sk_live_x", "rk_live_x", "sk_live_x_test_", "something"] {
            secrets.keep(&home, KEY, key).unwrap();
            assert!(both.save(&home).unwrap_err().to_string().contains("copyright"), "{key}");
        }
        config::set_value(&both, "features.imports", "off").unwrap().save(&home).unwrap();
        config::set_value(&both, "billing.enabled", "off").unwrap().save(&home).unwrap();
        let _ = std::fs::remove_dir_all(&home.root);
    }
}
