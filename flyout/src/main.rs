//! flyout <cpu|memory|disk|network|temperature|calendar>
//!
//! btop-style floating panel for a waybar module. Running it again for the
//! panel that is open closes it. Esc / q or a click outside close it too.

mod base;
mod data;
mod palette;
mod panels;
mod widgets;

fn main() {
    base::profile::init();
    let name = std::env::args().nth(1).unwrap_or_default();
    let Some((spec, build)) = panels::lookup(&name) else {
        eprintln!("usage: flyout <{}>", panels::NAMES.join("|"));
        std::process::exit(1);
    };
    std::process::exit(base::run(spec, build));
}
