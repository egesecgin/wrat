fn main() {
    let cfg = wrat_core::config::Config::load();
    println!("wrat-app scaffold, engine {}", cfg.engine);
    let _ = rune::oklch(0.5, 0.1, 20.0);
}
