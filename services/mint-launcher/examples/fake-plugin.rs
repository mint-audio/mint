//! A plugin for the launcher's tests: answers `/v2/about` and knows a pretend account. Without
//! arguments it passes for mintd.

use std::io::{BufRead, Write};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let account = || std::path::PathBuf::from(std::env::var("MINT_HOME").unwrap()).join("config/demo-account");
    match args[..] {
        [] => mintd(),
        ["serve"] => serve(),
        ["account", "login", "--cookies", file] => drop(std::fs::copy(file, account()).unwrap()),
        ["account", "logout"] => std::fs::remove_file(account()).unwrap(),
        ["account", "expired"] if std::fs::read_to_string(account()).unwrap() == "old" => std::process::exit(3),
        ["account", "expired"] if std::fs::read_to_string(account()).unwrap() == "hangs" => std::thread::sleep(std::time::Duration::from_secs(60)),
        ["account", "expired" | "status"] => {}
        _ => std::process::exit(2),
    }
}

fn mintd() {
    let answer = |name: &str, status: &'static str| {
        let listener = std::net::TcpListener::bind(std::env::var(name).unwrap()).unwrap();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().map_while(Result::ok) {
                // All of it: closing with something unread would take the answer back.
                std::io::BufReader::new(&stream).lines().map_while(Result::ok).take_while(|line| !line.is_empty()).for_each(drop);
                let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
            }
        })
    };
    answer("CATALOG_LISTEN", "200 OK");
    answer("REALTIME_LISTEN", "200 OK");
    answer("API_LISTEN", "401 Unauthorized").join().unwrap();
}

fn serve() {
    if std::env::var("MINT_YTDL_MODE").as_deref() == Ok("broken") {
        eprintln!("error: invalid MINT_YTDL_MODE");
        std::process::exit(1);
    }
    let leaked = ["MINT_SIGNING_SECRET", "ENCRYPTION_KEY", "MINT_DATABASE_URL", "REDIS_URL"];
    assert!(leaked.iter().all(|name| std::env::var_os(name).is_none()), "Mint's own keys are not for plugins");
    let token = format!("authorization: bearer {}\r\n", std::env::var("MINT_PLUGIN_TOKEN").unwrap());
    let port: u16 = std::env::var("MINT_PLUGIN_PORT").unwrap().parse().unwrap();
    for stream in std::net::TcpListener::bind(("127.0.0.1", port)).unwrap().incoming() {
        let mut stream = stream.unwrap();
        let mut asked = String::new();
        for line in std::io::BufReader::new(&stream).lines().map_while(Result::ok).take_while(|line| !line.is_empty()) {
            asked += &format!("{}\r\n", line.to_lowercase());
        }
        let known = asked.contains(&token) && asked.contains("x-mint-plugin-protocol: 2\r\n");
        let status = match (known, asked.starts_with("get /v2/about ")) {
            (true, true) => "200 OK",
            (true, false) => "404 Not Found",
            _ => "401 Unauthorized",
        };
        let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
    }
}
