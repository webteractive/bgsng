fn main() {
    let mut ctx = bgsng::ctx::Ctx::real();
    let code = bgsng::run(std::env::args().collect(), &mut ctx);
    std::process::exit(code);
}
