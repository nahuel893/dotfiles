//! One module per panel. Each exports `SPEC` and `build` (see the contract in
//! `base.rs`) and gets one line in `lookup`.

use crate::base::{Builder, Spec};

pub mod calendar;
pub mod cpu;
pub mod disk;
pub mod memory;
pub mod network;
pub mod temperature;

/// Every panel name the CLI accepts, ported or not.
pub const NAMES: [&str; 6] = ["cpu", "memory", "disk", "network", "temperature", "calendar"];

/// The ported panel for `name`, if any.
pub fn lookup(name: &str) -> Option<(Spec, Builder)> {
    match name {
        "cpu" => Some((cpu::SPEC, cpu::build)),
        "memory" => Some((memory::SPEC, memory::build)),
        "disk" => Some((disk::SPEC, disk::build)),
        "network" => Some((network::SPEC, network::build)),
        "temperature" => Some((temperature::SPEC, temperature::build)),
        "calendar" => Some((calendar::SPEC, calendar::build)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_name_is_ported() {
        for name in super::NAMES {
            assert!(super::lookup(name).is_some(), "{name} is not ported");
        }
    }
}
