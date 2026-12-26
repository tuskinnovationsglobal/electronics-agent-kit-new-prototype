fn main() {
    eak_engineering::router::on_progress(|line| eprintln!("{line}"));
    std::process::exit(eak_harness::cli::main_with(
        std::env::args().skip(1).collect(),
    ));
}
