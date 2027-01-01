use carapana_coordinator::Home;
use carapana_storage::user_data_directory;
use carapana_web::{Options, pairing_link, serve};
use clap::{Args, Subcommand};
use std::{error::Error, net::SocketAddr, path::PathBuf};

const LISTEN: &str = "127.0.0.1:7979";

#[derive(Subcommand)]
pub(crate) enum WebCommands {
    /// Serve the page until you stop it.
    Serve(ServeArgs),
    /// Print a link that pairs one browser. It works once, for ten minutes.
    Pair {
        /// Address the browser will use.
        #[arg(long, default_value_t = format!("http://{LISTEN}"))]
        origin: String,
    },
    /// List the paired browsers.
    Devices,
    /// Stop accepting a browser.
    Revoke { id: i64 },
}

#[derive(Args)]
pub(crate) struct ServeArgs {
    /// One address of this computer. Use your Tailscale address to reach it from a phone.
    #[arg(long, default_value = LISTEN)]
    listen: SocketAddr,
    /// Another address that reaches this server, such as the one from `tailscale serve`.
    #[arg(long = "origin", value_name = "HTTPS_URL")]
    origins: Vec<String>,
    /// Folder of the built page. Defaults to `web` in the Carapanã data folder.
    #[arg(long, value_name = "PATH")]
    assets: Option<PathBuf>,
}

pub(crate) fn run(command: WebCommands) -> Result<(), Box<dyn Error>> {
    let home = Home::new(user_data_directory()?)?;
    match command {
        WebCommands::Serve(args) => {
            let options = Options {
                listen: args.listen,
                assets: args.assets.unwrap_or_else(|| home.data.join("web")),
                origins: args.origins,
            };
            let origin = options
                .origins
                .first()
                .cloned()
                .unwrap_or_else(|| format!("http://{}", options.listen));
            println!("Carapanã: {origin}");
            if home.store()?.devices()?.is_empty() {
                print_link(&home, &origin)?;
            } else {
                println!("Pair another browser with `carapanan web pair --origin {origin}`.");
            }
            serve(home, &options)?;
        }
        WebCommands::Pair { origin } => print_link(&home, &origin)?,
        WebCommands::Devices => {
            for device in home.store()?.devices()? {
                println!("{}  {}", device.id, super::terminal_field(&device.name));
            }
        }
        WebCommands::Revoke { id } => {
            if !home.store()?.revoke_device(id)? {
                return Err("no such device; see `carapanan web devices`".into());
            }
            println!("Device {id} can no longer use Carapanã.");
        }
    }
    Ok(())
}

fn print_link(home: &Home, origin: &str) -> Result<(), Box<dyn Error>> {
    let link = pairing_link(&home.store()?, origin, super::work::now_ms()?)?;
    println!("Open this link in the browser within ten minutes. It works once:\n\n{link}\n");
    Ok(())
}
