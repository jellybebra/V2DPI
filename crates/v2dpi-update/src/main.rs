fn main() {
    if let Err(error) = v2dpi_update::run_cli() {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}
