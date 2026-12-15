//! Protocol identifiers are canonical metadata, never save compatibility or
//! destination authority. Call only with evidence from a local adapter scan.
use crate::{CatalogGame, CatalogSource, GameIdentity};
pub(crate) fn nintendo(
    platform: &str,
    raw: &str,
    title: &str,
    source: CatalogSource,
    provenance: &str,
) -> Option<CatalogGame> {
    if !matches!(platform, "wii" | "wii-u" | "3ds" | "switch" | "switch-2")
        || raw.len() != 16
        || !raw.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    Some(CatalogGame {
        identity: GameIdentity {
            namespace: "nintendo-title".into(),
            platform: platform.into(),
            external_id: raw.to_ascii_uppercase(),
        },
        title: title.into(),
        source,
        provenance: provenance.into(),
    })
}
pub(crate) fn sony(
    platform: &str,
    raw: &str,
    title: &str,
    source: CatalogSource,
) -> Option<CatalogGame> {
    if !matches!(platform, "psp" | "ps3" | "vita" | "ps4" | "ps5")
        || raw.len() != 9
        || !raw.as_bytes()[..4].iter().all(u8::is_ascii_alphabetic)
        || !raw.as_bytes()[4..].iter().all(u8::is_ascii_digit)
        || (platform == "ps4" && !raw[..4].eq_ignore_ascii_case("CUSA"))
        || (platform == "ps5" && !raw[..4].eq_ignore_ascii_case("PPSA"))
    {
        return None;
    }
    Some(CatalogGame {
        identity: GameIdentity {
            namespace: if platform == "psp" {
                "sony-disc"
            } else {
                "sony-title"
            }
            .into(),
            platform: platform.into(),
            external_id: raw.to_ascii_uppercase(),
        },
        title: title.into(),
        source,
        provenance: if matches!(platform,"ps4"|"ps5"){"Explicit local Sony title identifier"}else{"Explicit SFO title identifier"}.into(),
    })
}
