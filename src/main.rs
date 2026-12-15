fn main() {
    if let Err(e) = stqueue::run(false) {
        eprintln!("stq: {e}");
        std::process::exit(1)
    }
}
