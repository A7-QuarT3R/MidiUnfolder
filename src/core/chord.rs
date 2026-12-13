//! Voicing-independent chord recognition. Octaves contribute to the bass, never to coverage.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ChordEstimate {
    pub primary: String,
    pub pitch_classes: Vec<String>,
    pub candidates: Vec<String>,
}

const fn mask(intervals: &[u8]) -> u16 {
    let mut bits = 0;
    let mut i = 0;
    while i < intervals.len() {
        bits |= 1 << intervals[i];
        i += 1;
    }
    bits
}

struct Template {
    suffix: &'static str,
    tones: u16,
    omittable: u16,
    prior: i32,
}

const fn chord(suffix: &'static str, tones: &[u8], omittable: &[u8], prior: i32) -> Template {
    Template {
        suffix,
        tones: mask(tones),
        omittable: mask(omittable),
        prior,
    }
}

// Intervals are semitones from the root. An extension's named color tone is mandatory.
const TEMPLATES: &[Template] = &[
    chord("", &[0, 4, 7], &[], 10),
    chord("m", &[0, 3, 7], &[], 10),
    chord("dim", &[0, 3, 6], &[], 6),
    chord("aug", &[0, 4, 8], &[], 6),
    chord("sus2", &[0, 2, 7], &[], 7),
    chord("sus4", &[0, 5, 7], &[], 7),
    chord("6", &[0, 4, 7, 9], &[7], 6),
    chord("m6", &[0, 3, 7, 9], &[7], 6),
    chord("7", &[0, 4, 7, 10], &[7], 10),
    chord("M7", &[0, 4, 7, 11], &[7], 9),
    chord("m7", &[0, 3, 7, 10], &[7], 9),
    chord("mM7", &[0, 3, 7, 11], &[7], 4),
    chord("dim7", &[0, 3, 6, 9], &[], 6),
    chord("m7-5", &[0, 3, 6, 10], &[], 7),
    chord("7sus4", &[0, 5, 7, 10], &[7], 6),
    chord("add9", &[0, 2, 4, 7], &[7], 7),
    chord("madd9", &[0, 2, 3, 7], &[7], 6),
    chord("add11", &[0, 4, 5, 7], &[7], 5),
    chord("madd11", &[0, 3, 5, 7], &[7], 5),
    chord("add9(11)", &[0, 2, 4, 5, 7], &[7], 5),
    chord("6/9", &[0, 2, 4, 7, 9], &[7], 6),
    chord("m6/9", &[0, 2, 3, 7, 9], &[7], 5),
    chord("9", &[0, 2, 4, 7, 10], &[7], 8),
    chord("M9", &[0, 2, 4, 7, 11], &[7], 8),
    chord("m9", &[0, 2, 3, 7, 10], &[7], 8),
    chord("11", &[0, 2, 4, 5, 7, 10], &[2, 7], 6),
    chord("M11", &[0, 2, 4, 5, 7, 11], &[2, 7], 5),
    chord("m11", &[0, 2, 3, 5, 7, 10], &[2, 7], 6),
    chord("13", &[0, 2, 4, 5, 7, 9, 10], &[2, 5, 7], 6),
    chord("M13", &[0, 2, 4, 5, 7, 9, 11], &[2, 5, 7], 5),
    chord("m13", &[0, 2, 3, 5, 7, 9, 10], &[2, 5, 7], 5),
    chord("7-5", &[0, 4, 6, 10], &[], 5),
    chord("M7-5", &[0, 4, 6, 11], &[], 5),
    chord("7+5", &[0, 4, 8, 10], &[], 5),
    chord("M7+5", &[0, 4, 8, 11], &[], 4),
    chord("7(b9)", &[0, 1, 4, 7, 10], &[7], 5),
    chord("7(#9)", &[0, 3, 4, 7, 10], &[7], 5),
    chord("9(#11)", &[0, 2, 4, 6, 7, 10], &[7], 5),
    chord("M9(#11)", &[0, 2, 4, 6, 7, 11], &[7], 5),
    chord("M7-5(9, 13)", &[0, 2, 4, 6, 9, 11], &[], 5),
];

