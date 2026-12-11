//! DNS-SD instance names and TXT records.

use std::collections::HashMap;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use mdns_sd::ResolvedService;

use crate::{Advert, ADVERT_SCHEMA};

pub const TXT_FP: &str = "fp";
pub const TXT_PK: &str = "pk";
pub const TXT_NAME: &str = "name";
pub const TXT_PROTOCOL: &str = "proto";
pub const TXT_SCHEMA: &str = "v";
pub const TXT_PATH: &str = "path";
pub const TXT_PAIRING: &str = "pair";

/// TXT keys are lowercase; values are UTF-8 strings. Keep the whole record
/// well under one 512-byte DNS message so it never falls back to TCP.
pub fn properties(advert: &Advert) -> Option<HashMap<String, String>> {
    Some(HashMap::from([
        (TXT_SCHEMA.to_owned(), ADVERT_SCHEMA.to_owned()),
        (TXT_PROTOCOL.to_owned(), advert.protocol.to_string()),
        (TXT_FP.to_owned(), normalize_fp(&advert.fp)?),
        (TXT_PK.to_owned(), advert.pk.clone()),
        (TXT_NAME.to_owned(), advert.name.clone()),
        (TXT_PATH.to_owned(), "/ws/control".to_owned()),
        (TXT_PAIRING.to_owned(), "1".to_owned()),
    ]))
}

/// Turn a resolved mDNS service into an advert. Returns `None` when the TXT
/// record is missing the identity fields or malformed, so a random `_palmpad`
/// responder cannot inject junk into the server list.
pub fn parse_resolved(resolved: &ResolvedService, instance: &str) -> Option<Advert> {
    let fp = normalize_fp(resolved.get_property_val_str(TXT_FP)?)?;
    let pk = resolved.get_property_val_str(TXT_PK)?;
    if !valid_public_key(pk) {
        return None;
    }
    let name = resolved
        .get_property_val_str(TXT_NAME)
        .filter(|value| !value.is_empty())
        .unwrap_or(instance)
        .to_owned();
    let protocol = resolved
        .get_property_val_str(TXT_PROTOCOL)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    Some(Advert {
        name,
        fp,
        pk: pk.to_owned(),
        port: resolved.port,
        protocol,
    })
}

/// DNS-SD instance label. Sanitised so `unregister` can round-trip it without
/// escaping surprises, and suffixed with part of the fingerprint so two PCs
/// with the same hostname stay distinct.
pub fn instance_name(name: &str, fp: &str) -> String {
    let base = sanitize_label(name, 24);
    let suffix: String = normalize_fp(fp)
        .unwrap_or_else(|| "000000".to_owned())
        .chars()
        .take(6)
        .collect();
    if base.is_empty() {
        format!("PalmPad-{suffix}")
    } else {
        format!("PalmPad-{base}-{suffix}")
    }
}

/// Host record name for the A/AAAA records, e.g. `desk-01.local.`.
pub fn mdns_hostname() -> String {
    let raw = hostname::get()
        .ok()
        .and_then(|value| value.into_string().ok())
        .unwrap_or_default();
    let label = sanitize_label(&raw, 63);
    let label = if label.is_empty() {
        "palmpad".to_owned()
    } else {
        label
    };
    format!("{label}.local.")
}

/// Human-readable default server name: the hostname without a domain suffix.
pub fn default_name() -> String {
    let raw = hostname::get()
        .ok()
        .and_then(|value| value.into_string().ok())
        .unwrap_or_default();
    let label = sanitize_label(&raw, 32);
    if label.is_empty() {
        "PalmPad".to_owned()
    } else {
        label
    }
}

/// Uppercase 16-char hex, the same form `Identity::short_fingerprint` returns.
pub fn normalize_fp(fp: &str) -> Option<String> {
    if fp.len() != 16 || !fp.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    Some(fp.to_ascii_uppercase())
}

pub fn valid_public_key(pk: &str) -> bool {
    URL_SAFE_NO_PAD
        .decode(pk)
        .map(|bytes| bytes.len() == 32)
        .unwrap_or(false)
}

fn sanitize_label(raw: &str, max: usize) -> String {
    let mut out = String::with_capacity(max);
    for ch in raw.chars() {
        let ch = match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' => ch,
            '.' | ' ' | '\t' => '-',
            _ => continue,
        };
        if out.len() >= max {
            break;
        }
        out.push(ch);
    }
    while out.starts_with('-') {
        out.remove(0);
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn advert() -> Advert {
        Advert::new(
            "Studio PC",
            "0123456789abcdef",
            URL_SAFE_NO_PAD.encode([9u8; 32]),
            12007,
            3,
        )
    }

    #[test]
    fn txt_round_trip_keeps_identity_and_casing() {
        let advert = advert();
        let props = properties(&advert).expect("properties");
        assert_eq!(props[TXT_FP], "0123456789ABCDEF");
        assert_eq!(props[TXT_PK], advert.pk);
        assert_eq!(props[TXT_PROTOCOL], "3");
        assert_eq!(props[TXT_PATH], "/ws/control");
        assert_eq!(props.len(), 7);
    }

    #[test]
    fn malformed_fingerprint_and_key_are_rejected() {
        assert!(normalize_fp("xyz").is_none());
        assert!(normalize_fp("0123456789abcde").is_none());
        assert!(!valid_public_key("not-a-key"));
        assert!(valid_public_key(&URL_SAFE_NO_PAD.encode([1u8; 32])));
    }

    #[test]
    fn instance_name_is_ascii_and_unique_by_fingerprint() {
        let name = instance_name("Living Room PC", "ABCDEF0123456789");
        assert_eq!(name, "PalmPad-Living-Room-PC-ABCDEF");
        assert!(name.is_ascii());
        assert!(instance_name("", "ABCDEF0123456789").starts_with("PalmPad-ABCDEF"));
        assert!(!instance_name("---", "ABCDEF0123456789").contains("---"));
    }

    #[test]
    fn hostname_is_a_local_label() {
        let host = mdns_hostname();
        assert!(host.ends_with(".local."), "{host}");
        assert!(!host.contains(' '), "{host}");
        assert!(host.len() <= 70, "{host}");
    }
}
