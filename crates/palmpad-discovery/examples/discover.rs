//! Manual verification helper.
//!
//! ```text
//! cargo run -p palmpad-discovery --example discover
//! cargo run -p palmpad-discovery --example discover -- --advertise
//! ```
//!
//! The first form browses mDNS and probes the broadcast beacon for three
//! seconds. The second registers a fake PalmPad and keeps running, so the two
//! processes can be checked against each other on one machine.

use std::time::{Duration, Instant};

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use palmpad_discovery::beacon;
use palmpad_discovery::{
    start, Advert, BrowseUpdate, Browser, PresenceOptions, DEFAULT_BEACON_PORT,
};

fn main() {
    if std::env::args().any(|argument| argument == "--advertise") {
        advertise();
    } else {
        discover();
    }
}

fn advertise() {
    let advert = Advert::new(
        "PalmPad-Example",
        "0123456789ABCDEF",
        URL_SAFE_NO_PAD.encode([7u8; 32]),
        12000,
        3,
    );
    let presence = start(&advert, &PresenceOptions::default());
    println!("advertising: {:?}", presence.info());
    loop {
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn discover() {
    let browser = Browser::start().expect("mDNS browser");
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        for update in browser.poll(Duration::from_millis(250)) {
            match update {
                BrowseUpdate::Resolved { fullname, servers } => {
                    for server in servers {
                        println!(
                            "mdns   {fullname} -> {}:{} fp={} name={}",
                            server.host, server.advert.port, server.advert.fp, server.advert.name
                        );
                    }
                }
                BrowseUpdate::Removed { fullname } => println!("mdns   removed {fullname}"),
            }
        }
    }

    let hits = beacon::probe(DEFAULT_BEACON_PORT, Duration::from_millis(400));
    if hits.is_empty() {
        println!("beacon no reply on UDP {DEFAULT_BEACON_PORT}");
    }
    for hit in hits {
        println!(
            "beacon {}:{} fp={} name={} rtt={}ms",
            hit.host, hit.advert.port, hit.advert.fp, hit.advert.name, hit.rtt_ms
        );
    }
}
