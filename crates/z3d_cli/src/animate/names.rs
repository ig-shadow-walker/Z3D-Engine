//! Which part of a body a bone is, from its name: Mixamo, Blender and Rigify, Unreal, VRoid,
//! 3ds Max Biped, VRM and Zetta's rigs. (From Neko Animator, MIT: see NOTICE.md.)

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    Left,
    Right,
    Center,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "left",
            Side::Right => "right",
            Side::Center => "center",
        }
    }
}

pub const SIDES: [Side; 2] = [Side::Left, Side::Right];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    Hips,
    Neck,
    Head,
    Shoulder,
    UpperArm,
    LowerArm,
    Hand,
    UpperLeg,
    LowerLeg,
    Foot,
    Toes,
    /// A bone of the spine, counted up from the hips from 1.
    Spine(u8),
    /// A finger (0 thumb to 4 little) and its joint, counted from the hand from 1.
    Finger(u8, u8),
}

pub const FINGERS: [&str; 5] = ["thumb", "index", "middle", "ring", "little"];

/// A name in lower-case words: "mixamorig:LeftForeArm", "upper_arm.L", "J_Bip_L_UpperArm".
pub fn words(name: &str) -> Vec<String> {
    let mut name = name;
    if name.len() >= 9 && name.is_char_boundary(9) && name[..9].eq_ignore_ascii_case("mixamorig") {
        name = name[9..].trim_start_matches(|c: char| c.is_ascii_digit()).trim_start_matches([':', '_']);
    }
    let chars: Vec<char> = name.chars().collect();
    let mut out = vec![String::new()];
    for (i, &c) in chars.iter().enumerate() {
        if !c.is_ascii_alphanumeric() {
            out.push(String::new());
            continue;
        }
        let before = i.checked_sub(1).map(|k| chars[k]);
        let after = chars.get(i + 1);
        let split = before.is_some_and(|b| {
            (c.is_ascii_uppercase() && (b.is_ascii_lowercase() || b.is_ascii_digit()))
                || (c.is_ascii_uppercase() && b.is_ascii_uppercase() && after.is_some_and(char::is_ascii_lowercase))
                || (c.is_ascii_digit() && b.is_ascii_alphabetic())
        });
        if split {
            out.push(String::new());
        }
        out.last_mut().unwrap().push(c.to_ascii_lowercase());
    }
    out.retain(|w| !w.is_empty());
    out
}

const HELPERS: &[&str] = &[
    "twist", "roll", "ik", "pole", "end", "nub", "helper", "target", "socket", "ctrl", "control", "mch", "org", "jiggle", "corrective", "weapon", "prop", "attach", "effector", "share",
];

/// A bone that only helps another: it shares a twist, or marks where something ends.
pub fn is_helper(name: &str) -> bool {
    words(name).iter().any(|w| HELPERS.contains(&w.as_str()))
}

fn side_of(word: &str) -> Option<Side> {
    match word {
        "l" | "left" | "lft" | "hidari" => Some(Side::Left),
        "r" | "right" | "rgt" | "migi" => Some(Side::Right),
        _ => None,
    }
}

/// The kind of part a name says, before joints and spine bones are counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    One(Part),
    Spine,
    Finger(u8),
}

