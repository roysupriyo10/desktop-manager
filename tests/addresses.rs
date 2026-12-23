use std::collections::HashMap;
use std::net::IpAddr;

use chrono::Local;
use desktop_manager::addresses::{list, sort, Place};
use desktop_manager::browse::{Browser, Step};
use desktop_manager::menu::{Action, Menu};
use desktop_manager::network::Network;
use desktop_manager::state::State;

fn found() -> Vec<(String, IpAddr)> {
    let all = [
        ("lo", "127.0.0.1"),
        ("tailscale0", "100.73.118.115"),
        ("docker0", "172.17.0.1"),
        ("lo", "::1"),
        ("tailscale0", "fd7a::1"),
        ("wlo1", "fe80::1"),
        ("wlo1", "192.168.1.15"),
    ];
    let one = |(name, ip): (&str, &str)| (name.to_string(), ip.parse().expect("an address"));
    all.map(one).into()
}

fn place(interface: &str) -> Place {
    match interface {
        "wlo1" => Place::InUse,
        "docker0" => Place::Bridge,
        _ => Place::Other,
    }
}

#[test]
fn every_address_is_listed_the_one_in_use_first_and_local_ones_last() {
    let addresses = sort(found(), place);
    let shown: Vec<String> = addresses
        .iter()
        .map(|one| format!("{} {}", one.interface, one.ip))
        .collect();
    let expected = [
        "wlo1 192.168.1.15",
        "tailscale0 100.73.118.115",
        "tailscale0 fd7a::1",
        "docker0 172.17.0.1",
        "wlo1 fe80::1",
        "lo 127.0.0.1",
        "lo ::1",
    ];
    assert_eq!(shown, expected);
}

#[test]
fn enter_copies_the_address_that_is_chosen_also_after_a_change() {
    let network = |found| Network {
        addresses: sort(found, place),
        ..Network::default()
    };
    let state = State {
        network: network(found()),
        ..State::default()
    };
    let mut menu = Browser::new(Menu::Main, state, Local::now(), HashMap::new());
    menu.type_text("ip tail");
    let first = Action::Copy("100.73.118.115".parse().expect("an address"));
    assert_eq!(menu.enter(), Step::Run(first), "from the first page");
    menu.clear();
    menu.type_text("ip addr");
    menu.enter();
    assert_eq!(menu.path(), "~/network/ip");
    menu.step(2);
    let six = Action::Copy("fd7a::1".parse().expect("an address"));
    assert_eq!(menu.enter(), Step::Run(six.clone()));
    let mut fewer = found();
    fewer.retain(|(name, _)| name != "docker0");
    menu.renew(network(fewer));
    assert_eq!(menu.enter(), Step::Run(six));
}

#[test]
fn this_machine_has_one() {
    let addresses = list().expect("the system's list");
    assert!(addresses.iter().any(|one| one.ip.is_loopback()));
}
