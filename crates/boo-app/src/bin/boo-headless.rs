//! `boo-headless`: Boo's model and control socket without a UI
//! ([`boo_app::headless`]).

fn main() -> std::process::ExitCode {
    boo_app::headless::main(std::env::args().skip(1))
}