pub fn read_name(name: &str) -> (Side, Option<Kind>) {
    let all = words(name);
    // Some exporters glue the side onto the end: "upper_armL", "handR".
    let chars: Vec<char> = name.chars().rev().take(2).collect();
    let glued = match chars[..] {
        ['L', b] if b.is_ascii_lowercase() => Some(Side::Left),
        ['R', b] if b.is_ascii_lowercase() => Some(Side::Right),
        _ => None,
    };
    let side = if all.iter().any(|w| side_of(w) == Some(Side::Left)) || glued == Some(Side::Left) {
        Side::Left
    } else if all.iter().any(|w| side_of(w) == Some(Side::Right)) || glued == Some(Side::Right) {
        Side::Right
    } else {
        Side::Center
    };
    let rest: Vec<&str> = all.iter().map(String::as_str).filter(|w| side_of(w).is_none()).collect();
    let text = rest.join("_");
    let joined = rest.concat();
    let has = |list: &[&str]| list.iter().any(|w| joined.contains(w));
    let word = |list: &[&str]| rest.iter().any(|w| list.contains(w));
    if word(HELPERS) {
        // Tripo's and Zetta's necks are called NeckTwist01, 02: the first is the neck.
        let neck = side == Side::Center && text.starts_with("neck_twist") && rest.last().is_some_and(|w| w.trim_start_matches('0') == "1");
        return (side, neck.then_some(Kind::One(Part::Neck)));
    }
    // 3ds Max Biped numbers its fingers: Finger0 is the thumb, Finger01 its next joint.
    if name.get(..3).is_some_and(|b| b.eq_ignore_ascii_case("bip"))
        && let Some(at) = rest.iter().position(|w| *w == "finger")
        && let Some(n) = rest.get(at + 1).and_then(|d| d.chars().next()?.to_digit(10)).filter(|n| *n < 5)
    {
        return (side, Some(Kind::Finger(n as u8)));
    }
    use Part::*;
    let found = if has(&["thumb"]) {
        Kind::Finger(0)
    } else if has(&["index", "pointer"]) {
        Kind::Finger(1)
    } else if has(&["middle"]) || word(&["mid"]) {
        Kind::Finger(2)
    } else if has(&["ring"]) && !has(&["string", "spring"]) {
        Kind::Finger(3)
    } else if has(&["pinky", "little"]) {
        Kind::Finger(4)
    } else if has(&["forearm", "lowerarm", "elbow", "armlower"]) {
        Kind::One(LowerArm)
    } else if has(&["shoulder", "clavicle", "collar"]) {
        Kind::One(Shoulder)
    } else if has(&["upperarm", "uparm", "armupper"]) || word(&["arm"]) {
        Kind::One(UpperArm)
    } else if has(&["hand", "wrist"]) {
        Kind::One(Hand)
    } else if has(&["toe"]) || word(&["ball"]) {
        Kind::One(Toes)
    } else if has(&["foot", "ankle"]) {
        Kind::One(Foot)
    } else if has(&["upleg", "upperleg", "thigh", "legupper"]) {
        Kind::One(UpperLeg)
    } else if has(&["lowerleg", "calf", "shin", "knee", "leglower"]) || word(&["leg"]) {
        Kind::One(LowerLeg)
    } else if has(&["hip", "pelvis"]) {
        Kind::One(if side != Side::Center && has(&["hip"]) { UpperLeg } else { Hips })
    } else if has(&["neck"]) {
        Kind::One(Neck)
    } else if has(&["head"]) {
        Kind::One(Head)
    } else if has(&["chest", "spine", "waist", "torso", "abdomen"]) {
        Kind::Spine
    } else {
        return (side, None);
    };
    (side, Some(found))
}

/// The name with its side as a plain key, swapped or not: "Ear_L.001" and "Ear_R.001" give each
/// other's.
pub fn side_key(name: &str, swap: bool) -> Option<String> {
    let mut spaced = name.to_string();
    let tail: Vec<char> = name.chars().rev().take(2).collect();
    if let ['L' | 'R', b] = tail[..]
        && b.is_ascii_lowercase()
    {
        spaced.insert(name.len() - 1, ' ');
    }
    let mut found = false;
    let out: Vec<String> = words(&spaced)
        .into_iter()
        .map(|w| match side_of(&w) {
            Some(side) => {
                found = true;
                if (side == Side::Left) != swap { "<left>".into() } else { "<right>".into() }
            }
            None => w,
        })
        .collect();
    found.then(|| out.join("_"))
}

/// A name without its rig's prefix, case or punctuation: `mixamorig:LeftArm` is `leftarm`.
pub fn plain(name: &str) -> String {
    let lower = name.to_lowercase();
    let lower = lower.strip_prefix("mixamorig").map_or(lower.as_str(), |s| s.trim_start_matches(|c: char| c.is_ascii_digit()));
    lower.chars().filter(char::is_ascii_alphanumeric).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_many_rigs() {
        use Part::*;
        for (name, side, kind) in [
            ("mixamorig:LeftForeArm", Side::Left, Kind::One(LowerArm)),
            ("mixamorig7:RightUpLeg", Side::Right, Kind::One(UpperLeg)),
            ("mixamorig:LeftLeg", Side::Left, Kind::One(LowerLeg)),
            ("upper_arm.L", Side::Left, Kind::One(UpperArm)),
            ("J_Bip_L_UpperArm", Side::Left, Kind::One(UpperArm)),
            ("thigh_r", Side::Right, Kind::One(UpperLeg)),
            ("calf_l", Side::Left, Kind::One(LowerLeg)),
            ("L_Upperarm", Side::Left, Kind::One(UpperArm)),
            ("L_ToeBase", Side::Left, Kind::One(Toes)),
            ("NeckTwist01", Side::Center, Kind::One(Neck)),
            ("Waist", Side::Center, Kind::Spine),
            ("Bip01 L Finger0", Side::Left, Kind::Finger(0)),
            ("handR", Side::Right, Kind::One(Hand)),
            ("LeftHandIndex2", Side::Left, Kind::Finger(1)),
            ("pelvis", Side::Center, Kind::One(Hips)),
        ] {
            assert_eq!(read_name(name), (side, Some(kind)), "{name}");
        }
        assert_eq!(read_name("L_ThighTwist01"), (Side::Left, None));
        assert_eq!(read_name("NeckTwist02").1, None);
        assert_eq!(side_key("Ear_L.001", true), side_key("Ear_R.001", false));
        assert_eq!(plain("mixamorig:Left_Arm"), plain("LeftArm"));
    }
}
