//! Keyword aliases for the infrared sections in Edit.

use std::collections::BTreeMap;

use lightcraft_catalog::PhotoId;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Section {
    Aerochrome,
    Debayer,
    FalseColor,
    Mono,
    SuperBlue,
}

impl Section {
    const ALL: [Self; 5] = [Self::Aerochrome, Self::Debayer, Self::FalseColor, Self::Mono, Self::SuperBlue];

    fn rule_name(self) -> &'static str {
        match self {
            Self::Aerochrome => "aerochrome",
            Self::Debayer => "debayer",
            Self::FalseColor => "falsecolor",
            Self::Mono => "irmono",
            Self::SuperBlue => "superblue",
        }
    }

    pub(crate) fn edit_id(self) -> &'static str {
        match self {
            Self::Aerochrome => "irAerochrome",
            Self::Debayer => "monoDebayer",
            Self::FalseColor => "irFalseColor",
            Self::Mono => "irMono",
            Self::SuperBlue => "irSuperBlue",
        }
    }

    pub(crate) fn is_ir(id: &str) -> bool {
        Self::ALL.iter().any(|section| section.edit_id() == id)
    }
}

const BUILT_INS: &[(&str, Section)] = &[
    ("irchrome", Section::Aerochrome),
    ("aerochrome", Section::Aerochrome),
    ("debayer", Section::Debayer),
    ("monodebayer", Section::Debayer),
    ("falsecolor", Section::FalseColor),
    ("irfalsecolor", Section::FalseColor),
    ("colorswap", Section::FalseColor),
    ("colourswap", Section::FalseColor),
    ("irmono", Section::Mono),
    ("superblue", Section::SuperBlue),
    ("irsuperblue", Section::SuperBlue),
];

fn normalized(keyword: &str) -> String {
    keyword.chars().filter(|ch| !matches!(ch, '-' | '_' | '‐' | '‑' | '–' | '—') && !ch.is_whitespace()).flat_map(char::to_lowercase).collect()
}

/// Keep the user's text for editing, and index the aliases once when it is loaded or saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Rules {
    text: String,
    aliases: BTreeMap<String, Section>,
}

impl Default for Rules {
    fn default() -> Self {
        let text = BUILT_INS.iter().map(|(alias, section)| format!("{alias}={}", section.rule_name())).collect::<Vec<_>>().join("\n");
        let aliases = BUILT_INS.iter().map(|(alias, section)| (alias.to_string(), *section)).collect();
        Self { text, aliases }
    }
}

impl Rules {
    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn lookup(&self, keywords: &[String]) -> Match {
        let mut matches = keywords.iter().filter_map(|keyword| self.aliases.get(&normalized(keyword)).copied());
        match matches.next() {
            Some(first) if matches.any(|next| next != first) => Match::Conflict,
            Some(first) => Match::Section(first),
            None => Match::None,
        }
    }
}

impl TryFrom<String> for Rules {
    type Error = String;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let mut aliases = BTreeMap::new();
        for (index, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            let number = index + 1;
            let (keyword, target) =
                line.split_once('=').ok_or_else(|| crate::i18n::tr_format!("Line {number} needs keyword=section.", number = number))?;
            let alias = normalized(keyword);
            if alias.is_empty() {
                return Err(crate::i18n::tr_format!("Line {number} needs a keyword.", number = number));
            }
            let target = normalized(target);
            let Some(section) = Section::ALL.into_iter().find(|section| section.rule_name() == target) else {
                return Err(crate::i18n::tr_format!("Line {number} names an unknown Edit section.", number = number));
            };
            if aliases.insert(alias, section).is_some_and(|previous| previous != section) {
                return Err(crate::i18n::tr_format!("Line {number} maps a keyword to two sections.", number = number));
            }
        }
        Ok(Self { text, aliases })
    }
}

impl From<Rules> for String {
    fn from(rules: Rules) -> Self {
        rules.text
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Match {
    None,
    Section(Section),
    Conflict,
}

/// A selection changes the automatic section once. Manual section changes last until the
/// next selection or until the photo's matching keywords change.
#[derive(Clone, Default, Debug)]
pub struct Navigation {
    seen: Option<(u64, PhotoId, Match)>,
    pub(crate) section: Option<Section>,
}

impl Navigation {
    pub(crate) fn update(&mut self, library: u64, photo: PhotoId, matched: Match) -> bool {
        if matched == Match::None {
            let changed = self.seen.is_some() || self.section.is_some();
            self.seen = None;
            self.section = None;
            return changed;
        }
        let current = Some((library, photo, matched));
        if self.seen == current {
            return false;
        }
        self.seen = current;
        self.section = match matched {
            Match::Section(section) => Some(section),
            _ => None,
        };
        true
    }

    pub(crate) fn conflict(&self) -> bool {
        self.seen.is_some_and(|(_, _, matched)| matched == Match::Conflict)
    }
}

pub(crate) fn follow_photo(app: &mut crate::LightcraftApp, id: PhotoId) -> bool {
    let edition = lightcraft_engine::ir_edition::IrEdition::current();
    let matched = app
        .session
        .catalog
        .photo(id)
        .filter(|_| app.ui.settings.ir_keyword_sections)
        .map_or(Match::None, |photo| app.ui.settings.ir_keyword_rules.lookup(&photo.meta.keywords));
    let matched = match matched {
        Match::Section(section) => {
            let allowed = lightcraft_engine::ir_edition::IrWorkspace::from_section_id(section.edit_id()).is_none_or(|ws| edition.allows(ws));
            if allowed { Match::Section(section) } else { Match::None }
        }
        other => other,
    };
    app.ui.ir_keyword_navigation.update(app.session.library_generation(), id, matched)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ir_keyword_rules_match_whole_normalized_keywords_and_keep_custom_aliases() {
        let tags = |tags: &[&str]| tags.iter().map(|tag| tag.to_string()).collect::<Vec<_>>();
        let defaults = Rules::default();
        assert_eq!(defaults.lookup(&tags(&["IR—Chrome", "aero_chrome"])), Match::Section(Section::Aerochrome));
        assert_eq!(defaults.lookup(&tags(&["mono_debayer"])), Match::Section(Section::Debayer));
        assert_eq!(defaults.lookup(&tags(&["IR-Mono"])), Match::Section(Section::Mono));
        assert_eq!(defaults.lookup(&tags(&["SUPER_BLUE"])), Match::Section(Section::SuperBlue));
        assert_eq!(defaults.lookup(&tags(&["IR-Chrome", "super-blue"])), Match::Conflict);
        assert_eq!(defaults.lookup(&tags(&["portraits|irchrome", "my-ir-mono-series"])), Match::None);

        let rules: Rules = "capture|590nm=false-color\nкрасный=ir_mono".to_owned().try_into().unwrap();
        let restored: Rules = serde_json::from_str(&serde_json::to_string(&rules).unwrap()).unwrap();
        assert_eq!(restored.lookup(&tags(&["Capture | 590nm"])), Match::Section(Section::FalseColor));
        assert_eq!(restored.lookup(&tags(&["КРАСНЫЙ"])), Match::Section(Section::Mono));
        assert!(Rules::try_from("my-ir=irmono\nMY_IR=superblue".to_owned()).is_err());
    }
}
