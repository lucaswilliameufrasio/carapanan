use carapana_storage::user_data_directory;
use carapana_tracker::{Connection, Tracker, connect};
use clap::{Args, Subcommand};
use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    terminal,
};
use std::{
    error::Error,
    io::{self, IsTerminal, Write},
    process::{Command, Stdio},
};

#[derive(Subcommand)]
pub(crate) enum TrackerCommands {
    /// Sign in to a tracker. It asks for the client secret without showing it.
    Connect(ConnectArgs),
    /// Say which tracker is connected, and read its projects to check the sign-in.
    Status,
    /// Forget the sign-in on this computer. Cards stay.
    Disconnect,
}

#[derive(Args)]
pub(crate) struct ConnectArgs {
    /// The tracker's MCP address, such as `https://tracker.example/mcp`.
    url: String,
    /// What the screens call it.
    #[arg(long)]
    name: String,
    /// The client registered for Carapanã in the tracker's sign-in server.
    #[arg(long)]
    client_id: String,
    /// Port of the callback address registered for that client.
    #[arg(long, default_value_t = 19877)]
    port: u16,
}

pub(crate) fn run(command: TrackerCommands) -> Result<(), Box<dyn Error>> {
    let data = user_data_directory()?;
    match command {
        TrackerCommands::Connect(args) => {
            println!(
                "The client must have this callback address: {}",
                Connection::callback(args.port)
            );
            let connection = Connection {
                name: args.name,
                url: args.url,
                client_id: args.client_id,
                client_secret: read_secret("Client secret: ")?,
                port: args.port,
            };
            connect(&data, connection, |address| {
                println!("Sign in on this computer. If no browser opened, use:\n\n{address}\n");
                let program = if cfg!(target_os = "macos") {
                    "open"
                } else {
                    "xdg-open"
                };
                // The address above is enough when there is no browser to open.
                let _ = Command::new(program)
                    .arg(address)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn();
            })?;
            status(&data)
        }
        TrackerCommands::Status => status(&data),
        TrackerCommands::Disconnect => {
            println!(
                "{}",
                if Tracker::disconnect(&data)? {
                    "Disconnected."
                } else {
                    "No tracker was connected."
                }
            );
            Ok(())
        }
    }
}

fn status(data: &std::path::Path) -> Result<(), Box<dyn Error>> {
    let Some(tracker) = Tracker::open(data)? else {
        println!("No tracker is connected.");
        return Ok(());
    };
    println!(
        "{} at {}",
        super::terminal_field(tracker.name()),
        tracker.url()
    );
    for project in tracker.projects()? {
        println!(
            "  {}  {}",
            super::terminal_field(&project.key),
            super::terminal_field(&project.name)
        );
    }
    Ok(())
}

/// Typed without an echo, or from a pipe. Never an argument, which other programs could see.
fn read_secret(question: &str) -> Result<String, Box<dyn Error>> {
    let mut secret = String::new();
    if io::stdin().is_terminal() {
        print!("{question}");
        io::stdout().flush()?;
        terminal::enable_raw_mode()?;
        let typed = type_secret(&mut secret);
        terminal::disable_raw_mode()?;
        println!();
        typed?;
    } else {
        io::stdin().read_line(&mut secret)?;
    }
    let secret = secret.trim();
    if secret.is_empty() {
        return Err("no client secret was given".into());
    }
    Ok(secret.to_owned())
}

fn type_secret(secret: &mut String) -> io::Result<()> {
    loop {
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        match key.code {
            KeyCode::Enter => return Ok(()),
            KeyCode::Char('c' | 'd') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Err(io::ErrorKind::Interrupted.into());
            }
            KeyCode::Char(letter) => secret.push(letter),
            KeyCode::Backspace => {
                secret.pop();
            }
            _ => {}
        }
    }
}