const SHARPS: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
const FLATS: [&str; 12] = [
    "C", "Db", "D", "Eb", "E", "F", "Gb", "G", "Ab", "A", "Bb", "B",
];
const NATURALS: [(char, u8); 7] = [
    ('C', 0),
    ('D', 2),
    ('E', 4),
    ('F', 5),
    ('G', 7),
    ('A', 9),
    ('B', 11),
];

pub fn note_name(pitch: u8) -> String {
    format!(
        "{}{}",
        SHARPS[usize::from(pitch % 12)],
        i16::from(pitch / 12) - 1
    )
}

fn root_name(root: u8, t: &Template) -> &'static str {
    match root {
        1 if t.tones & (1 << 3) != 0 => "C#",
        6 => "F#",
        n => FLATS[usize::from(n)],
    }
}

fn spelling(root: u8, t: &Template, interval: u8) -> String {
    let tonic = root_name(root, t);
    let letter = NATURALS
        .iter()
        .position(|&(letter, _)| tonic.starts_with(letter))
        .unwrap();
    let degree = match interval {
        0 => 0,
        1 | 2 => 1,
        3 if t.suffix.contains("#9") => 1,
        3 | 4 => 2,
        5 => 3,
        6 if t.tones & (1 << 7) != 0 => 3,
        6 | 7 => 4,
        8 if t.tones & (1 << 8) != 0 && t.tones & (1 << 7) == 0 => 4,
        8 | 9 => 5,
        _ => 6,
    };
    let (name, natural) = NATURALS[(letter + degree) % 7];
    let pc = (root + interval) % 12;
    match (pc + 12 - natural) % 12 {
        0 => name.to_string(),
        1 => format!("{name}#"),
        11 => format!("{name}b"),
        _ => (if tonic.contains('b') { FLATS } else { SHARPS })[usize::from(pc)].to_string(),
    }
}

struct Match {
    score: i32,
    root: u8,
    template: &'static Template,
}

impl Match {
    fn name(&self, bass: u8) -> String {
        let mut label = format!(
            "{}{}",
            root_name(self.root, self.template),
            self.template.suffix
        );
        if bass != self.root {
            label.push('/');
            label.push_str(&spelling(
                self.root,
                self.template,
                (bass + 12 - self.root) % 12,
            ));
        }
        label
    }
}

/// Accept any voicing/order and any number of doubled octaves.
pub fn estimate(pitches: &[u8]) -> ChordEstimate {
    let pcs = pitches.iter().fold(0, |bits, p| bits | (1 << (p % 12)));
    estimate_mask(pcs, pitches.iter().min().map(|p| p % 12))
}

