#[global_allocator]
static ALLOCATOR: grana_base::log::memory::Track = grana_base::log::memory::Track;

fn main() {
    let code = std::thread::Builder::new()
        .name("grana".to_owned())
        .stack_size(16 << 20)
        .spawn(grana::run)
        .expect("grana command thread must start")
        .join()
        .expect("grana command thread must not panic");
    std::process::exit(code);
}
