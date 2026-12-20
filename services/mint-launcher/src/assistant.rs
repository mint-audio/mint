//! Connects Mint's assistant to an AI service: OpenAI, or anything that speaks its chat API, such as OpenRouter or
//! an Ollama on this computer. Nothing shows up in Mint until this is done. The address and the model are settings;
//! the key is kept in `mint.env`.

use std::{
    io::{BufRead as _, IsTerminal as _, Write as _},
    process::{Command, Stdio},
};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::{
    config::{self, Secrets, Settings},
    paths::Home,
};

pub const KEY: &str = "MINT_ASSISTANT_KEY";
const SERVICES: [(&str, &str, bool); 3] = [
    ("OpenAI", "https://api.openai.com/v1", true),
    ("OpenRouter (many models with one key)", "https://openrouter.ai/api/v1", true),
    ("Ollama on this computer (private, needs a strong computer)", "http://127.0.0.1:11434/v1", false),
];

pub fn connected(settings: &Settings) -> bool {
    !settings.assistant.url.trim().is_empty() && !settings.assistant.model.trim().is_empty()
}

fn ask(question: &str) -> Result<String> {
    print!("{question} ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line)? == 0 {
        bail!("nothing was entered");
    }
    Ok(line.trim().to_owned())
}

/// Like `ask`, but the terminal doesn't show what is typed.
pub fn ask_secret(question: &str) -> Result<String> {
    if !std::io::stdin().is_terminal() {
        return ask(question);
    }
    // SAFETY: both calls only read or write the terminal settings passed to them.
    let mut usual: libc::termios = unsafe { std::mem::zeroed() };
    if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut usual) } != 0 {
        return ask(question);
    }
    let mut quiet = usual;
    quiet.c_lflag &= !libc::ECHO;
    unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &quiet) };
    let answer = ask(question);
    unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &usual) };
    println!();
    answer
}

/// The key goes in through curl's standard input, so that other programs can't read it from the command line.
pub fn call(url: &str, key: &str, body: Option<&Value>) -> Result<(u16, Value)> {
    let body = body.map(Value::to_string);
    match &body {
        Some(body) => curl(url, key, &["-H", "Content-Type: application/json", "--data", body]),
        None => curl(url, key, &[]),
    }
}

/// The same with a form, as Stripe wants it.
pub fn send(url: &str, key: &str, method: &str, form: &[(&str, &str)]) -> Result<(u16, Value)> {
    let fields: Vec<String> = form.iter().map(|(name, value)| format!("{name}={value}")).collect();
    let mut args = vec!["-X", method];
    for field in &fields {
        args.extend(["--data-urlencode", field]);
    }
    curl(url, key, &args)
}

