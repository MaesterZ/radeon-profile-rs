//! The `<RPEvents>` element of `radeon-profile-auxstuff`, as `loadRpevent` and `saveRpevents`
//! of the C++ version read and write it:
//!
//! ```xml
//! <RPEvents>
//!     <rpevent name="hot" enabled="1" tiggerType="0" activationBinary=""
//!              activationTemperature="70" powerProfileChange="" powerLevelChange="high"
//!              fixedFanSpeedChange="0" fanProfileNameChange="" fanComboIndex="1"/>
//! </RPEvents>
//! ```
//!
//! `fanComboIndex` is the entry of the fan list of the C++ dialog: 0 no change, 1 automatic,
//! 2 fixed speed, 3 and above a fan profile, named by `fanProfileNameChange`.

use std::fmt::Write as _;

use crate::events::{Event, Events, FanAction, MAX_TEMPERATURE_C, Trigger};

use super::escape_xml;

const KNOWN_ATTRIBUTES: [&str; 11] = [
    "name",
    "enabled",
    "tiggerType",
    "activationBinary",
    "activationTemperature",
    "powerProfileChange",
    "powerLevelChange",
    "fixedFanSpeedChange",
    "fanProfileNameChange",
    "fanComboIndex",
    // Never written by the C++ version, but some versions may: avoid writing it twice.
    "triggerType",
];

/// What the C++ dialog names the fixed speed entry, written as the profile name of fixed speed
/// events, as the C++ version does: its dialog selects the entry by this text.
const FIXED_SPEED_ENTRY: &str = "Fixed speed";

/// Reads the `<rpevent>` elements. As in the C++ version, an event listed twice keeps the last
/// definition. Events with an unknown trigger or without a name are skipped; values that are
/// not numbers fall back to 0 (as `toInt` did in C++), with a warning.
pub(super) fn parse_events(xml: &str) -> Result<Events, roxmltree::Error> {
    let doc = roxmltree::Document::parse(xml)?;
    let mut events = Events::new();

    for node in doc.descendants().filter(|n| n.has_tag_name("rpevent")) {
        let name = node.attribute("name").unwrap_or_default();
        let text = |attr: &str| node.attribute(attr).unwrap_or_default();
        let number = |attr: &str| -> u32 {
            let value = text(attr).trim();
            if value.is_empty() {
                return 0;
            }
            value.parse().unwrap_or_else(|_| {
                log::warn!("event {name:?}: {attr}={value:?} is not a number, using 0");
                0
            })
        };
        if name.is_empty() {
            log::warn!("skipping an event without a name");
            continue;
        }
        let Some(trigger) = Trigger::from_code(number("tiggerType")) else {
            log::warn!(
                "skipping event {name:?}: unknown trigger {:?}",
                text("tiggerType")
            );
            continue;
        };

        let power_profile = match text("powerProfileChange").trim() {
            "" => None,
            value => value.parse().ok().or_else(|| {
                log::warn!("event {name:?}: ignoring power profile {value:?}");
                None
            }),
        };
        let power_level = match text("powerLevelChange").trim() {
            "" => None,
            value => value.parse().ok().or_else(|| {
                log::warn!("event {name:?}: ignoring power level {value:?}");
                None
            }),
        };
        let fan = match number("fanComboIndex") {
            0 => FanAction::NoChange,
            1 => FanAction::Auto,
            2 => FanAction::Fixed,
            _ => FanAction::Profile,
        };

        let event = Event {
            enabled: text("enabled").trim() == "1",
            trigger,
            temperature_c: number("activationTemperature").min(MAX_TEMPERATURE_C),
            binary: text("activationBinary").to_owned(),
            power_profile,
            power_level,
            fan,
            fan_percent: number("fixedFanSpeedChange").min(100),
            // Only meaningful for a profile: the C++ dialog stores the text of the fixed speed
            // entry there, which is written back for fixed speed events.
            fan_profile: match fan {
                FanAction::Fixed if text("fanProfileNameChange") == FIXED_SPEED_ENTRY => {
                    String::new()
                }
                _ => text("fanProfileNameChange").to_owned(),
            },
            extra_attributes: node
                .attributes()
                .filter(|a| a.namespace().is_none() && !KNOWN_ATTRIBUTES.contains(&a.name()))
                .map(|a| (a.name().to_owned(), a.value().to_owned()))
                .collect(),
        };
        events.insert(name.to_owned(), event);
    }
    Ok(events)
}

