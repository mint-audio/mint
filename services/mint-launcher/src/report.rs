use std::sync::mpsc::Sender;

/// Progress sink shared by the CLI (prints) and the TUI (channel).
#[derive(Clone)]
pub enum Reporter {
    Print,
    Quiet,
    Channel(Sender<String>),
}

impl Reporter {
    pub fn line(&self, text: impl AsRef<str>) {
        let text = text.as_ref();
        match self {
            Reporter::Print => eprintln!("{text}"),
            Reporter::Quiet => {}
            Reporter::Channel(sender) => {
                let _ = sender.send(text.to_string());
            }
        }
    }

    pub fn step(&self, text: impl AsRef<str>) {
        self.line(format!("==> {}", text.as_ref()));
    }
}