fn curl(url: &str, key: &str, args: &[&str]) -> Result<(u16, Value)> {
    if key.contains(['"', '\\']) || key.chars().any(char::is_control) {
        bail!("that doesn't look like an API key");
    }
    let mut command = Command::new("curl");
    command.args(["-sS", "--max-time", "90", "--config", "-", "-w", "\n%{http_code}"]);
    command.args(args);
    let mut child = command.arg(url).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().context("cannot run curl")?;
    let mut input = child.stdin.take().context("cannot talk to curl")?;
    if !key.is_empty() {
        writeln!(input, "header = \"Authorization: Bearer {key}\"")?;
    }
    drop(input);
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!("{url} didn't answer: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, status) = text.rsplit_once('\n').context("no answer")?;
    Ok((status.trim().parse().unwrap_or(0), serde_json::from_str(body).unwrap_or(Value::Null)))
}

fn explain(status: u16, body: &Value) -> String {
    let said = body["error"]["message"].as_str().or_else(|| body["error"].as_str()).unwrap_or("");
    match status {
        401 | 403 => "the service refused the key".into(),
        402 | 429 => format!("the service says there is no credit left or too much is asked of it. {said}"),
        404 => format!("the address or the model is wrong. {said}"),
        _ => format!("the service answered {status}. {said}"),
    }
}

/// The assistant is of no use with a model that can't press Mint's buttons, so this has to work.
fn try_out(url: &str, key: &str, model: &str) -> Result<()> {
    let tool = json!({"type": "function", "function": {"name": "play", "description": "Play a song", "parameters": {"type": "object", "properties": {"song": {"type": "string"}}, "required": ["song"]}}});
    let body = json!({"model": model, "messages": [{"role": "user", "content": "Play the song Clair de Lune with the tool."}], "tools": [tool]});
    let (status, answer) = call(&format!("{url}/chat/completions"), key, Some(&body))?;
    if status != 200 {
        bail!("{}", explain(status, &answer));
    }
    if !answer["choices"][0]["message"]["tool_calls"].as_array().is_some_and(|calls| !calls.is_empty()) {
        bail!("{model} answers, but doesn't use tools. Choose a model that supports tools (function calling)");
    }
    Ok(())
}

pub fn login(home: &Home, url: Option<String>, model: Option<String>) -> Result<()> {
    let mut settings = Settings::load_or_default(home)?;
    let mut secrets = Secrets::load_or_create(home)?;
    let mut needs_key = true;
    let url = match url {
        Some(url) => url,
        None => {
            println!("Which AI service should Mint's assistant use?\n");
            for (at, (name, url, _)) in SERVICES.iter().enumerate() {
                println!("  {}  {name}\n     {url}", at + 1);
            }
            println!("  4  Another one that speaks OpenAI's chat API\n");
            match ask("Number:")?.as_str() {
                "4" => ask("Address, such as https://example.com/v1:")?,
                number => {
                    let (_, url, key) = number.parse::<usize>().ok().and_then(|n| SERVICES.get(n.wrapping_sub(1))).context("choose 1 to 4")?;
                    needs_key = *key;
                    (*url).to_owned()
                }
            }
        }
    };
    let url = url.trim().trim_end_matches('/').to_owned();
    settings = config::set_value(&settings, "assistant.url", &url)?;
    let key = if needs_key { ask_secret("API key (it isn't shown; press Enter for none):")? } else { String::new() };

    let (status, list) = call(&format!("{url}/models"), &key, None)?;
    if status == 401 || status == 403 {
        bail!("{}", explain(status, &list));
    }
    let mut models: Vec<_> = list["data"].as_array().into_iter().flatten().filter_map(|model| model["id"].as_str()).collect();
    models.sort_unstable();
    let model = match model {
        Some(model) => model,
        None => {
            if models.len() <= 60 {
                println!("\nModels: {}", models.join(", "));
            } else {
                println!("\n{} models are available. Its website lists them.", models.len());
            }
            println!("Choose one that supports tools. Small, quick models are enough for most things.");
            ask("Model:")?
        }
    };
    if !models.is_empty() && !models.contains(&model.as_str()) {
        bail!("{model} isn't one of this service's models");
    }
    println!("Trying {model}...");
    try_out(&url, &key, &model)?;
    settings = config::set_value(&settings, "assistant.model", &model)?;
    secrets.keep(home, KEY, &key)?;
    settings.save(home)?;
    println!("It works. Run `mint restart`, and everybody here gets the assistant.");
    println!("What members write to it, and what it looks up for them, goes to {url}.");
    Ok(())
}

pub fn logout(home: &Home) -> Result<()> {
    let mut settings = Settings::load_or_default(home)?;
    settings.assistant.url.clear();
    settings.assistant.model.clear();
    Secrets::load_or_create(home)?.keep(home, KEY, "")?;
    settings.save(home)?;
    println!("Disconnected, and the key is deleted. Run `mint restart` to take the assistant out of Mint.");
    Ok(())
}

pub fn status(home: &Home) -> Result<()> {
    let settings = Settings::load_or_default(home)?;
    if !connected(&settings) {
        println!("No AI service, so Mint shows no assistant. Connect one with `mint assistant login`.");
        return Ok(());
    }
    let (url, model) = (settings.assistant.url.trim().trim_end_matches('/'), settings.assistant.model.trim());
    println!("The assistant uses {model} at {url}. Checking...");
    try_out(url, Secrets::load_or_create(home)?.get(KEY), model)?;
    println!("It works.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_is_kept_apart_from_everything_else_in_mint_env() {
        let dir = std::env::temp_dir().join(format!("mint-assistant-{}", std::process::id()));
        let home = Home::resolve(Some(dir.clone()));
        let mut secrets = Secrets::load_or_create(&home).unwrap();
        let before = secrets.clone();
        secrets.keep(&home, KEY, "first").unwrap();
        secrets.keep(&home, KEY, "second").unwrap();
        let kept = Secrets::load_or_create(&home).unwrap();
        assert_eq!(kept.get(KEY), "second");
        assert!(std::fs::read_to_string(home.secrets_file()).unwrap().starts_with('#'), "comments stay");
        secrets.keep(&home, KEY, "").unwrap();
        assert_eq!(Secrets::load_or_create(&home).unwrap(), before);
        assert!(call("http://127.0.0.1:9", "a\"\nurl = \"file:///etc/passwd", None).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nothing_is_connected_until_there_is_a_service_and_a_model() {
        let mut settings = Settings::default();
        assert!(!connected(&settings));
        settings = config::set_value(&settings, "assistant.url", "https://api.openai.com/v1").unwrap();
        assert!(!connected(&settings));
        assert!(connected(&config::set_value(&settings, "assistant.model", "x").unwrap()));
        assert!(config::set_value(&settings, "assistant.url", "file:///etc").is_err());
    }
}
