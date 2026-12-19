#[global_allocator]
static ALLOCATOR: grana_log::memory::Track = grana_log::memory::Track;

fn main() {
    let executed = std::thread::Builder::new()
        .name("grana".to_owned())
        .stack_size(16 << 20)
        .spawn(grana_cli::run)
        .expect("grana command thread must start")
        .join()
        .expect("grana command thread must not panic");
    if let Err(error) = executed {
        eprintln!("error {error}");
        std::process::exit(error.exit_code());
    }
}
