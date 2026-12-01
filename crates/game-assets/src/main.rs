use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let out =
        std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("apps/game-client/public/assets"));
    match game_assets::generate(&out) {
        Ok(index) => {
            println!("wrote {} files to {}", index.sha256.len() + 1, out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
