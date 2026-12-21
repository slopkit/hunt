use clap::Parser;

#[derive(Parser)]
#[command(name = "hunt-server", version, about = "The Hunt hosted service")]
struct Cli {
    #[command(flatten)]
    serve: hunt_server::ServeArgs,
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    hunt_remote::ensure_crypto_provider();
    match hunt_server::serve(Cli::parse().serve).await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hunt-server: {e:#}");
            std::process::ExitCode::from(2)
        }
    }
}