pub(super) fn estimate_mask(pcs: u16, bass: Option<u8>) -> ChordEstimate {
    let Some(bass) = bass else {
        return ChordEstimate::default();
    };
    if pcs.count_ones() < 3 {
        let tones: Vec<_> = (0..12)
            .map(|i| (bass + i) % 12)
            .filter(|i| pcs & (1 << i) != 0)
            .map(|n| SHARPS[usize::from(n)].to_owned())
            .collect();
        return ChordEstimate {
            primary: tones.join(" "),
            pitch_classes: tones,
            candidates: vec![],
        };
    }
    let mut matches = Vec::new();
    for root in 0..12u8 {
        if pcs & (1 << root) == 0 {
            continue;
        }
        let observed = ((pcs >> root) | (pcs << (12 - root))) & 0x0fff;
        let bass_interval = (bass + 12 - root) % 12;
        let bass_bit = 1 << bass_interval;
        for template in TEMPLATES {
            let missing = template.tones & !observed;
            let extra = observed & !template.tones;
            let foreign_bass = extra & bass_bit;
            let required = template.tones & !template.omittable;
            let coverage = (observed & required).count_ones() * 60 / required.count_ones();
            // Upper extensions make relatively uncommon inversion basses. This distinguishes
            // e.g. a minor seventh over a pedal from a 6/9 chord with its ninth in the bass.
            let has_third = template.tones & mask(&[3, 4]) != 0;
            let extension_bass = foreign_bass == 0
                && has_third
                && (matches!(bass_interval, 1 | 2 | 5)
                    || (bass_interval == 9 && template.tones & mask(&[10, 11]) != 0));
            let score = coverage as i32 + template.prior
                - 29 * (missing & required).count_ones() as i32
                - 5 * (missing & template.omittable).count_ones() as i32
                - 22 * (extra & !foreign_bass).count_ones() as i32
                - 10 * foreign_bass.count_ones() as i32
                - 10 * i32::from(extension_bass)
                + if root == bass { 12 } else { 0 };
            matches.push(Match {
                score,
                root,
                template,
            });
        }
    }
    // Stable ties follow chromatic root and declaration order (common qualities first).
    matches.sort_by_key(|m| std::cmp::Reverse(m.score));
    let best = &matches[0];
    let primary = best.name(bass);
    let pitch_classes = (0..12)
        .filter(|i| pcs & (1 << ((best.root + i) % 12)) != 0)
        .map(|i| spelling(best.root, best.template, i))
        .collect();
    let mut candidates = Vec::with_capacity(5);
    for entry in &matches[1..] {
        let name = entry.name(bass);
        if name != primary && !candidates.contains(&name) {
            candidates.push(name);
            if candidates.len() == 5 {
                break;
            }
        }
    }
    ChordEstimate {
        primary,
        pitch_classes,
        candidates,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn names(cases: &[(&[u8], &str)]) {
        for &(notes, expected) in cases {
            let chord = estimate(notes);
            assert_eq!(
                chord.primary, expected,
                "{notes:?}, alternatives {:?}",
                chord.candidates
            );
            assert_eq!(chord.candidates.len(), 5);
            assert_eq!(chord.candidates.iter().collect::<HashSet<_>>().len(), 5);
            assert!(!chord.candidates.contains(&chord.primary));
        }
    }

    #[test]
    fn triads_octave_doubling_and_enharmonics() {
        names(&[
            (&[72, 67, 60, 64, 76], "C"),
            (&[60, 63, 67], "Cm"),
            (&[65, 68, 72], "Fm"),
            (&[61, 65, 68], "Db"),
            (&[61, 64, 68], "C#m"),
            (&[60, 63, 66], "Cdim"),
            (&[60, 64, 68], "Caug"),
        ]);
        assert_eq!(estimate(&[65, 68, 72]).pitch_classes, ["F", "Ab", "C"]);
        assert_eq!(estimate(&[64, 68, 71]).pitch_classes, ["E", "G#", "B"]);
    }

    #[test]
    fn sixths_sevenths_and_suspensions() {
        names(&[
            (&[60, 64, 67, 71], "CM7"),
            (&[55, 59, 62, 65], "G7"),
            (&[60, 63, 67, 70], "Cm7"),
            (&[60, 63, 66, 69], "Cdim7"),
            (&[60, 63, 66, 70], "Cm7-5"),
            (&[60, 64, 67, 69], "C6"),
            (&[60, 63, 67, 69], "Cm6"),
            (&[62, 64, 69], "Dsus2"),
            (&[62, 67, 69], "Dsus4"),
        ]);
    }

    #[test]
    fn slash_bass_and_foreign_pedal() {
        names(&[
            (&[67, 52, 60], "C/E"),
            (&[55, 60, 64], "C/G"),
            (&[47, 53, 55, 62], "G7/B"),
            (&[56, 59, 64, 66, 75], "EM9/G#"),
            (&[49, 56, 59, 63, 66], "Abm7/Db"),
        ]);
    }

    #[test]
    fn extensions_alterations_and_omitted_fifths() {
        names(&[
            (&[60, 64, 67, 74], "Cadd9"),
            (&[60, 64, 67, 70, 74], "C9"),
            (&[60, 64, 71, 74], "CM9"),
            (&[62, 65, 69, 72, 76], "Dm9"),
            (&[60, 64, 67, 70, 74, 77], "C11"),
            (&[60, 63, 67, 70, 74, 77], "Cm11"),
            (&[60, 64, 67, 70, 74, 77, 81], "C13"),
            (&[57, 61, 63, 66, 68, 71], "AM7-5(9, 13)"),
            (&[59, 63, 66, 73, 76], "Badd9(11)"),
            (&[60, 64, 67, 70, 73], "C7(b9)"),
        ]);
    }

    #[test]
    fn silence_and_incomplete_harmonies() {
        assert_eq!(estimate(&[]), ChordEstimate::default());
        assert_eq!(estimate(&[60, 72]).primary, "C");
        assert_eq!(estimate(&[55, 62]).pitch_classes, ["G", "D"]);
    }
}