/// The `<RPEvents>` element, indented like `QXmlStreamWriter` does in the C++ version.
pub(super) fn events_xml(events: &Events, indent: &str) -> String {
    if events.is_empty() {
        return "<RPEvents/>".to_owned();
    }
    let mut out = String::from("<RPEvents>\n");
    for (name, event) in events {
        let fan_combo_index = match event.fan {
            FanAction::NoChange => 0,
            FanAction::Auto => 1,
            FanAction::Fixed => 2,
            FanAction::Profile => 3,
        };
        let fan_profile = match event.fan {
            FanAction::Fixed => FIXED_SPEED_ENTRY,
            _ => &event.fan_profile,
        };
        let power_profile = event
            .power_profile
            .map(|index| index.to_string())
            .unwrap_or_default();
        let power_level = event.power_level.map(|l| l.as_str()).unwrap_or_default();

        let mut attributes = vec![
            ("name", escape_xml(name)),
            ("enabled", u8::from(event.enabled).to_string()),
            ("tiggerType", event.trigger.code().to_string()),
            ("activationBinary", escape_xml(&event.binary)),
            ("activationTemperature", event.temperature_c.to_string()),
            ("powerProfileChange", power_profile),
            ("powerLevelChange", power_level.to_owned()),
            ("fixedFanSpeedChange", event.fan_percent.to_string()),
            ("fanProfileNameChange", escape_xml(fan_profile)),
            ("fanComboIndex", fan_combo_index.to_string()),
        ];
        let extra = event
            .extra_attributes
            .iter()
            .map(|(key, value)| (key.as_str(), escape_xml(value)));
        attributes.extend(extra);

        let _ = write!(out, "{indent}    <rpevent");
        for (key, value) in attributes {
            let _ = write!(out, " {key}=\"{value}\"");
        }
        out.push_str("/>\n");
    }
    let _ = write!(out, "{indent}</RPEvents>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PowerLevel;

    /// Written by the C++ version.
    const CPP_EVENTS: &str = r#"<?xml version="1.0"?>
<auxStuff>
    <RPEvents>
        <rpevent name="game" enabled="1" tiggerType="1" activationBinary="/opt/game/game.x86_64" activationTemperature="0" powerProfileChange="1" powerLevelChange="high" fixedFanSpeedChange="0" fanProfileNameChange="loud" fanComboIndex="4"/>
        <rpevent name="hot &amp; loud" enabled="0" tiggerType="0" activationBinary="" activationTemperature="75" powerProfileChange="" powerLevelChange="" fixedFanSpeedChange="85" fanProfileNameChange="Fixed speed" fanComboIndex="2"/>
        <rpevent name="old" enabled="1" tiggerType="0" activationBinary="" activationTemperature="60" powerProfileChange="" powerLevelChange="low" fixedFanSpeedChange="0" fanProfileNameChange="" fanComboIndex="1" ocProfile="oc1" ocEnabled="1"/>
        <rpevent name="future" tiggerType="7"/>
        <rpevent name="bad" enabled="1" tiggerType="0" activationTemperature="hot" powerLevelChange="turbo" fixedFanSpeedChange="300"/>
    </RPEvents>
    <FanProfiles/>
</auxStuff>
"#;

    #[test]
    fn reads_the_cpp_format() {
        let events = parse_events(CPP_EVENTS).unwrap();
        assert_eq!(
            events.keys().collect::<Vec<_>>(),
            ["bad", "game", "hot & loud", "old"]
        );

        assert_eq!(
            events["game"],
            Event {
                enabled: true,
                trigger: Trigger::Binary,
                temperature_c: 0,
                binary: "/opt/game/game.x86_64".to_owned(),
                power_profile: Some(1),
                power_level: Some(PowerLevel::High),
                fan: FanAction::Profile,
                fan_percent: 0,
                fan_profile: "loud".to_owned(),
                extra_attributes: Vec::new(),
            }
        );
        let hot = &events["hot & loud"];
        assert!(!hot.enabled);
        assert_eq!((hot.trigger, hot.temperature_c), (Trigger::Temperature, 75));
        assert_eq!((hot.fan, hot.fan_percent), (FanAction::Fixed, 85));
        assert_eq!((hot.power_profile, hot.power_level), (None, None));
        assert_eq!(
            events["old"].extra_attributes,
            [
                ("ocProfile".to_owned(), "oc1".to_owned()),
                ("ocEnabled".to_owned(), "1".to_owned())
            ]
        );
        let bad = &events["bad"];
        assert_eq!(
            (bad.temperature_c, bad.power_level, bad.fan_percent),
            (0, None, 100)
        );
        assert_eq!(bad.fan, FanAction::NoChange);
    }

    #[test]
    fn round_trip() {
        let events = parse_events(CPP_EVENTS).unwrap();
        let xml = format!(
            "<auxStuff>\n    {}\n</auxStuff>\n",
            events_xml(&events, "    ")
        );
        assert_eq!(parse_events(&xml).unwrap(), events);
        // Same layout as the C++ version, unknown attributes kept at the end.
        assert!(xml.contains(
            "\n        <rpevent name=\"hot &amp; loud\" enabled=\"0\" tiggerType=\"0\" \
             activationBinary=\"\" activationTemperature=\"75\" powerProfileChange=\"\" \
             powerLevelChange=\"\" fixedFanSpeedChange=\"85\" \
             fanProfileNameChange=\"Fixed speed\" fanComboIndex=\"2\"/>\n"
        ));
        assert!(xml.contains("fanComboIndex=\"1\" ocProfile=\"oc1\" ocEnabled=\"1\"/>"));
        assert!(xml.contains("fanProfileNameChange=\"loud\" fanComboIndex=\"3\"/>"));

        assert_eq!(events_xml(&Events::new(), "    "), "<RPEvents/>");
    }
}
