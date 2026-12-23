use std::collections::HashMap;

use desktop_manager::network::{addresses, put_dns, resolver, tidy, Lock, Wifi};
use zbus::zvariant::{OwnedValue, Value};

fn wifi(ssid: &[u8], strength: u8, saved: bool, current: bool) -> Wifi {
    Wifi {
        ssid: ssid.into(),
        strength,
        lock: Lock::Password,
        saved,
        current,
    }
}

#[test]
fn each_network_is_listed_once_and_those_known_come_first() {
    let seen = vec![
        wifi(b"Loud", 90, false, false),
        wifi(b"Office", 30, true, true),
        wifi(b"", 99, false, false),
        wifi(b"\0\0\0", 99, false, false),
        wifi(b"Phone", 20, true, false),
        wifi(b"Office", 80, true, true),
        wifi(b"Quiet", 10, false, false),
    ];
    let listed: Vec<_> = tidy(seen)
        .iter()
        .map(|wifi| (wifi.name(), wifi.strength))
        .collect();
    let expected = [("Office", 80), ("Phone", 20), ("Loud", 90), ("Quiet", 10)];
    assert_eq!(
        listed,
        expected.map(|(name, strength)| (name.to_string(), strength))
    );
}

#[test]
fn what_a_network_asks_for_is_read_from_its_flags() {
    for (flags, keys, lock) in [
        (0, 0, Lock::Open),
        (1, 0x188, Lock::Password),
        (1, 0x588, Lock::Password),
        (1, 0x488, Lock::Wpa3),
        (1, 0x288, Lock::Other),
        (0, 0x888, Lock::Owe),
        (1, 0, Lock::Other),
    ] {
        assert_eq!(Lock::read(flags, keys), lock, "{flags:x} {keys:x}");
    }
    assert!(Lock::Password.fits("12345678") && !Lock::Password.fits("1234567"));
    assert!(Lock::Wpa3.fits("short") && !Lock::Wpa3.fits(""));
}

#[test]
fn addresses_are_whole_or_nothing() {
    assert_eq!(addresses("9.9.9.9, 2620:fe::fe").unwrap().len(), 2);
    assert_eq!(addresses("9.9.9.9 9.9.9"), None);
    assert_eq!(addresses(" , "), None);
}

#[test]
fn servers_go_by_the_name_of_whose_they_are() {
    let named = |servers: &[&str]| {
        resolver(
            &servers
                .iter()
                .map(|one| one.to_string())
                .collect::<Vec<_>>(),
        )
    };
    assert_eq!(named(&[]), "automatic");
    assert_eq!(
        named(&[
            "1.0.0.1",
            "1.1.1.1",
            "2606:4700:4700::1111",
            "2606:4700:4700::1001"
        ]),
        "Cloudflare"
    );
    assert_eq!(named(&["1.1.1.1", "8.8.8.8"]), "1.1.1.1, 8.8.8.8");
}

#[test]
fn dns_goes_to_the_parts_that_can_have_it_and_comes_out_again() {
    let method = |method: &str| -> HashMap<String, OwnedValue> {
        let method = Value::from(method).try_into().unwrap();
        HashMap::from([("method".to_string(), method)])
    };
    let mut settings = HashMap::from([
        ("ipv4".to_string(), method("auto")),
        ("ipv6".to_string(), method("disabled")),
    ]);
    settings.get_mut("ipv4").unwrap().insert(
        "dns".into(),
        Value::from(vec![16843009u32]).try_into().unwrap(),
    );
    let read = |settings: &HashMap<String, HashMap<String, OwnedValue>>, name: &str| {
        settings["ipv4"][name].try_clone().unwrap()
    };
    put_dns(&mut settings, &addresses("9.9.9.9 2620:fe::fe").unwrap()).unwrap();
    let list: Vec<String> = read(&settings, "dns-data").try_into().unwrap();
    assert_eq!(list, ["9.9.9.9"]);
    assert_eq!(bool::try_from(read(&settings, "ignore-auto-dns")), Ok(true));
    assert!(!settings["ipv4"].contains_key("dns"));
    assert_eq!(settings["ipv6"].len(), 1, "it is off");
    put_dns(&mut settings, &[]).unwrap();
    let list: Vec<String> = read(&settings, "dns-data").try_into().unwrap();
    assert!(list.is_empty());
    assert_eq!(
        bool::try_from(read(&settings, "ignore-auto-dns")),
        Ok(false)
    );
}
