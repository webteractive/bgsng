fn main() {
    let mut ctx = bgsng::ctx::Ctx::real();
    let code = bgsng::run(bgsng::lossy_args(std::env::args_os()), &mut ctx);
    std::process::exit(code);
}
